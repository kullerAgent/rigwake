//! The tray: the icon, its menu, the "someone is watching" notice and the warning at a grant,
//! and the hidden window behind them, which also hears Windows' lock, resume and sign-out
//! notices.
//!
//! The pure part (the menu for a view, the icon's pixels) is tested. The window lives on the
//! main thread and is seen working in the live check; no test makes it. The service starts with
//! Windows, so the menu has no start-up item and nothing here writes a start-up entry.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, FILETIME, HINSTANCE, HWND, LPARAM, LRESULT, SYSTEMTIME, WIN32_ERROR, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK,
    WTS_SESSIONSTATE_UNLOCK, WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW, WTSRegisterSessionNotification,
    WTSSessionInfoEx, WTSUnRegisterSessionNotification,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION,
    NIN_SELECT, NOTIFY_ICON_MESSAGE, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow,
    DispatchMessageW, GWLP_USERDATA, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, HICON, IsWindow, KillTimer,
    MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PBT_APMRESUMEAUTOMATIC, PostMessageW, PostQuitMessage,
    RegisterClassExW, RegisterWindowMessageW, SM_CXSMICON, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE,
    WM_CONTEXTMENU, WM_DESTROY, WM_ENDSESSION, WM_NULL, WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_TIMER,
    WM_WTSSESSION_CHANGE, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED, WTS_CONSOLE_DISCONNECT, WTS_REMOTE_CONNECT,
    WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK, WTS_SESSION_LOGOFF, WTS_SESSION_UNLOCK,
};
use windows::core::{PCWSTR, PWSTR, w};

use crate::bond;
use crate::control::{ControlView, KillSwitch};
use crate::away::Last;
use crate::parts::{AwayLine, FromFace, NoticeKind, SessionNews, ToFace};
use crate::timer::{self, Zone};

/// What the icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    NotPaired,
    Idle,
    Watching,
    Paused,
    Error,
    /// The phone is in control: red to the frame, with a white pointer, so it can't be taken
    /// for Error.
    Controlled,
}

/// Whether a session is running with this icon, so Stop watching (and the development build's
/// drops) can be chosen. Control counts too.
pub fn watching(icon: Icon) -> bool {
    matches!(icon, Icon::Watching | Icon::Paused | Icon::Controlled)
}

/// What the tray shows: the icon, and the status line at the top of the menu and in the tip.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayView {
    pub icon: Icon,
    pub status: String,
}

/// What the owner can choose in the menu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MenuChoice {
    /// Ends the grant, as the stop hotkey does; viewing goes on.
    StopControl,
    StopWatching,
    /// Allow control: unticks it (false) or ticks it (true). The item carries the other way from
    /// its tick when the menu was shown.
    AllowControl(bool),
    /// Stage 3: Allow away from home, unticked (false) or asked for (true), as Allow control's item.
    /// Ticking only asks: the ask window gives (rule 9).
    AllowAway(bool),
    /// Lock the PC after away control, unticked (false) or ticked (true), as Allow control's item.
    /// Here it is the untick that only asks: the ask window's yes takes the lock off.
    EndLock(bool),
    /// "Clear the timer": the times the phone set for the PC to sleep and to wake are off.
    TimerClear,
    OpenLogFolder,
    /// Stop RigWake Screen: the session ends and the core sleeps until a wake.
    StopScreen,
    /// Development build: drop the link for this many seconds (the menu has 5 and 25).
    #[cfg(feature = "dev")]
    Drop(u64),
    /// Development build: pretend the PC is locked (true), or stop pretending (false). The
    /// item carries the other way from its tick when the menu was shown.
    #[cfg(feature = "dev")]
    PretendLocked(bool),
}

/// One line of the menu. A line with no label is a separator.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuItem {
    pub label: String,
    pub choice: Option<MenuChoice>,
    pub enabled: bool,
    pub checked: bool,
}

impl MenuItem {
    fn new(label: &str, choice: MenuChoice, enabled: bool, checked: bool) -> MenuItem {
        MenuItem { label: label.into(), choice: Some(choice), enabled, checked }
    }

    fn separator() -> MenuItem {
        MenuItem { label: String::new(), choice: None, enabled: false, checked: false }
    }

    /// A line between groups, not something to read or choose.
    pub fn is_separator(&self) -> bool {
        self.label.is_empty()
    }
}

/// The status while the phone is in control: since when, in the PC's local time (hours and
/// minutes); with no time when that can't be read.
pub fn in_control_since(local: Option<(u8, u8)>) -> String {
    match local {
        Some((hour, minute)) => format!("Phone in control since {hour:02}:{minute:02}"),
        None => "Phone in control".into(),
    }
}

/// The status, ready or watching, of a helper started as administrator: control is off for the
/// whole run.
pub const ELEVATED_STATUS: &str = "Started as administrator: control is off. Quit and start it normally.";

/// The status, ready or watching, once an ask was refused because the stop hotkey was taken. It
/// stays until the next grant or the session's end.
pub const HOTKEY_TAKEN_STATUS: &str =
    "Ctrl+Alt+Backspace (alone, or with Shift or Win) is taken by another program, so control is off.";

/// Seconds from 1601, where Windows' file times count from, to 1970.
const SECONDS_1601_TO_1970: u64 = 11_644_473_600;

/// The moment `unix` (seconds from 1970, UTC) as Windows' file time: 100 ns steps from 1601.
/// None past what the count holds.
fn file_time(unix: u64) -> Option<FILETIME> {
    let steps = unix.checked_add(SECONDS_1601_TO_1970)?.checked_mul(10_000_000)?;
    Some(FILETIME { dwLowDateTime: steps as u32, dwHighDateTime: (steps >> 32) as u32 })
}

/// The hour and minute of the moment `unix` in the PC's local time, by its time zone (summer
/// time included). Only reads. None when Windows can't say.
pub fn local_hour_minute(unix: u64) -> Option<(u8, u8)> {
    let (_, local) = on_both_clocks(unix)?;
    Some((u8::try_from(local.wHour).ok()?, u8::try_from(local.wMinute).ok()?))
}

/// The moment `unix` in UTC and in the PC's local time. Only reads. None when Windows can't say.
fn on_both_clocks(unix: u64) -> Option<(SYSTEMTIME, SYSTEMTIME)> {
    let file = file_time(unix)?;
    let mut utc = SYSTEMTIME::default();
    // SAFETY: both are ours and live through the call, which reads the one and writes the
    // other; a moment Windows can't hold makes it fail.
    unsafe { FileTimeToSystemTime(&file, &mut utc) }.ok()?;
    let mut local = SYSTEMTIME::default();
    // SAFETY: as above. With no zone given, the PC's own is used.
    unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local) }.ok()?;
    Some((utc, local))
}

/// How many seconds the PC's own time is ahead of UTC at the moment `unix`, by its time zone (summer
/// time included). Only reads. None when Windows can't say.
pub fn local_ahead(unix: u64) -> Option<i64> {
    let (utc, local) = on_both_clocks(unix)?;
    Some(ahead_of(&utc, &local))
}

/// How many seconds `local` is ahead of `utc`, the same moment on two clocks less than a day apart.
fn ahead_of(utc: &SYSTEMTIME, local: &SYSTEMTIME) -> i64 {
    let day = |time: &SYSTEMTIME| (time.wYear, time.wMonth, time.wDay);
    let second = |time: &SYSTEMTIME| i64::from(time.wHour) * 3_600 + i64::from(time.wMinute) * 60 + i64::from(time.wSecond);
    let days = match day(local).cmp(&day(utc)) {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    };
    days * 86_400 + second(local) - second(utc)
}

/// The program's name, as the owner sees it.
const NAME: &str = "RigWake screen";
/// The name in the icon's tip. The development build marks its own; the installed build
/// holds no such text.
#[cfg(feature = "dev")]
const TIP_NAME: &str = "RigWake screen (dev)";
#[cfg(not(feature = "dev"))]
const TIP_NAME: &str = NAME;

/// Allow control's words in the menu: once a bond exists, and before.
const ALLOW_CONTROL: &str = "Allow control";
const ALLOW_CONTROL_NO_BOND: &str = "Allow control (pair a phone first)";

/// What the menu shows of Allow control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AllowItem {
    /// A build without control: no item.
    #[default]
    Absent,
    /// No bond yet: greyed, as "Allow control (pair a phone first)".
    NoBond,
    /// Unticked: choosing it ticks it.
    Off,
    /// Ticked: choosing it unticks it.
    On,
}

/// What the menu shows of Allow control, from the session's facts about control (None: a build
/// without control). The tick counts only with a bond.
pub fn allow_item(view: Option<ControlView>) -> AllowItem {
    match view {
        None => AllowItem::Absent,
        Some(view) if !view.bonded => AllowItem::NoBond,
        Some(view) if view.allow => AllowItem::On,
        Some(_) => AllowItem::Off,
    }
}

/// Stage 3: Allow away from home's words in the menu, once a bond exists, and before.
const ALLOW_AWAY: &str = "Allow away from home";
const ALLOW_AWAY_NO_BOND: &str = "Allow away from home (pair a phone first)";

/// Stage 3: what the menu shows of Allow away from home, in Allow control's four ways: nothing in a
/// build with no away path (`switch` false) or no control, greyed with no bond, else ticked as the
/// switch is (`on`).
pub fn away_item(switch: bool, view: Option<ControlView>, on: bool) -> AllowItem {
    match view {
        _ if !switch => AllowItem::Absent,
        None => AllowItem::Absent,
        Some(view) if !view.bonded => AllowItem::NoBond,
        Some(_) if on => AllowItem::On,
        Some(_) => AllowItem::Off,
    }
}

/// The words of the lock at the end's item in the menu, under Allow away from home.
const END_LOCK: &str = "Lock the PC after away control";

/// What the menu shows of Lock the PC after away control: nothing in a build with no away path
/// (`switch` false) or no control, or with no bond, else ticked as the setting is (`on`), whether
/// Allow away from home is ticked or not.
pub fn end_lock_item(switch: bool, view: Option<ControlView>, on: bool) -> AllowItem {
    match away_item(switch, view, on) {
        AllowItem::NoBond => AllowItem::Absent,
        item => item,
    }
}

/// Stage 3: the words of the tray's second line, at `now` (unix seconds), with `local` the PC's
/// local hour and minute of a moment. Empty for none.
pub fn away_line(line: AwayLine, now: u64, local: impl Fn(u64) -> Option<(u8, u8)>) -> String {
    const DAY: u64 = 86_400;
    match line {
        AwayLine::None => String::new(),
        AwayLine::PortTaken => "Away: another program uses RigWake's port.".into(),
        AwayLine::Until(0) => "Away from home allowed until you untick it".into(),
        AwayLine::Until(at) if at > now + DAY => format!("Away from home allowed for {} more days", (at - now).div_ceil(DAY)),
        AwayLine::Until(at) => match local(at) {
            Some((hour, minute)) => format!("Away from home allowed until {hour:02}:{minute:02}"),
            None => "Away from home allowed for less than a day".into(),
        },
    }
}

/// Stage 3, step 2, Part G: the words of the last away session, at `now`: when it began (the PC's
/// local time inside a day, else days ago), how long it ran, and whether it had control. Empty for
/// none. A moment after `now` (the clock set back) is read as now.
pub fn last_away_line(last: Last, now: u64, local: impl Fn(u64) -> Option<(u8, u8)>) -> String {
    const DAY: u64 = 86_400;
    if last.at == 0 {
        return String::new();
    }
    let age = now.saturating_sub(last.at);
    let when = match age / DAY {
        0 => match local(last.at) {
            Some((hour, minute)) => format!("at {hour:02}:{minute:02}"),
            None => "less than a day ago".into(),
        },
        1 => "1 day ago".into(),
        days => format!("{days} days ago"),
    };
    let minutes = last.s / 60;
    let long = match (minutes / 60, minutes % 60) {
        (0, 0) => "under a minute".to_string(),
        (0, minute) => format!("{minute} min"),
        (hour, 0) => format!("{hour} h"),
        (hour, minute) => format!("{hour} h {minute} min"),
    };
    let ctl = if last.ctl { "with control" } else { "without control" };
    format!("Last away session {when}, {long}, {ctl}")
}

/// Stage 3, step 2, Part G: the menu's second line: how long away stays allowed (or the port's
/// problem), then the last away session. Empty for neither.
pub fn second_line(line: AwayLine, last: Last, now: u64, local: impl Fn(u64) -> Option<(u8, u8)>) -> String {
    let first = away_line(line, now, &local);
    let second = last_away_line(last, now, &local);
    match (first.is_empty(), second.is_empty()) {
        (_, true) => first,
        (true, false) => second,
        (false, false) if first.ends_with('.') => format!("{first} {second}"),
        (false, false) => format!("{first}. {second}"),
    }
}

/// What the Timer has ahead at `now`, for the menu: `next_sleep` and `next_wake` in unix seconds, 0
/// for none, in the PC's own time. Empty with nothing ahead.
pub fn timer_line(next_sleep: u64, next_wake: u64, now: u64, zone: Zone) -> String {
    let when = |at: u64| match timer::on_the_clock(at, zone) {
        Some((_, hour, minute)) if at <= now + 86_400 => format!("{hour:02}:{minute:02}"),
        Some((day, hour, minute)) => format!("{} {hour:02}:{minute:02}", DAYS[usize::from(day)]),
        None => "set".into(),
    };
    let sleep = match next_sleep {
        0 => None,
        // Its moment is over: something is still in its way.
        at if at <= now => Some("sleep waits".to_string()),
        at => Some(format!("sleep {}", when(at))),
    };
    let wake = (next_wake != 0).then(|| format!("wake {}", when(next_wake)));
    let said: Vec<String> = sleep.into_iter().chain(wake).collect();
    if said.is_empty() { String::new() } else { format!("Timer: {}", said.join(", ")) }
}

/// The days as the menu says them, Monday first, as `timer` counts them.
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// Puts the Timer in the menu when `line` has words: the line itself under the status, to be read
/// only, and "Clear the timer" above Open log folder. That one can be chosen while the phone is in
/// control too: it only takes back.
fn add_timer(items: &mut Vec<MenuItem>, line: &str) {
    if line.is_empty() {
        return;
    }
    if let Some(below) = items.iter().position(|item| item.choice == Some(MenuChoice::OpenLogFolder)) {
        items.insert(below, MenuItem::new("Clear the timer", MenuChoice::TimerClear, true, false));
    }
    if let Some(end) = items.iter().position(MenuItem::is_separator) {
        items.insert(end, MenuItem { label: line.into(), choice: None, enabled: false, checked: false });
    }
}

/// Whether choosing this can only take access away from the phone: end the grant, the
/// session or the link, never give access or widen it. While the phone is in control only
/// such items can be chosen. Every choice is sorted here, with no catch-all, so one added
/// later has to be sorted too.
pub fn only_takes_away(choice: MenuChoice) -> bool {
    match choice {
        MenuChoice::StopControl | MenuChoice::StopWatching | MenuChoice::StopScreen => true,
        MenuChoice::OpenLogFolder => false,
        // Unticking takes access away; ticking gives it back.
        MenuChoice::AllowControl(on) => !on,
        // The same for Allow away from home.
        MenuChoice::AllowAway(on) => !on,
        // The other way round: the tick locks the PC at an away end, the untick leaves it open.
        MenuChoice::EndLock(on) => on,
        // It takes back what the phone set.
        MenuChoice::TimerClear => true,
        // Both drops cut the link. The pretend lock ends a grant as a real lock does; ending
        // the pretence would show the picture again.
        #[cfg(feature = "dev")]
        MenuChoice::Drop(_) => true,
        #[cfg(feature = "dev")]
        MenuChoice::PretendLocked(on) => on,
    }
}

/// The menu for `view`. `watching`: a session is running, so Stop watching (and the
/// development build's drops) can be chosen; the Controlled icon counts as watching too.
/// `allow`: Allow control, after Stop watching, in a build with control. `away`: stage 3's Allow
/// away from home, after Allow control, in the same four ways; `end_lock`: Lock the PC after away
/// control, after it, ticked, unticked or not there; `line`: the tray's second line, under the
/// status, when it has words (`away_line`). `test_items`: in the development build, Some
/// adds the three test items, its value ticking the last (the pretend lock); None, and every
/// installed menu, has none. Stop RigWake Screen comes last. Stop control can be chosen only while
/// the phone is in control, and then nothing that gives access can be (`only_takes_away`).
pub fn menu(
    view: &TrayView,
    watching: bool,
    allow: AllowItem,
    away: AllowItem,
    end_lock: AllowItem,
    line: &str,
    test_items: Option<bool>,
) -> Vec<MenuItem> {
    let controlled = view.icon == Icon::Controlled;
    let watching = watching || controlled;
    let item = |label: &str, choice: MenuChoice, enabled: bool, checked: bool| {
        MenuItem::new(label, choice, enabled && (!controlled || only_takes_away(choice)), checked)
    };
    let status = if view.status.is_empty() { NAME } else { view.status.as_str() };
    let mut items = vec![MenuItem { label: status.into(), choice: None, enabled: false, checked: false }];
    if !line.is_empty() {
        items.push(MenuItem { label: line.into(), choice: None, enabled: false, checked: false });
    }
    items.extend([
        MenuItem::separator(),
        item("Stop control", MenuChoice::StopControl, controlled, false),
        item("Stop watching", MenuChoice::StopWatching, watching, false),
    ]);
    match allow {
        AllowItem::Absent => {}
        AllowItem::NoBond => items.push(item(ALLOW_CONTROL_NO_BOND, MenuChoice::AllowControl(true), false, false)),
        AllowItem::Off => items.push(item(ALLOW_CONTROL, MenuChoice::AllowControl(true), true, false)),
        AllowItem::On => items.push(item(ALLOW_CONTROL, MenuChoice::AllowControl(false), true, true)),
    }
    match away {
        AllowItem::Absent => {}
        AllowItem::NoBond => items.push(item(ALLOW_AWAY_NO_BOND, MenuChoice::AllowAway(true), false, false)),
        AllowItem::Off => items.push(item(ALLOW_AWAY, MenuChoice::AllowAway(true), true, false)),
        AllowItem::On => items.push(item(ALLOW_AWAY, MenuChoice::AllowAway(false), true, true)),
    }
    match end_lock {
        AllowItem::Absent | AllowItem::NoBond => {}
        AllowItem::Off => items.push(item(END_LOCK, MenuChoice::EndLock(true), true, false)),
        AllowItem::On => items.push(item(END_LOCK, MenuChoice::EndLock(false), true, true)),
    }
    items.push(item("Open log folder", MenuChoice::OpenLogFolder, true, false));
    #[cfg(feature = "dev")]
    if let Some(pretend_locked) = test_items {
        items.push(MenuItem::separator());
        items.push(item("Drop the link for 5 s", MenuChoice::Drop(5), watching, false));
        items.push(item("Drop the link for 25 s", MenuChoice::Drop(25), watching, false));
        let pretend = MenuChoice::PretendLocked(!pretend_locked);
        items.push(item("Pretend the PC is locked", pretend, true, pretend_locked));
    }
    #[cfg(not(feature = "dev"))]
    let _ = test_items;
    items.push(MenuItem::separator());
    items.push(item(STOP_SCREEN, MenuChoice::StopScreen, true, false));
    items
}

/// The last item of every menu.
const STOP_SCREEN: &str = "Stop RigWake Screen";

/// A rectangle, in parts of the icon's side: left, top, right, bottom.
struct Area(f32, f32, f32, f32);

impl Area {
    fn holds(&self, x: f32, y: f32) -> bool {
        (self.0..self.2).contains(&x) && (self.1..self.3).contains(&y)
    }
}

// The icon is a small monitor: a frame, its screen, a neck and a foot. The screen tells the state.
const FRAME: Area = Area(0.03, 0.10, 0.97, 0.74);
const SCREEN: Area = Area(0.13, 0.20, 0.87, 0.64);
const NECK: Area = Area(0.42, 0.74, 0.58, 0.84);
const FOOT: Area = Area(0.24, 0.84, 0.76, 0.94);
// Paused: two bars. Error: an exclamation mark.
const BAR_LEFT: Area = Area(0.34, 0.28, 0.45, 0.56);
const BAR_RIGHT: Area = Area(0.55, 0.28, 0.66, 0.56);
const MARK: Area = Area(0.45, 0.26, 0.55, 0.47);
const DOT: Area = Area(0.45, 0.51, 0.55, 0.58);
/// Controlled: where the pointer's tip is, in parts of the side.
const TIP: (f32, f32) = (0.40, 0.25);

/// Whether (x, y) is on the pointer drawn on the Controlled screen: a head with a straight
/// left edge below the tip, and a tail slanting down to the right from its lower edge.
fn on_pointer(x: f32, y: f32) -> bool {
    let (u, v) = (x - TIP.0, y - TIP.1);
    // The head: right of its left edge, below its upper edge (from the tip at 45 degrees),
    // above its lower edge (from (0, 0.27) to (0.19, 0.19) past the tip).
    let head = u >= 0.0 && u <= v && v <= 0.27 - 0.42 * u;
    // The tail: within 0.035 of the line from (0.08, 0.20) to (0.14, 0.34) past the tip.
    let (ax, ay, bx, by) = (0.08, 0.20, 0.14, 0.34);
    let (dx, dy) = (bx - ax, by - ay);
    let along = (((u - ax) * dx + (v - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    let (nx, ny) = (ax + along * dx - u, ay + along * dy - v);
    let tail = nx * nx + ny * ny <= 0.035 * 0.035;
    head || tail
}

// Red, green, blue. A mid grey frame reads on a dark taskbar and on a light one.
const GREY: [f32; 3] = [0.63, 0.65, 0.69];
const OFF: [f32; 3] = [0.29, 0.32, 0.38];
const LIT: [f32; 3] = [0.18, 0.80, 0.44];
const AMBER: [f32; 3] = [0.95, 0.63, 0.13];
const DARK: [f32; 3] = [0.25, 0.17, 0.05];
const RED: [f32; 3] = [0.88, 0.25, 0.25];
const WHITE: [f32; 3] = [1.0, 1.0, 1.0];
/// Controlled's frame and stand: a deeper red than its screen, so the monitor's shape still
/// shows.
const DEEP_RED: [f32; 3] = [0.72, 0.14, 0.14];

/// The colour of the icon at (x, y), in parts of its side; None where it is clear.
fn colour_at(icon: Icon, x: f32, y: f32) -> Option<[f32; 3]> {
    if SCREEN.holds(x, y) {
        return match icon {
            Icon::NotPaired => None,
            Icon::Idle => Some(OFF),
            Icon::Watching => Some(LIT),
            Icon::Paused => Some(if BAR_LEFT.holds(x, y) || BAR_RIGHT.holds(x, y) { DARK } else { AMBER }),
            Icon::Error => Some(if MARK.holds(x, y) || DOT.holds(x, y) { WHITE } else { RED }),
            Icon::Controlled => Some(if on_pointer(x, y) { WHITE } else { RED }),
        };
    }
    let frame = if icon == Icon::Controlled { DEEP_RED } else { GREY };
    [FRAME, NECK, FOOT].iter().any(|part| part.holds(x, y)).then_some(frame)
}

/// The icon's pixels, `size` by `size`: rows from the top, each pixel blue, green, red,
/// alpha, the colours not multiplied by alpha (what `CreateIcon` takes). Drawn here, so the
/// program needs no resource files. Each pixel is the mean of 4 × 4 samples, so the edges
/// are smooth at any size.
pub fn icon_pixels(icon: Icon, size: u32) -> Vec<u8> {
    const STEPS: u32 = 4;
    let side = size as f32;
    let byte = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u8;
    let mut pixels = Vec::with_capacity(size as usize * size as usize * 4);
    for row in 0..size {
        for column in 0..size {
            let mut sum = [0f32; 3];
            let mut covered = 0u32;
            for sample in 0..STEPS * STEPS {
                let x = (column as f32 + ((sample % STEPS) as f32 + 0.5) / STEPS as f32) / side;
                let y = (row as f32 + ((sample / STEPS) as f32 + 0.5) / STEPS as f32) / side;
                if let Some(colour) = colour_at(icon, x, y) {
                    for (total, part) in sum.iter_mut().zip(colour) {
                        *total += part;
                    }
                    covered += 1;
                }
            }
            if covered == 0 {
                pixels.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let mean = |part: f32| byte(part / covered as f32);
            let alpha = byte(covered as f32 / (STEPS * STEPS) as f32);
            pixels.extend_from_slice(&[mean(sum[2]), mean(sum[1]), mean(sum[0]), alpha]);
        }
    }
    pixels
}

/// What the window hears and passes on to the session thread.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UiEvent {
    /// A menu choice. Open log folder is the face program's own (`face.rs`): it says nothing to the
    /// core (`says`), and the window opens nothing itself.
    Menu(MenuChoice),
    /// Windows' lock notice (true) or unlock notice (false).
    Locked(bool),
    /// The PC woke from sleep.
    Resumed,
    /// The owner is signing out, or Windows is shutting down.
    EndSession,
    /// Windows' session was disconnected, taken over by Remote Desktop, left by it, or signed
    /// out: a grant ends as at a lock.
    SessionAway,
    /// The face's window put this icon in the tray, from the view of this number: the face's
    /// report to the core, once for each view, when the tray takes its icon, at the view or when the
    /// taskbar comes (`Reports`). Only a face program says it (`Ui::create` with `face`).
    Shown(Icon, u64),
    /// The face's window heard the core's ask for a sign of life: its answer goes from the window's
    /// own thread, so a window that hangs gives none. Only a face program says it.
    Alive,
    /// Something outside asked the window to close (as "taskkill" without /F does): this face ends,
    /// and the core starts a new one. Only the menu's Stop RigWake Screen puts the core to sleep.
    CloseAsked,
}

/// What a `WM_WTSSESSION_CHANGE` code makes: the lock and unlock, and the four ways the session
/// goes away from the owner. The rest tell nothing the session needs.
fn session_change(code: u32) -> Option<UiEvent> {
    match code {
        WTS_SESSION_LOCK => Some(UiEvent::Locked(true)),
        WTS_SESSION_UNLOCK => Some(UiEvent::Locked(false)),
        WTS_CONSOLE_DISCONNECT | WTS_REMOTE_CONNECT | WTS_REMOTE_DISCONNECT | WTS_SESSION_LOGOFF => {
            Some(UiEvent::SessionAway)
        }
        _ => None,
    }
}

/// The stops at the PC that the tray hears: Stop control, Stop watching, Allow control's untick,
/// stage 3's untick of Allow away from home (rule 9), Stop RigWake Screen, a close asked of the
/// window, the end of Windows' session, Windows' lock and its session going away. Each raises the
/// kill switch's stopped mark on the tray's thread before the session hears of it, so input for the
/// grant stops even while the session's thread is busy. The stop hotkey is heard by its own thread,
/// not here.
fn raises_stop(event: UiEvent) -> bool {
    matches!(
        event,
        UiEvent::Menu(
            MenuChoice::StopControl
                | MenuChoice::StopWatching
                | MenuChoice::AllowControl(false)
                | MenuChoice::AllowAway(false)
                | MenuChoice::StopScreen
        )
            | UiEvent::EndSession
            | UiEvent::Locked(true)
            | UiEvent::SessionAway
            | UiEvent::CloseAsked
    )
}

/// Passes `event` on to `events`, raising the stopped mark first when it is a stop.
fn pass_on(kill: &KillSwitch, events: &dyn Fn(UiEvent), event: UiEvent) {
    if raises_stop(event) {
        kill.raise();
    }
    events(event);
}

/// What the face says to the core for `event` (`parts`'s messages): a menu choice, or one of
/// Windows' notices. Open log folder is the face's own: None. Every
/// choice is sorted here, with no catch-all, so one added later has to be sorted too.
pub fn says(event: UiEvent) -> Option<FromFace> {
    let said = match event {
        UiEvent::Menu(choice) => match choice {
            MenuChoice::StopControl => FromFace::StopControl,
            MenuChoice::StopWatching => FromFace::StopWatching,
            // Unticking takes access away at once. A click on the unticked item only asks.
            MenuChoice::AllowControl(false) => FromFace::AllowOff,
            MenuChoice::AllowControl(true) => FromFace::AllowAsk,
            // The same for Allow away from home: its untick takes away, its click on the unticked
            // item only asks (rule 9).
            MenuChoice::AllowAway(false) => FromFace::AwayOff,
            MenuChoice::AllowAway(true) => FromFace::AwayAsk,
            // The lock at the end: its untick only asks, its tick stands at once.
            MenuChoice::EndLock(false) => FromFace::EndLockAsk,
            MenuChoice::EndLock(true) => FromFace::EndLockOn,
            MenuChoice::TimerClear => FromFace::TimerClear,
            // The session ends and the core sleeps until a wake.
            MenuChoice::StopScreen => FromFace::Sleep,
            MenuChoice::OpenLogFolder => return None,
            #[cfg(feature = "dev")]
            MenuChoice::Drop(seconds) => FromFace::DevDrop(seconds),
            #[cfg(feature = "dev")]
            MenuChoice::PretendLocked(on) => FromFace::DevLocked(on),
        },
        UiEvent::Locked(true) => FromFace::Session(SessionNews::Locked),
        UiEvent::Locked(false) => FromFace::Session(SessionNews::Unlocked),
        UiEvent::Resumed => FromFace::Session(SessionNews::Resumed),
        UiEvent::EndSession => FromFace::Session(SessionNews::End),
        UiEvent::SessionAway => FromFace::Session(SessionNews::Away),
        UiEvent::Shown(icon, n) => FromFace::Shown(icon, n),
        UiEvent::Alive => FromFace::Alive,
        UiEvent::CloseAsked => FromFace::Close,
    };
    Some(said)
}

/// The text of the notice when a session's link comes up.
const NOTICE: &str = "Your phone started watching this screen";

/// The notice at each grant. The development build registers no hotkey and touches nothing, so
/// the installed build's words would be wrong twice there: it has its own, and holds only those.
#[cfg(feature = "dev")]
const CONTROL_NOTICE: &str = "(dev) The test page is controlling the test pattern. Nothing on this PC is touched.";
#[cfg(not(feature = "dev"))]
const CONTROL_NOTICE: &str = "Your phone is controlling this PC. Press Ctrl+Alt+Backspace to stop.";

/// The words of the notice at each grant, in this build.
pub fn control_notice() -> &'static str {
    CONTROL_NOTICE
}

/// The tray's notices.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Notice {
    /// A session's link came up.
    Watching,
    /// A grant was given: a warning.
    Control,
    /// One of the bond's: a warning.
    Bond(bond::Notice),
    /// Why no ask was started (reading 15): a warning.
    Ask(AskNotice),
    /// Stage 3's away notices: a warning.
    Away(AwayNotice),
}

/// Stage 3's notices about the away path, in the design's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AwayNotice {
    /// An away session's link came up.
    Watching,
    /// A wrong away code was tried.
    Wrong,
    /// Too many wrong codes switched Allow away from home off.
    Limit,
}

impl AwayNotice {
    /// Its words.
    fn text(self) -> &'static str {
        match self {
            AwayNotice::Watching => "Your phone started watching this screen from outside your home.",
            AwayNotice::Wrong => "A wrong away code was tried.",
            AwayNotice::Limit => "Allow away from home was switched off: too many wrong codes.",
        }
    }
}

/// Reading 15's notices: with no administrator half no ask is started, and the tray says why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AskNotice {
    /// The owner's account is a standard one.
    NoAdmin,
    /// Windows' permission prompt is switched off.
    NoPrompt,
}

impl AskNotice {
    /// Its words, one sentence the owner can act on.
    fn text(self) -> &'static str {
        match self {
            AskNotice::NoAdmin => "Allow control needs an administrator's account.",
            AskNotice::NoPrompt => "Allow control needs Windows' permission prompt switched on.",
        }
    }
}

// The window's own messages: the icon's callback, then the `UiHandle` posts.
const WM_TRAY: u32 = WM_APP + 1;
const WM_SHOW: u32 = WM_APP + 2;
const WM_NOTICE: u32 = WM_APP + 3;
const WM_FINISH: u32 = WM_APP + 4;
const WM_CONTROL_NOTICE: u32 = WM_APP + 5;
const WM_NOT_HIDDEN_NOTICE: u32 = WM_APP + 6;
const WM_UNCONFIRMED_NOTICE: u32 = WM_APP + 7;
const WM_ALIVE: u32 = WM_APP + 8;
/// Development build, `face freeze`: the face's window stops for good.
#[cfg(feature = "dev")]
const WM_DEV_FREEZE: u32 = WM_APP + 9;
const WM_NO_ADMIN_NOTICE: u32 = WM_APP + 10;
const WM_NO_PROMPT_NOTICE: u32 = WM_APP + 11;
const WM_AWAY_WATCHING_NOTICE: u32 = WM_APP + 12;
const WM_AWAY_WRONG_NOTICE: u32 = WM_APP + 13;
const WM_AWAY_LIMIT_NOTICE: u32 = WM_APP + 14;

/// The window's message for one of stage 3's away notices.
fn away_message(notice: AwayNotice) -> u32 {
    match notice {
        AwayNotice::Watching => WM_AWAY_WATCHING_NOTICE,
        AwayNotice::Wrong => WM_AWAY_WRONG_NOTICE,
        AwayNotice::Limit => WM_AWAY_LIMIT_NOTICE,
    }
}

/// The away notice a window message stands for, if it is one.
fn away_notice_of(message: u32) -> Option<AwayNotice> {
    match message {
        WM_AWAY_WATCHING_NOTICE => Some(AwayNotice::Watching),
        WM_AWAY_WRONG_NOTICE => Some(AwayNotice::Wrong),
        WM_AWAY_LIMIT_NOTICE => Some(AwayNotice::Limit),
        _ => None,
    }
}

/// The window's message for one of reading 15's notices.
fn ask_message(notice: AskNotice) -> u32 {
    match notice {
        AskNotice::NoAdmin => WM_NO_ADMIN_NOTICE,
        AskNotice::NoPrompt => WM_NO_PROMPT_NOTICE,
    }
}

/// Reading 15's notice a window message stands for, if it is one.
fn ask_notice_of(message: u32) -> Option<AskNotice> {
    match message {
        WM_NO_ADMIN_NOTICE => Some(AskNotice::NoAdmin),
        WM_NO_PROMPT_NOTICE => Some(AskNotice::NoPrompt),
        _ => None,
    }
}

/// The window's message for one of the bond's notices.
fn bond_message(notice: bond::Notice) -> u32 {
    match notice {
        bond::Notice::NotHidden => WM_NOT_HIDDEN_NOTICE,
        bond::Notice::Unconfirmed => WM_UNCONFIRMED_NOTICE,
    }
}

/// The bond's notice a window message stands for, if it is one.
fn bond_notice_of(message: u32) -> Option<bond::Notice> {
    match message {
        WM_NOT_HIDDEN_NOTICE => Some(bond::Notice::NotHidden),
        WM_UNCONFIRMED_NOTICE => Some(bond::Notice::Unconfirmed),
        _ => None,
    }
}
/// The icon's number among this window's icons (it has one).
const TRAY_ID: u32 = 1;
/// The timer that tries again to ask for the lock notices.
const LOCK_TIMER: usize = 1;
const CLASS: PCWSTR = w!("RigWakeScreenTray");

/// What the window and the handles share.
#[derive(Default)]
struct Shared {
    /// The newest view sent, until the window takes it, with its number (`parts::View::n`).
    view: Option<(TrayView, u64)>,
    /// Allow control as the session has it now, read as the menu opens.
    allow: AllowItem,
    /// Stage 3: Allow away from home and the tray's second line, the same way.
    away: AllowItem,
    line: AwayLine,
    /// Part G: the last away session, for the same line.
    last: Last,
    /// Lock the PC after away control, the same way.
    end_lock: AllowItem,
    /// The Timer's next sleep and next wake, the same way: unix seconds, 0 for none.
    timer: (u64, u64),
    /// Development build: whether Pretend the PC is locked is ticked.
    #[cfg(feature = "dev")]
    pretend_locked: bool,
}

/// The shared state, also after a thread panicked while holding it (its values are whole).
fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The way other threads reach the window: each call posts it a message. Calls after the
/// window has gone do nothing.
#[derive(Clone)]
pub struct UiHandle {
    window: isize,
    shared: Arc<Mutex<Shared>>,
}

impl UiHandle {
    /// Shows `view`: its icon, and its status in the tip and at the top of the menu.
    pub fn show(&self, view: TrayView) {
        self.show_numbered(view, 0);
    }

    /// Shows `view`, whose number is `n`: a face's `shown` gives it back.
    fn show_numbered(&self, view: TrayView, n: u64) {
        lock(&self.shared).view = Some((view, n));
        self.post(WM_SHOW);
    }

    /// Shows the notice "Your phone started watching this screen".
    pub fn notify(&self) {
        self.post(WM_NOTICE);
    }

    /// Shows the warning at a grant: `control_notice`'s words.
    pub fn notify_control(&self) {
        self.post(WM_CONTROL_NOTICE);
    }

    /// Shows one of the bond's warnings, in its words.
    pub fn notify_bond(&self, notice: bond::Notice) {
        self.post(bond_message(notice));
    }

    /// Sets what the menu shows of Allow control from now on, as the session has it.
    pub fn set_allow(&self, allow: AllowItem) {
        lock(&self.shared).allow = allow;
    }

    /// Sets what the menu shows of Allow away from home, and its second line with the last away
    /// session, from now on.
    fn set_away(&self, away: AllowItem, line: AwayLine, last: Last) {
        let mut shared = lock(&self.shared);
        shared.away = away;
        shared.line = line;
        shared.last = last;
    }

    /// Sets what the menu shows of Lock the PC after away control from now on.
    fn set_end_lock(&self, end_lock: AllowItem) {
        lock(&self.shared).end_lock = end_lock;
    }

    /// Takes the icon away and ends `Ui::pump`.
    pub fn close(&self) {
        self.post(WM_FINISH);
    }

    /// Does what the core said (`parts`'s messages): shows a view or a notice. A development
    /// press of a menu item gives back what that item says, for the caller to pass on as a click
    /// would. The installed face's `lock` is Windows' lock (`local/lock.rs`), called as the user;
    /// the core reads 2 s later whether the PC locked. The development build's face never locks
    /// the PC: its `lock` is the pretend lock, as the menu's Pretend the PC is locked, and the
    /// core's own read 2 s later still says unlocked.
    pub fn hear(&self, said: ToFace) -> Option<FromFace> {
        match said {
            ToFace::View(view) => {
                self.set_allow(view.allow);
                self.set_away(view.away, view.line, view.last);
                self.set_end_lock(view.end_lock);
                lock(&self.shared).timer = (view.next_sleep, view.next_wake);
                #[cfg(feature = "dev")]
                self.set_pretend_locked(view.locked);
                self.show_numbered(TrayView { icon: view.icon, status: view.status }, view.n);
            }
            ToFace::Notice(kind) => match kind {
                NoticeKind::Watching => self.notify(),
                NoticeKind::Control => self.notify_control(),
                NoticeKind::NotHidden => self.notify_bond(bond::Notice::NotHidden),
                NoticeKind::Unconfirmed => self.notify_bond(bond::Notice::Unconfirmed),
                NoticeKind::NoAdmin => self.post(ask_message(AskNotice::NoAdmin)),
                NoticeKind::NoPrompt => self.post(ask_message(AskNotice::NoPrompt)),
                NoticeKind::AwayWatching => self.post(away_message(AwayNotice::Watching)),
                NoticeKind::AwayWrong => self.post(away_message(AwayNotice::Wrong)),
                NoticeKind::AwayLimit => self.post(away_message(AwayNotice::Limit)),
            },
            #[cfg(feature = "dev")]
            ToFace::Lock => return Some(FromFace::DevLocked(true)),
            #[cfg(all(not(feature = "dev"), feature = "inject"))]
            ToFace::Lock => {
                let _ = crate::local::lock::lock_pc();
            }
            #[cfg(not(any(feature = "dev", feature = "inject")))]
            ToFace::Lock => {}
            // The window answers it on its own thread.
            ToFace::Alive => self.post(WM_ALIVE),
            // The face program's own (`face.rs`): the window has no part in it.
            ToFace::Suspend => {}
            #[cfg(feature = "dev")]
            ToFace::DevPress(item) => return Some(item.said()),
            #[cfg(feature = "dev")]
            ToFace::DevFreeze => self.post(WM_DEV_FREEZE),
            // As something outside asks it ("taskkill" without /F): Windows' own close message.
            #[cfg(feature = "dev")]
            ToFace::DevClose => self.post(WM_CLOSE),
            // The face program's own (`face.rs`): what it says, not what the window shows.
            #[cfg(feature = "dev")]
            ToFace::DevFlood | ToFace::DevLate => {}
        }
        None
    }

    /// Development build: ticks or unticks Pretend the PC is locked, as the session thread
    /// took it: from the menu's item, or the test channel's `lock on` or `lock off`.
    #[cfg(feature = "dev")]
    pub fn set_pretend_locked(&self, on: bool) {
        lock(&self.shared).pretend_locked = on;
    }

    fn post(&self, message: u32) {
        // SAFETY: posting only queues a message with no pointers in it; a window that is
        // gone makes the call fail, which changes nothing.
        let _ = unsafe { PostMessageW(Some(HWND(self.window as *mut c_void)), message, WPARAM(0), LPARAM(0)) };
    }
}

/// The tray's window and icons. It belongs to the thread that made it, which runs `pump`.
pub struct Ui {
    window: HWND,
    /// Owned: made in `create`, freed in drop, once the window can no longer reach it.
    state: *mut Window,
}

impl Ui {
    /// Makes the hidden window (top-level, never shown, so Windows' broadcasts reach it),
    /// puts the icon in the tray and asks for the lock notices. Every event goes to `events`, on
    /// this thread, Open log folder too, which the face program opens; a stop at the PC raises
    /// `kill`'s stopped mark first. The development build's tip and menu are its own, chosen when
    /// it is built. `face`: the window is the split build's face program, which reports each icon it
    /// puts in the tray (`UiEvent::Shown`).
    pub fn create(
        kill: KillSwitch,
        face: bool,
        events: impl Fn(UiEvent) + 'static,
    ) -> Result<(Ui, UiHandle), String> {
        // SAFETY: with no name the call gives this program's own module; nothing to free.
        let instance: HINSTANCE = unsafe { GetModuleHandleW(PCWSTR::null()) }
            .map_err(|error| format!("finding the program's module: {error}"))?
            .into();
        // SAFETY: reads one number of the system's settings.
        let side = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as u32;
        let icons = Icons::new(side)?;
        // SAFETY: the name is a constant, zero-ended text.
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        // SAFETY: `class` is whole and lives through the call; its procedure has the right
        // type and its name is a constant. A second Ui in this process finds the class there.
        if unsafe { RegisterClassExW(&class) } == 0 && WIN32_ERROR::from_thread() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(format!("registering the tray window: {}", windows::core::Error::from_thread()));
        }
        // SAFETY: the class is registered and the names are constant texts. No size, no
        // parent, no menu; the window is never shown.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS,
                w!("RigWake screen"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .map_err(|error| format!("making the tray window: {error}"))?;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let state = Box::into_raw(Box::new(Window {
            events: Box::new(events),
            kill,
            shared: shared.clone(),
            icons,
            face,
            reports: Reports::default(),
            taskbar_created,
            view: RefCell::new(TrayView { icon: Icon::Idle, status: "Starting".into() }),
            closed: Cell::new(false),
            hears_locks: Cell::new(false),
        }));
        // SAFETY: the window is this thread's. The pointer stays valid until `Ui`'s drop,
        // which clears it before freeing the state; until now the procedure saw 0.
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, state as isize) };
        let ui = Ui { window, state };
        let started = ui.window_state();
        // Without a taskbar yet (early at sign-in) the icon comes with "TaskbarCreated", and so
        // does a face's report of the newest view, if it wasn't reported yet.
        started.put_icon(window, NIM_ADD);
        started.listen_for_locks(window);
        Ok((ui, UiHandle { window: window.0 as isize, shared }))
    }

    /// Runs the thread's messages until `UiHandle::close`, then takes the icon away. Gives
    /// the exit code `PostQuitMessage` was given (0), or 1 if the message loop failed.
    pub fn pump(self) -> i32 {
        let mut message = MSG::default();
        loop {
            // SAFETY: `message` is ours to fill. No window filter: the tray window's
            // messages, the thread's own and WM_QUIT all come here.
            let got = unsafe { GetMessageW(&mut message, None, 0, 0) };
            match got.0 {
                0 => return message.wParam.0 as i32,
                -1 => return 1,
                _ => {
                    // SAFETY: `message` was just filled by GetMessageW.
                    let _ = unsafe { TranslateMessage(&message) };
                    // SAFETY: as above; the window's procedure runs inside this call.
                    unsafe { DispatchMessageW(&message) };
                }
            }
        }
    }

    fn window_state(&self) -> &Window {
        // SAFETY: `state` came from Box::into_raw in `create` and is freed only in drop.
        // Everything in it that changes is in a Cell, RefCell or Mutex, so shared
        // references to it are all that is ever made.
        unsafe { &*self.state }
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        // Does nothing if the window has already finished.
        self.window_state().finish(self.window);
        // SAFETY: a window handle is safe to ask about even after it is destroyed.
        if unsafe { IsWindow(Some(self.window)) }.as_bool() {
            // SAFETY: the window is this thread's; from here on its procedure sees 0.
            unsafe { SetWindowLongPtrW(self.window, GWLP_USERDATA, 0) };
        }
        // SAFETY: made by Box::into_raw in `create`; the window no longer reaches it.
        drop(unsafe { Box::from_raw(self.state) });
    }
}

/// When a face's window reports its icon to the core (`UiEvent::Shown`): once for each view, when
/// the tray takes its icon, at the view or when the taskbar comes. The core needs no second report:
/// each time it needs the face's word again it sends a new view.
#[derive(Debug, Default)]
pub(crate) struct Reports {
    /// The newest view the window was told to show: its icon and its number. None before the first.
    newest: Cell<Option<(Icon, u64)>>,
    /// The number of the view last reported.
    reported: Cell<Option<u64>>,
}

impl Reports {
    /// The window was told to show `icon`, of view `n`: the newest view from now on. Said before the
    /// icon is put, since Windows may hand the window the taskbar's message inside that call.
    pub(crate) fn told(&self, icon: Icon, n: u64) {
        self.newest.set(Some((icon, n)));
    }

    /// The window put its icon in the tray just now, at a view or as the taskbar came, and `took` is
    /// the tray's own answer. The newest view is reported if the tray took it, once only. Any program
    /// of the owner's can send the window the taskbar's message: the message alone reports nothing,
    /// and sent again it makes no more reports. Before the first view the icon is the window's own
    /// "Starting", which is no view of the core's.
    pub(crate) fn put(&self, took: bool) -> Option<UiEvent> {
        let (icon, n) = self.newest.get()?;
        if !took || self.reported.get() == Some(n) {
            return None;
        }
        self.reported.set(Some(n));
        Some(UiEvent::Shown(icon, n))
    }
}

/// The window's state, reached from its procedure through GWLP_USERDATA.
struct Window {
    events: Box<dyn Fn(UiEvent)>,
    /// The kill switch the input side reads: the tray's stops raise its mark (`pass_on`).
    kill: KillSwitch,
    shared: Arc<Mutex<Shared>>,
    icons: Icons,
    /// The split build's face program: see `Ui::create`.
    face: bool,
    /// What a face reports of its icon, and when.
    reports: Reports,
    taskbar_created: u32,
    /// The view shown now.
    view: RefCell<TrayView>,
    closed: Cell<bool>,
    hears_locks: Cell<bool>,
}

/// The tray window's procedure. It runs on the thread that made the window, inside
/// `pump`'s dispatch (and inside the menu's own loop), so the same Window can be reached
/// again while a call is running: nothing borrowed is held across a Windows call.
extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: 0, or the pointer `Ui::create` put there, which `Ui`'s drop clears before
    // freeing what it points at.
    let state = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *const Window;
    // SAFETY: as above; only shared references are made (see `Ui::window_state`).
    if let Some(state) = unsafe { state.as_ref() } {
        if let Some(result) = state.handle(window, message, wparam, lparam) {
            return result;
        }
    }
    // SAFETY: the arguments are the ones Windows gave this call.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

impl Window {
    /// Handles one message, or None to leave it to Windows.
    fn handle(&self, window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match message {
            WM_TRAY => {
                // Version 4: the event in the low word of lparam; where on the screen, x in
                // the low word of wparam and y in the high one, both signed (a monitor may
                // sit left of or above the main one). A right click (or Shift+F10) comes as
                // WM_CONTEXTMENU, a left click as NIN_SELECT. The keyboard's select is left
                // out: Windows may send it twice for one key, which would open the menu again.
                let event = lparam.0 as u32 & 0xffff;
                if matches!(event, WM_CONTEXTMENU | NIN_SELECT) {
                    let x = i32::from(wparam.0 as u16 as i16);
                    let y = i32::from((wparam.0 >> 16) as u16 as i16);
                    self.open_menu(window, x, y);
                }
            }
            WM_SHOW => {
                let view = lock(&self.shared).view.take();
                if let Some((view, n)) = view {
                    let icon = view.icon;
                    self.view.replace(view);
                    self.reports.told(icon, n);
                    let took = self.put_icon(window, NIM_MODIFY) || self.put_icon(window, NIM_ADD);
                    // A face reports each view once, when the tray takes its icon: with no taskbar,
                    // nothing is shown, and the report comes with "TaskbarCreated".
                    if let Some(said) = self.reports.put(took)
                        && self.face
                    {
                        self.send(said);
                    }
                }
            }
            WM_ALIVE => {
                if self.face {
                    self.send(UiEvent::Alive);
                }
            }
            // A face's window that hangs: from here it answers nothing, and the core ends it.
            #[cfg(feature = "dev")]
            WM_DEV_FREEZE if self.face => loop {
                std::thread::sleep(std::time::Duration::from_secs(3_600));
            },
            WM_NOTICE => notice(window, Notice::Watching),
            WM_CONTROL_NOTICE => notice(window, Notice::Control),
            WM_NOT_HIDDEN_NOTICE | WM_UNCONFIRMED_NOTICE => {
                if let Some(said) = bond_notice_of(message) {
                    notice(window, Notice::Bond(said));
                }
            }
            WM_NO_ADMIN_NOTICE | WM_NO_PROMPT_NOTICE => {
                if let Some(said) = ask_notice_of(message) {
                    notice(window, Notice::Ask(said));
                }
            }
            WM_AWAY_WATCHING_NOTICE | WM_AWAY_WRONG_NOTICE | WM_AWAY_LIMIT_NOTICE => {
                if let Some(said) = away_notice_of(message) {
                    notice(window, Notice::Away(said));
                }
            }
            WM_FINISH => self.finish(window),
            WM_WTSSESSION_CHANGE => {
                if let Some(event) = session_change(wparam.0 as u32) {
                    self.send(event);
                }
            }
            WM_POWERBROADCAST => {
                if wparam.0 as u32 == PBT_APMRESUMEAUTOMATIC {
                    self.send(UiEvent::Resumed);
                }
                return Some(LRESULT(1));
            }
            WM_QUERYENDSESSION => return Some(LRESULT(1)),
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    self.send(UiEvent::EndSession);
                }
            }
            // Someone asked the program to close (as "taskkill" without /F does): say so to the
            // core, which closes the pipe. Then the icon goes and this face ends.
            WM_CLOSE => self.send(UiEvent::CloseAsked),
            WM_TIMER if wparam.0 == LOCK_TIMER => self.listen_for_locks(window),
            // SAFETY: only posts WM_QUIT to this thread, which ends `pump`.
            WM_DESTROY => unsafe { PostQuitMessage(0) },
            // The taskbar started again (Explorer restarted, or started after us): the
            // icon must be added again. If it is still there, it is brought up to date. A face
            // reports the newest view here, if the tray took it now and it wasn't reported yet.
            other if other != 0 && other == self.taskbar_created => {
                let took = self.put_icon(window, NIM_ADD) || self.put_icon(window, NIM_MODIFY);
                if let Some(said) = self.reports.put(took)
                    && self.face
                {
                    self.send(said);
                }
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    /// Puts the icon in the tray (`NIM_ADD`, then version 4 for its messages) or changes it
    /// (`NIM_MODIFY`) to show the view. False when the tray refused, as it does with no
    /// taskbar running.
    fn put_icon(&self, window: HWND, how: NOTIFY_ICON_MESSAGE) -> bool {
        let view = self.view.borrow().clone();
        let mut data = icon_data(window);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = self.icons.get(view.icon);
        fill(&mut data.szTip, &tip(&view));
        // SAFETY: `data` is whole, its size is set, and it lives through the call; the shell
        // keeps a copy of what it needs. The icon handle stays valid while the window lives.
        let done = unsafe { Shell_NotifyIconW(how, &data) }.as_bool();
        if done && how == NIM_ADD {
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            // SAFETY: as above.
            let _ = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) };
        }
        done
    }

    /// Takes the icon away, stops the lock notices, and destroys the window, which ends the
    /// pump. Only the first call does anything.
    fn finish(&self, window: HWND) {
        if self.closed.replace(true) {
            return;
        }
        let data = icon_data(window);
        // SAFETY: as in `put_icon`.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
        if self.hears_locks.get() {
            // SAFETY: the window is this thread's and still there.
            let _ = unsafe { WTSUnRegisterSessionNotification(window) };
        }
        // SAFETY: as above; a timer that isn't running makes the call fail, which is fine.
        let _ = unsafe { KillTimer(Some(window), LOCK_TIMER) };
        // SAFETY: as above. WM_DESTROY comes inside this call and posts WM_QUIT.
        let _ = unsafe { DestroyWindow(window) };
    }

    /// Asks for Windows' lock and unlock notices. Early at sign-in the service behind them
    /// may not be up yet: then it tries again every 2 s until it is. The notices tell only
    /// the changes from then on, so the state at that moment is asked for and passed on as
    /// if it were one; a change in between comes as a notice too, and a repeat changes
    /// nothing for the session.
    fn listen_for_locks(&self, window: HWND) {
        if self.hears_locks.get() || self.closed.get() {
            return;
        }
        // SAFETY: the window is this thread's and still there.
        if unsafe { WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) }.is_ok() {
            self.hears_locks.set(true);
            // SAFETY: as above.
            let _ = unsafe { KillTimer(Some(window), LOCK_TIMER) };
            if let Some(locked) = session_locked() {
                self.send(UiEvent::Locked(locked));
            }
        } else {
            // SAFETY: as above; the same timer again only resets it. It comes as WM_TIMER.
            unsafe { SetTimer(Some(window), LOCK_TIMER, 2_000, None) };
        }
    }

    /// Shows the menu at (x, y) and passes the choice on through `events`.
    fn open_menu(&self, window: HWND, x: i32, y: i32) {
        let view = self.view.borrow().clone();
        let watching = watching(view.icon);
        // Only the development build has the test items, the pretend lock's tick among them.
        #[cfg(feature = "dev")]
        let test_items = Some(lock(&self.shared).pretend_locked);
        #[cfg(not(feature = "dev"))]
        let test_items = None;
        let (allow, away, end_lock, line, last, (next_sleep, next_wake)) = {
            let shared = lock(&self.shared);
            (shared.allow, shared.away, shared.end_lock, shared.line, shared.last, shared.timer)
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs());
        let line = second_line(line, last, now, local_hour_minute);
        let mut items = menu(&view, watching, allow, away, end_lock, &line, test_items);
        add_timer(&mut items, &timer_line(next_sleep, next_wake, now, &local_ahead));
        let Some(choice) = show_menu(window, &items, x, y) else {
            return;
        };
        // Pretend the PC is locked and Allow control go on with the value they set: the session
        // thread sets the tick to what it took, so the two can't come apart.
        self.send(UiEvent::Menu(choice));
    }

    /// Passes `event` on to the session, a stop raising the stopped mark first, here.
    fn send(&self, event: UiEvent) {
        pass_on(&self.kill, &*self.events, event);
    }
}

/// Whether this session is locked now, as Windows tells it. None when it can't tell. The split
/// build's core asks it too before it believes a face's unlock.
pub fn session_locked() -> Option<bool> {
    let mut buffer = PWSTR::null();
    let mut bytes = 0u32;
    // SAFETY: both places for the answer are ours and live through the call. On success
    // Windows puts its own memory in `buffer`, freed below.
    unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut bytes,
        )
    }
    .ok()?;
    let locked = if !buffer.is_null() && bytes as usize >= size_of::<WTSINFOEXW>() {
        // SAFETY: Windows wrote `bytes` bytes there, enough for a WTSINFOEXW, which is plain
        // numbers that any bits make; it is copied out without assuming its alignment.
        let info = unsafe { buffer.0.cast::<WTSINFOEXW>().read_unaligned() };
        locked_from(&info)
    } else {
        None
    };
    if !buffer.is_null() {
        // SAFETY: the memory WTSQuerySessionInformationW gave, freed once, here.
        unsafe { WTSFreeMemory(buffer.0.cast()) };
    }
    locked
}

/// Whether the session is locked, read from `WTSSessionInfoEx`'s answer: its level 1 flags
/// say locked or unlocked. None for any other level or flag (Windows doesn't know). The flags
/// mean the opposite only on Windows 7 and Server 2008 R2, which aren't supported.
fn locked_from(info: &WTSINFOEXW) -> Option<bool> {
    if info.Level != 1 {
        return None;
    }
    // SAFETY: level 1 means the union holds WTSInfoExLevel1; the flags are a number any
    // bits make.
    let flags = unsafe { info.Data.WTSInfoExLevel1.SessionFlags };
    match flags as u32 {
        WTS_SESSIONSTATE_LOCK => Some(true),
        WTS_SESSIONSTATE_UNLOCK => Some(false),
        _ => None,
    }
}

/// The part of a NOTIFYICONDATAW that names this window's icon.
fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: TRAY_ID, ..Default::default() }
}

/// What the tray is told for `notice`: the program's name over its words, with the info icon
/// when a link comes up and the warning icon at a grant and for the bond's.
fn notice_data(window: HWND, notice: Notice) -> NOTIFYICONDATAW {
    let (text, icon) = match notice {
        Notice::Watching => (NOTICE, NIIF_INFO),
        Notice::Control => (control_notice(), NIIF_WARNING),
        Notice::Bond(said) => (said.text(), NIIF_WARNING),
        Notice::Ask(said) => (said.text(), NIIF_WARNING),
        Notice::Away(said) => (said.text(), NIIF_WARNING),
    };
    let mut data = icon_data(window);
    data.uFlags = NIF_INFO;
    fill(&mut data.szInfoTitle, NAME);
    fill(&mut data.szInfo, text);
    data.dwInfoFlags = icon;
    data
}

/// Shows `notice`: one of Windows' notifications, from the tray icon. Windows may drop or
/// hold it back (quiet time, a full-screen program).
fn notice(window: HWND, notice: Notice) {
    let data = notice_data(window, notice);
    // SAFETY: as in `Window::put_icon`.
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

/// Shows `items` as a pop-up menu at (x, y) and waits for the owner. Gives the choice, or
/// None when the menu was closed without one.
fn show_menu(window: HWND, items: &[MenuItem], x: i32, y: i32) -> Option<MenuChoice> {
    // SAFETY: no arguments; the empty menu is destroyed below.
    let popup = unsafe { CreatePopupMenu() }.ok()?;
    let mut whole = true;
    for (index, item) in items.iter().enumerate() {
        let added = if item.is_separator() {
            // SAFETY: `popup` is the menu made above; a separator has no text.
            unsafe { AppendMenuW(popup, MF_SEPARATOR, 0, PCWSTR::null()) }
        } else {
            let mut flags = MF_STRING;
            if !item.enabled {
                flags |= MF_GRAYED;
            }
            if item.checked {
                flags |= MF_CHECKED;
            }
            // A single '&' would underline the next letter instead of showing.
            let label = wide(&item.label.replace('&', "&&"));
            // SAFETY: `popup` is the menu made above; `label` is zero-ended and lives
            // through the call, and the menu keeps a copy. The item's number is its place
            // plus one, as 0 means "no choice".
            unsafe { AppendMenuW(popup, flags, index + 1, PCWSTR(label.as_ptr())) }
        };
        whole &= added.is_ok();
    }
    let mut chosen = 0;
    if whole {
        // SAFETY: the window is this thread's. It must be in front, or the menu doesn't
        // close when the owner clicks elsewhere.
        let _ = unsafe { SetForegroundWindow(window) };
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
        // SAFETY: `popup` and the window are this thread's. With TPM_RETURNCMD the call
        // gives the chosen item's number, or 0, and sends the window nothing.
        chosen = unsafe { TrackPopupMenu(popup, flags, x, y, None, window, None) }.0;
        // SAFETY: as above. A message after the menu lets its own loop end cleanly, as
        // Microsoft advises for menus of tray icons.
        let _ = unsafe { PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0)) };
    }
    // SAFETY: the menu made above, no longer shown.
    let _ = unsafe { DestroyMenu(popup) };
    let index = usize::try_from(chosen).ok()?.checked_sub(1)?;
    items.get(index)?.choice
}

/// The six icons, made once at the tray's size. Dropping them destroys them.
struct Icons(Vec<HICON>);

impl Icons {
    fn new(side: u32) -> Result<Icons, String> {
        let mut icons = Icons(Vec::with_capacity(6));
        for icon in [Icon::NotPaired, Icon::Idle, Icon::Watching, Icon::Paused, Icon::Error, Icon::Controlled] {
            icons.0.push(make_icon(icon, side)?);
        }
        Ok(icons)
    }

    fn get(&self, icon: Icon) -> HICON {
        // Made in the order of `Icon`, so its number is its place.
        self.0.get(icon as usize).copied().unwrap_or_default()
    }
}

impl Drop for Icons {
    fn drop(&mut self) {
        for &icon in &self.0 {
            // SAFETY: made by CreateIcon and destroyed only here; the tray icon that used
            // it has been taken away by then (the window finishes before its state drops).
            let _ = unsafe { DestroyIcon(icon) };
        }
    }
}

/// One icon from `icon_pixels`, with the mask Windows also wants: one bit a pixel, rows
/// padded to 16 bits, set where the icon is clear.
fn make_icon(icon: Icon, side: u32) -> Result<HICON, String> {
    let colour = icon_pixels(icon, side);
    let width = side as usize;
    let stride = width.div_ceil(16) * 2;
    let mut mask = vec![0u8; stride * width];
    for (index, pixel) in colour.chunks_exact(4).enumerate() {
        if pixel[3] == 0 {
            let (row, column) = (index / width, index % width);
            mask[row * stride + column / 8] |= 0x80 >> (column % 8);
        }
    }
    let side = i32::try_from(side).map_err(|_| "the icon is too large".to_string())?;
    // SAFETY: both arrays hold what `side` × `side` needs (`mask` one bit a pixel in rows
    // of `stride` bytes, `colour` four bytes a pixel) and live through the call, which
    // copies them.
    unsafe { CreateIcon(None, side, side, 1, 32, mask.as_ptr(), colour.as_ptr()) }
        .map_err(|error| format!("making the tray icon: {error}"))
}

/// The icon's tip: the program's name, and the status after it.
fn tip(view: &TrayView) -> String {
    if view.status.is_empty() { TIP_NAME.to_string() } else { format!("{TIP_NAME}: {}", view.status) }
}

/// Copies `text` into a fixed field as UTF-16 with its zero end, cut to fit (never between
/// the two halves of a pair), and zeroes the rest.
fn fill(field: &mut [u16], text: &str) {
    let room = field.len().saturating_sub(1);
    let mut length = 0;
    for character in text.chars() {
        let mut pair = [0u16; 2];
        let units = character.encode_utf16(&mut pair);
        if length + units.len() > room {
            break;
        }
        field[length..length + units.len()].copy_from_slice(units);
        length += units.len();
    }
    field[length..].fill(0);
}

/// `text` as zero-ended UTF-16.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Icon; 6] = [Icon::NotPaired, Icon::Idle, Icon::Watching, Icon::Paused, Icon::Error, Icon::Controlled];

    fn view(icon: Icon, status: &str) -> TrayView {
        TrayView { icon, status: status.into() }
    }

    fn find(items: &[MenuItem], choice: MenuChoice) -> (&str, bool, bool) {
        let item = items.iter().find(|item| item.choice == Some(choice)).expect("the item is in the menu");
        (item.label.as_str(), item.enabled, item.checked)
    }

    fn choices(items: &[MenuItem]) -> Vec<MenuChoice> {
        items.iter().filter_map(|item| item.choice).collect()
    }

    #[test]
    fn the_menu_for_each_view() {
        for (icon, status) in [
            (Icon::NotPaired, "Not paired"),
            (Icon::Idle, "Ready"),
            (Icon::Watching, "Someone is watching"),
            (Icon::Paused, "PC locked"),
            (Icon::Error, "No supported graphics card encoder"),
        ] {
            for watching in [false, true] {
                let items = menu(&view(icon, status), watching, AllowItem::Absent, AllowItem::Absent, AllowItem::Absent, "", None);
                // The status line first: something to read, not to choose.
                let status_line = MenuItem { label: status.into(), choice: None, enabled: false, checked: false };
                assert_eq!(items[0], status_line);
                // Then four, in this order, with Stop RigWake Screen last. Allow control joins after
                // Stop watching in a build with control (`allow_control_in_the_menu`).
                use MenuChoice::{OpenLogFolder, StopControl, StopScreen, StopWatching};
                assert_eq!(choices(&items), [StopControl, StopWatching, OpenLogFolder, StopScreen]);
                assert_eq!(items.last().and_then(|item| item.choice), Some(StopScreen));
                // Greyed unless the phone is in control.
                assert_eq!(find(&items, StopControl), ("Stop control", false, false));
                assert_eq!(find(&items, StopWatching), ("Stop watching", watching, false));
                assert_eq!(find(&items, OpenLogFolder), ("Open log folder", true, false));
                assert_eq!(find(&items, StopScreen), ("Stop RigWake Screen", true, false));
                // Every other line is a separator: no label, nothing to choose.
                for item in items[1..].iter().filter(|item| item.choice.is_none()) {
                    assert!(item.is_separator() && !item.enabled && !item.checked, "{item:?}");
                }
            }
        }
        // A view with no status still has a status line that isn't a separator.
        let items = menu(&view(Icon::Idle, ""), false, AllowItem::Absent, AllowItem::Absent, AllowItem::Absent, "", None);
        assert!(!items[0].is_separator());
    }

    /// Allow control, after Stop watching: greyed as "Allow control (pair a phone first)" until a
    /// bond exists, then ticked or not. The item carries the other way from its tick: choosing it
    /// unticks a ticked one, and ticks an unticked one. A build without control has none.
    #[test]
    fn allow_control_in_the_menu() {
        use MenuChoice::{AllowControl, OpenLogFolder, StopControl, StopScreen, StopWatching};
        for icon in [Icon::NotPaired, Icon::Idle, Icon::Watching, Icon::Paused, Icon::Error] {
            for (allow, item, choice) in [
                (AllowItem::NoBond, ("Allow control (pair a phone first)", false, false), AllowControl(true)),
                (AllowItem::Off, ("Allow control", true, false), AllowControl(true)),
                (AllowItem::On, ("Allow control", true, true), AllowControl(false)),
            ] {
                let items = menu(&view(icon, "Ready"), false, allow, AllowItem::Absent, AllowItem::Absent, "", None);
                assert_eq!(choices(&items), [StopControl, StopWatching, choice, OpenLogFolder, StopScreen], "{allow:?}");
                assert_eq!(find(&items, choice), item, "{allow:?}");
            }
            let items = menu(&view(icon, "Ready"), false, AllowItem::Absent, AllowItem::Absent, AllowItem::Absent, "", None);
            assert!(!items.iter().any(|item| matches!(item.choice, Some(AllowControl(_)))));
        }
        // Its words hold none of the development texts.
        for words in [ALLOW_CONTROL, ALLOW_CONTROL_NO_BOND] {
            assert!(!words.to_lowercase().contains("allow on") && !words.to_lowercase().contains("allow off"), "{words}");
        }
    }

    /// What the tray shows of Allow control, from the session's facts: nothing without control,
    /// greyed without a bond (whatever the tick), then the tick.
    #[test]
    fn the_allow_item_follows_the_bond_and_the_tick() {
        let facts = |bonded: bool, allow: bool| {
            Some(ControlView { since: None, allow, bonded, elevated: false, hotkey_taken: false })
        };
        assert_eq!(allow_item(None), AllowItem::Absent);
        assert_eq!(allow_item(facts(false, false)), AllowItem::NoBond);
        assert_eq!(allow_item(facts(false, true)), AllowItem::NoBond);
        assert_eq!(allow_item(facts(true, false)), AllowItem::Off);
        assert_eq!(allow_item(facts(true, true)), AllowItem::On);
        // Started as administrator, control is off for the run, but the switch is the same.
        let elevated = Some(ControlView { since: None, allow: true, bonded: true, elevated: true, hotkey_taken: false });
        assert_eq!(allow_item(elevated), AllowItem::On);
    }

    /// The session's thread sets what the item shows; the window reads it as the menu opens.
    #[test]
    fn the_allow_item_is_shared_with_the_window() {
        let handle = UiHandle { window: 0, shared: Arc::new(Mutex::new(Shared::default())) };
        assert_eq!(lock(&handle.shared).allow, AllowItem::Absent);
        for allow in [AllowItem::NoBond, AllowItem::On, AllowItem::Off, AllowItem::Absent] {
            handle.set_allow(allow);
            assert_eq!(lock(&handle.shared).allow, allow);
        }
    }

    /// Stage 3: Allow away from home, after Allow control, in Allow control's four ways: none in a
    /// build with no away path or no control, greyed with no bond, then ticked or not. Its click
    /// carries the other way from its tick. The second line sits under the status, when it has words.
    #[test]
    fn the_menu_shows_the_item_in_each_of_its_four_ways() {
        use MenuChoice::{AllowAway, AllowControl, OpenLogFolder, StopControl, StopScreen, StopWatching};
        for icon in [Icon::NotPaired, Icon::Idle, Icon::Watching, Icon::Paused, Icon::Error] {
            for (away, item, choice) in [
                (AllowItem::NoBond, ("Allow away from home (pair a phone first)", false, false), AllowAway(true)),
                (AllowItem::Off, ("Allow away from home", true, false), AllowAway(true)),
                (AllowItem::On, ("Allow away from home", true, true), AllowAway(false)),
            ] {
                let items = menu(&view(icon, "Ready"), false, AllowItem::Off, away, AllowItem::Absent, "", None);
                let expected = [StopControl, StopWatching, AllowControl(true), choice, OpenLogFolder, StopScreen];
                assert_eq!(choices(&items), expected, "{away:?}");
                assert_eq!(find(&items, choice), item, "{away:?}");
            }
            let items = menu(&view(icon, "Ready"), false, AllowItem::Off, AllowItem::Absent, AllowItem::Absent, "", None);
            assert!(!items.iter().any(|item| matches!(item.choice, Some(AllowAway(_)))));
        }
        // The second line: under the status, greyed, nothing to choose; none when it has no words.
        let items = menu(&view(Icon::Idle, "Ready"), false, AllowItem::Off, AllowItem::On, AllowItem::Absent, "Away from home allowed until 14:02", None);
        assert_eq!(items[1], MenuItem { label: "Away from home allowed until 14:02".into(), choice: None, enabled: false, checked: false });
        assert!(items[2].is_separator());
        let items = menu(&view(Icon::Idle, "Ready"), false, AllowItem::Off, AllowItem::On, AllowItem::Absent, "", None);
        assert!(items[1].is_separator());
        // What the item shows, from the build, the session's facts and the switch.
        let facts = |bonded: bool| Some(ControlView { since: None, allow: false, bonded, elevated: false, hotkey_taken: false });
        for on in [false, true] {
            assert_eq!(away_item(false, facts(true), on), AllowItem::Absent);
            assert_eq!(away_item(true, None, on), AllowItem::Absent);
            assert_eq!(away_item(true, facts(false), on), AllowItem::NoBond);
        }
        assert_eq!(away_item(true, facts(true), false), AllowItem::Off);
        assert_eq!(away_item(true, facts(true), true), AllowItem::On);
        // The session's thread sets it, with the line; the window reads both as the menu opens.
        let handle = UiHandle { window: 0, shared: Arc::new(Mutex::new(Shared::default())) };
        let shown = |handle: &UiHandle| {
            let shared = lock(&handle.shared);
            (shared.away, shared.line)
        };
        assert_eq!(shown(&handle), (AllowItem::Absent, AwayLine::None));
        handle.set_away(AllowItem::On, AwayLine::Until(0), crate::away::Last::default());
        assert_eq!(shown(&handle), (AllowItem::On, AwayLine::Until(0)));
        // Its words hold none of the development texts.
        for words in [ALLOW_AWAY, ALLOW_AWAY_NO_BOND] {
            assert!(!words.to_lowercase().contains("away ask") && !words.to_lowercase().contains("away off"), "{words}");
        }
    }

    /// The tray's second line: how long the away path stays allowed, or the port's problem, in the
    /// PC's local time.
    #[test]
    fn the_second_line_says_how_long_away_stays_allowed() {
        let now = 1_000_000;
        let local = |_: u64| Some((9, 5));
        assert_eq!(away_line(AwayLine::None, now, local), "");
        assert_eq!(away_line(AwayLine::PortTaken, now, local), "Away: another program uses RigWake's port.");
        assert_eq!(away_line(AwayLine::Until(0), now, local), "Away from home allowed until you untick it");
        assert_eq!(away_line(AwayLine::Until(now + 3_600), now, local), "Away from home allowed until 09:05");
        assert_eq!(away_line(AwayLine::Until(now + 86_400), now, local), "Away from home allowed until 09:05");
        assert_eq!(away_line(AwayLine::Until(now + 86_401), now, local), "Away from home allowed for 2 more days");
        assert_eq!(away_line(AwayLine::Until(now + 7 * 86_400), now, local), "Away from home allowed for 7 more days");
        assert_eq!(away_line(AwayLine::Until(now + 60), now, |_| None), "Away from home allowed for less than a day");
    }

    /// Part G: the second line also says the last away session: when, how long, with control or
    /// not; after the line about how long away stays allowed.
    #[test]
    fn the_second_line_says_the_last_away_session() {
        use crate::away::Last;
        let now = 1_000_000;
        let local = |_: u64| Some((8, 40));
        assert_eq!(last_away_line(Last::default(), now, local), "");
        let at = now - 600;
        assert_eq!(last_away_line(Last { at, s: 754, ctl: true }, now, local), "Last away session at 08:40, 12 min, with control");
        assert_eq!(last_away_line(Last { at, s: 30, ctl: false }, now, local), "Last away session at 08:40, under a minute, without control");
        assert_eq!(last_away_line(Last { at, s: 3_600, ctl: false }, now, local), "Last away session at 08:40, 1 h, without control");
        assert_eq!(last_away_line(Last { at, s: 5_520, ctl: true }, now, local), "Last away session at 08:40, 1 h 32 min, with control");
        assert_eq!(last_away_line(Last { at, s: 60, ctl: true }, now, |_| None), "Last away session less than a day ago, 1 min, with control");
        assert_eq!(last_away_line(Last { at: now - 86_400, s: 60, ctl: true }, now, local), "Last away session 1 day ago, 1 min, with control");
        assert_eq!(last_away_line(Last { at: now - 3 * 86_400 - 5, s: 60, ctl: true }, now, local), "Last away session 3 days ago, 1 min, with control");
        // A moment after now (the clock was set back) is read as now.
        assert_eq!(last_away_line(Last { at: now + 50, s: 60, ctl: true }, now, local), "Last away session at 08:40, 1 min, with control");
        // The menu's line: both, the end time first; either alone; none.
        let last = Last { at, s: 754, ctl: true };
        assert_eq!(
            second_line(AwayLine::Until(0), last, now, local),
            "Away from home allowed until you untick it. Last away session at 08:40, 12 min, with control"
        );
        assert_eq!(second_line(AwayLine::None, last, now, local), "Last away session at 08:40, 12 min, with control");
        assert_eq!(second_line(AwayLine::PortTaken, Last::default(), now, local), "Away: another program uses RigWake's port.");
        assert_eq!(second_line(AwayLine::None, Last::default(), now, local), "");
        // The session's thread sets it with the item and the line; the window reads it as the menu opens.
        let handle = UiHandle { window: 0, shared: Arc::new(Mutex::new(Shared::default())) };
        handle.set_away(AllowItem::On, AwayLine::Until(0), last);
        assert_eq!(lock(&handle.shared).last, last);
    }

    /// Rule 9: the untick of Allow away from home raises the kill switch's stopped mark on the
    /// tray's thread, where it is heard, before the session hears of it; its click on the unticked
    /// item only asks, and raises nothing.
    #[test]
    fn away_off_raises_the_stop_mark_where_it_is_heard() {
        assert!(raises_stop(UiEvent::Menu(MenuChoice::AllowAway(false))));
        assert!(!raises_stop(UiEvent::Menu(MenuChoice::AllowAway(true))));
        assert_eq!(says(UiEvent::Menu(MenuChoice::AllowAway(false))), Some(FromFace::AwayOff));
        assert_eq!(says(UiEvent::Menu(MenuChoice::AllowAway(true))), Some(FromFace::AwayAsk));
        assert!(only_takes_away(MenuChoice::AllowAway(false)) && !only_takes_away(MenuChoice::AllowAway(true)));
    }

    /// Lock the PC after away control (the unlock and end-lock plan, part H5): under Allow away from
    /// home, ticked by default, in a build with an away path and a phone paired. Its click carries
    /// the other way from its tick: the untick only asks, the tick is one click.
    #[test]
    fn the_end_lock_item_shows_ticked_by_default_under_allow_away() {
        use MenuChoice::{AllowAway, AllowControl, EndLock, OpenLogFolder, StopControl, StopScreen, StopWatching};
        const WORDS: &str = "Lock the PC after away control";
        // What the item shows, from the build, the session's facts and the tick.
        let facts = |bonded: bool| Some(ControlView { since: None, allow: false, bonded, elevated: false, hotkey_taken: false });
        let default = !crate::away::Record::default().no_lock;
        assert_eq!(end_lock_item(true, facts(true), default), AllowItem::On);
        assert_eq!(end_lock_item(true, facts(true), false), AllowItem::Off);
        for on in [false, true] {
            assert_eq!(end_lock_item(false, facts(true), on), AllowItem::Absent);
            assert_eq!(end_lock_item(true, None, on), AllowItem::Absent);
            assert_eq!(end_lock_item(true, facts(false), on), AllowItem::Absent);
        }
        // Whether Allow away from home is ticked or not.
        for away in [AllowItem::Off, AllowItem::On] {
            let away_choice = AllowAway(away == AllowItem::Off);
            for (end_lock, checked) in [(AllowItem::On, true), (AllowItem::Off, false)] {
                let items = menu(&view(Icon::Idle, "Ready"), false, AllowItem::Off, away, end_lock, "", None);
                let expected = [StopControl, StopWatching, AllowControl(true), away_choice, EndLock(!checked), OpenLogFolder, StopScreen];
                assert_eq!(choices(&items), expected);
                assert_eq!(find(&items, EndLock(!checked)), (WORDS, true, checked));
            }
            let items = menu(&view(Icon::Idle, "Ready"), false, AllowItem::Off, away, AllowItem::Absent, "", None);
            assert!(!items.iter().any(|item| matches!(item.choice, Some(EndLock(_)))));
        }
        // While the phone is in control it can be ticked, and not unticked.
        let controlled = |end_lock| menu(&view(Icon::Controlled, "Phone in control"), true, AllowItem::On, AllowItem::On, end_lock, "", None);
        assert_eq!(find(&controlled(AllowItem::On), EndLock(false)), (WORDS, false, true));
        assert_eq!(find(&controlled(AllowItem::Off), EndLock(true)), (WORDS, true, false));
        assert_eq!(says(UiEvent::Menu(EndLock(false))), Some(FromFace::EndLockAsk));
        assert_eq!(says(UiEvent::Menu(EndLock(true))), Some(FromFace::EndLockOn));
        // The session's thread sets what it shows; the window reads it as the menu opens.
        let handle = UiHandle { window: 0, shared: Arc::new(Mutex::new(Shared::default())) };
        assert_eq!(lock(&handle.shared).end_lock, AllowItem::Absent);
        for end_lock in [AllowItem::On, AllowItem::Off] {
            handle.set_end_lock(end_lock);
            assert_eq!(lock(&handle.shared).end_lock, end_lock);
        }
    }

    /// What the Timer has ahead, in the PC's own time: the time of day, and its day once it is more
    /// than a day off.
    #[test]
    fn the_timers_line_says_what_is_ahead() {
        // Monday 21 December 2026, 22:00 UTC; the PC is an hour ahead.
        const NOW: u64 = 20_808 * 86_400 + 22 * 3_600;
        let east = |_: u64| Some(3_600);
        let line = |sleep, wake| timer_line(sleep, wake, NOW, &east);
        assert_eq!(line(0, 0), "");
        assert_eq!(line(NOW + 1_800, 0), "Timer: sleep 23:30");
        assert_eq!(line(0, NOW + 8 * 3_600 + 15 * 60), "Timer: wake 07:15");
        assert_eq!(line(NOW + 1_800, NOW + 8 * 3_600 + 15 * 60), "Timer: sleep 23:30, wake 07:15");
        // 24 hours on is still a time of day alone; past that it is another day's.
        assert_eq!(line(0, NOW + 86_400), "Timer: wake 23:00");
        assert_eq!(line(0, NOW + 86_460), "Timer: wake Tue 23:01");
        assert_eq!(line(NOW + 5 * 86_400, 0), "Timer: sleep Sat 23:00");
        // Its moment is over and it waits, until nobody watches.
        assert_eq!(line(NOW, NOW + 3_600), "Timer: sleep waits, wake 00:00");
        assert_eq!(line(NOW - 600, 0), "Timer: sleep waits");
        // Windows can't say the PC's time.
        assert_eq!(timer_line(NOW + 60, NOW + 3_600, NOW, &|_| None), "Timer: sleep set, wake set");
    }

    /// The Timer's line and "Clear the timer", in the menu only while something is ahead. A click asks
    /// nothing, and can be chosen while the phone is in control: it gives the phone nothing.
    #[test]
    fn the_menu_has_the_timers_line_and_clear_the_timer() {
        use MenuChoice::*;
        const LINE: &str = "Timer: sleep 23:30, wake 07:15";
        for (icon, line) in [(Icon::Idle, ""), (Icon::Idle, "Away from home allowed until 14:02"), (Icon::Controlled, "")] {
            let without = menu(&view(icon, "Ready"), watching(icon), AllowItem::On, AllowItem::On, AllowItem::On, line, None);
            let mut items = without.clone();
            add_timer(&mut items, "");
            assert_eq!(items, without);
            add_timer(&mut items, LINE);
            assert_eq!(items.len(), without.len() + 2);
            // Under the status and the away line, to be read only.
            let at = if line.is_empty() { 1 } else { 2 };
            assert_eq!(items[at], MenuItem { label: LINE.into(), choice: None, enabled: false, checked: false });
            assert!(items[at + 1].is_separator());
            assert_eq!(find(&items, TimerClear), ("Clear the timer", true, false));
            let expected = [StopControl, StopWatching, AllowControl(false), AllowAway(false), EndLock(false), TimerClear, OpenLogFolder, StopScreen];
            assert_eq!(choices(&items), expected);
        }
        assert_eq!(says(UiEvent::Menu(TimerClear)), Some(FromFace::TimerClear));
        assert!(!raises_stop(UiEvent::Menu(TimerClear)));
        // The session's thread sets what is ahead; the window reads it as the menu opens.
        let handle = UiHandle { window: 0, shared: Arc::new(Mutex::new(Shared::default())) };
        assert_eq!(lock(&handle.shared).timer, (0, 0));
        handle.hear(ToFace::View(crate::parts::View { next_sleep: 7, next_wake: 9, ..crate::parts::View::new(Icon::Idle, "Ready", AllowItem::On) }));
        assert_eq!(lock(&handle.shared).timer, (7, 9));
    }

    /// Stage 3's three notices, in the design's words, each with its own window message.
    #[test]
    fn the_away_notices_have_the_designs_words() {
        for (said, words) in [
            (AwayNotice::Watching, "Your phone started watching this screen from outside your home."),
            (AwayNotice::Wrong, "A wrong away code was tried."),
            (AwayNotice::Limit, "Allow away from home was switched off: too many wrong codes."),
        ] {
            let data = notice_data(HWND::default(), Notice::Away(said));
            assert_eq!(text_of(&data.szInfo), words);
            assert_eq!(away_notice_of(away_message(said)), Some(said));
            assert_eq!(bond_notice_of(away_message(said)), None);
            assert_eq!(ask_notice_of(away_message(said)), None);
        }
    }

    #[test]
    #[cfg(feature = "dev")]
    fn dev_has_its_three_items() {
        use MenuChoice::*;
        for watching in [false, true] {
            for pretend in [false, true] {
                let items = menu(&view(Icon::Watching, "Someone is watching"), watching, AllowItem::Absent, AllowItem::Absent, AllowItem::Absent, "", Some(pretend));
                // The pretend item sets the lock to the other way from its tick.
                let expected = [StopControl, StopWatching, OpenLogFolder, Drop(5), Drop(25), PretendLocked(!pretend), StopScreen];
                assert_eq!(choices(&items), expected);
                assert_eq!(find(&items, Drop(5)), ("Drop the link for 5 s", watching, false));
                assert_eq!(find(&items, Drop(25)), ("Drop the link for 25 s", watching, false));
                assert_eq!(find(&items, PretendLocked(!pretend)), ("Pretend the PC is locked", true, pretend));
            }
        }
        // A menu with no test items is the installed build's shape.
        let items = menu(&view(Icon::Watching, "Someone is watching"), true, AllowItem::Absent, AllowItem::Absent, AllowItem::Absent, "", None);
        assert_eq!(choices(&items), [StopControl, StopWatching, OpenLogFolder, StopScreen]);
    }

    /// The face's own reports: the icon it put in the tray, and its answer to the core's ask for a
    /// sign of life. Neither stops anything.
    #[test]
    fn the_face_reports_its_icon_and_that_it_is_alive() {
        // The face's report of the icon it put in the tray.
        assert_eq!(says(UiEvent::Shown(Icon::Controlled, 9)), Some(FromFace::Shown(Icon::Controlled, 9)));
        assert!(!raises_stop(UiEvent::Shown(Icon::Controlled, 9)));
        // Its answer to the core's ask for a sign of life, which stops nothing.
        assert_eq!(says(UiEvent::Alive), Some(FromFace::Alive));
        assert!(!raises_stop(UiEvent::Alive));
    }

    /// After a sign-in from the phone the face starts before Windows has a taskbar: the tray refuses
    /// its first views, and nothing is said. The red icon goes in as the taskbar comes, so that is
    /// when the face reports the newest view. An icon the tray refused is never reported.
    #[test]
    fn a_face_started_before_the_taskbar_reports_its_icon_when_the_taskbar_comes() {
        let reports = Reports::default();
        // Before any view the icon is the window's own "Starting": no view of the core's.
        assert_eq!(reports.put(true), None);
        // The first view, and the one told again at the normal desktop: no taskbar yet.
        for n in [1, 2] {
            reports.told(Icon::Controlled, n);
            assert_eq!(reports.put(false), None);
        }
        // The taskbar's message alone is no report: the tray has to take the icon.
        assert_eq!(reports.put(false), None);
        let said = reports.put(true);
        assert_eq!(said, Some(UiEvent::Shown(Icon::Controlled, 2)));
        assert_eq!(said.and_then(says), Some(FromFace::Shown(Icon::Controlled, 2)));
        // A view the tray takes is reported at once.
        reports.told(Icon::Watching, 3);
        assert_eq!(reports.put(true), Some(UiEvent::Shown(Icon::Watching, 3)));
    }

    /// Any program of the owner's can send the taskbar's message over and over. Each view is
    /// reported once only, so that makes no more reports.
    #[test]
    fn each_view_is_reported_once_however_often_the_taskbar_comes() {
        let reports = Reports::default();
        // Reported as the taskbar came: a second message says nothing.
        reports.told(Icon::Controlled, 1);
        assert_eq!(reports.put(false), None);
        assert_eq!(reports.put(true), Some(UiEvent::Shown(Icon::Controlled, 1)));
        assert_eq!(reports.put(true), None);
        // Reported at the view: the taskbar's message says nothing after it. A newer view is
        // reported again, with the same icon too.
        for (icon, n) in [(Icon::Controlled, 2), (Icon::Watching, 3)] {
            reports.told(icon, n);
            assert_eq!(reports.put(true), Some(UiEvent::Shown(icon, n)));
            assert_eq!(reports.put(true), None);
            assert_eq!(reports.put(false), None);
        }
        // A taskbar's message handled inside the put of a new view: it reports that view, and the
        // put it came in says nothing more.
        reports.told(Icon::Controlled, 4);
        let (inner, outer) = (reports.put(true), reports.put(true));
        assert_eq!((inner, outer), (Some(UiEvent::Shown(Icon::Controlled, 4)), None));
    }

    /// The code of this file before its tests, with no comment lines, its spaces and line ends made
    /// one space each.
    fn code() -> String {
        let text = include_str!("tray.rs").replace("\r\n", "\n");
        let code = &text[..text.find("#[cfg(test)]\nmod tests").expect("the tests")];
        let lines = code.lines().filter(|line| !line.trim_start().starts_with("//"));
        lines.flat_map(str::split_whitespace).collect::<Vec<_>>().join(" ")
    }

    /// The window makes no report by itself: each goes through `Reports` with the tray's answer to
    /// the icon put there just before, and only a face sends it. A new view is told to `Reports`
    /// before its icon is put: Windows may hand the window the taskbar's message inside that call.
    #[test]
    fn the_window_reports_only_an_icon_the_tray_took_and_only_as_a_face() {
        let code = code();
        assert_eq!(code.matches("self.reports.told(").count(), 1);
        assert_eq!(code.matches("self.reports.put(").count(), 2);
        for (branch, before, first, second) in [
            ("a view", "self.view.replace(view); self.reports.told(icon, n);", "NIM_MODIFY", "NIM_ADD"),
            ("the taskbar", "other if other != 0 && other == self.taskbar_created => {", "NIM_ADD", "NIM_MODIFY"),
        ] {
            let whole = format!(
                "{before} let took = self.put_icon(window, {first}) || self.put_icon(window, {second}); \
                 if let Some(said) = self.reports.put(took) && self.face {{ self.send(said); }}"
            );
            assert_eq!(code.matches(&whole).count(), 1, "{branch}");
        }
        // Outside `Reports` only `says` names the event, to read it.
        let start = code.find("impl Reports {").expect("Reports");
        let end = start + code[start..].find("struct Window {").expect("the window after it");
        let rest = format!("{}{}", &code[..start], &code[end..]);
        assert_eq!(rest.matches("UiEvent::Shown(").count(), 1);
        assert!(rest.contains("UiEvent::Shown(icon, n) => FromFace::Shown(icon, n),"));
    }

    /// The menu in every build and every view: Stop RigWake Screen last, which puts the core to
    /// sleep, and no Start when I sign in, since the service starts with Windows.
    #[test]
    fn the_menu_has_stop_rigwake_screen_and_no_start_when_i_sign_in() {
        for icon in ALL {
            for allow in [AllowItem::Absent, AllowItem::NoBond, AllowItem::Off, AllowItem::On] {
                for test_items in [None, Some(false), Some(true)] {
                    let items = menu(&view(icon, "Ready"), watching(icon), allow, allow, allow, "Away from home allowed until 14:02", test_items);
                    let last = items.last().expect("the menu has items");
                    let stop = ("Stop RigWake Screen", Some(MenuChoice::StopScreen), true);
                    assert_eq!((last.label.as_str(), last.choice, last.enabled), stop);
                    for item in &items {
                        assert!(!item.label.contains("sign in") && item.label != "Quit", "{item:?}");
                    }
                }
            }
        }
        assert_eq!(says(UiEvent::Menu(MenuChoice::StopScreen)), Some(FromFace::Sleep));
        assert!(raises_stop(UiEvent::Menu(MenuChoice::StopScreen)));
        // A close asked of the window from outside stops input too, said in its own word: the core
        // ends this face and stays awake.
        assert_eq!(says(UiEvent::CloseAsked), Some(FromFace::Close));
        assert!(raises_stop(UiEvent::CloseAsked));
    }

    /// At all times, not only during a grant: what each item of the menu says to the core takes
    /// access away (a stop), or only asks (Allow control unticked opens the ask window), or is a
    /// development stand-in for the link's drop or Windows' lock. Open log folder alone says
    /// nothing. Every item any menu shows is one of these.
    #[test]
    fn every_menu_item_only_takes_access_away() {
        for choice in every_choice() {
            match says(UiEvent::Menu(choice)) {
                None => assert_eq!(choice, MenuChoice::OpenLogFolder, "{choice:?} says nothing to the core"),
                Some(said) => {
                    #[cfg(feature = "dev")]
                    let stand_in = matches!(said, FromFace::DevDrop(_) | FromFace::DevLocked(_));
                    #[cfg(not(feature = "dev"))]
                    let stand_in = false;
                    let asks = matches!(said, FromFace::AllowAsk | FromFace::AwayAsk | FromFace::EndLockAsk);
                    // The tick of the lock at the end locks the PC: it gives the phone nothing.
                    let locks = said == FromFace::EndLockOn;
                    // "Clear the timer" takes back what the phone set.
                    let clears = said == FromFace::TimerClear;
                    assert!(crate::parts::raises_stop(&said) || asks || locks || clears || stand_in, "{choice:?}");
                }
            }
        }
        let every = every_choice();
        for icon in ALL {
            for allow in [AllowItem::Absent, AllowItem::NoBond, AllowItem::Off, AllowItem::On] {
                for test_items in [None, Some(false), Some(true)] {
                    for item in menu(&view(icon, "Ready"), watching(icon), allow, allow, allow, "", test_items) {
                        if let Some(choice) = item.choice {
                            assert!(every.contains(&choice), "{choice:?}");
                        }
                    }
                }
            }
        }
    }

    /// Whether a choice can only take access away from the phone, written out here and not taken
    /// from the menu's own rule. A choice added to the menu has to be sorted here too, or this
    /// doesn't compile.
    fn takes_away(choice: MenuChoice) -> bool {
        match choice {
            MenuChoice::StopControl | MenuChoice::StopWatching | MenuChoice::StopScreen => true,
            MenuChoice::OpenLogFolder => false,
            // Unticking Allow control takes access away; ticking it gives access back.
            MenuChoice::AllowControl(on) => !on,
            // The same for Allow away from home.
            MenuChoice::AllowAway(on) => !on,
            // The other way round: the tick locks the PC at the end, the untick leaves it open.
            MenuChoice::EndLock(on) => on,
            // What the phone set for later is taken back.
            MenuChoice::TimerClear => true,
            // Both drops cut the link; the pretend lock ends a grant as a real lock does, and
            // stopping the pretence would give the desktop back.
            #[cfg(feature = "dev")]
            MenuChoice::Drop(_) => true,
            #[cfg(feature = "dev")]
            MenuChoice::PretendLocked(on) => on,
        }
    }

    /// Every choice the menu can hold.
    fn every_choice() -> Vec<MenuChoice> {
        use MenuChoice::*;
        let mut every = vec![
            StopControl,
            StopWatching,
            AllowControl(true),
            AllowControl(false),
            AllowAway(true),
            AllowAway(false),
            EndLock(true),
            EndLock(false),
            TimerClear,
            OpenLogFolder,
            StopScreen,
        ];
        #[cfg(feature = "dev")]
        every.extend([Drop(5), Drop(25), PretendLocked(true), PretendLocked(false)]);
        every
    }

    #[test]
    fn the_menu_during_a_grant_only_takes_access_away() {
        use MenuChoice::*;
        let controlled = view(Icon::Controlled, "Phone in control since 14:02");
        for watching in [false, true] {
            for allow in [AllowItem::Absent, AllowItem::NoBond, AllowItem::Off, AllowItem::On] {
                for test_items in [None, Some(false), Some(true)] {
                    let items = menu(&controlled, watching, allow, allow, allow, "", test_items);
                    assert_eq!(items[0].label, "Phone in control since 14:02");
                    // Nothing that can be chosen gives the phone access or widens it, whoever
                    // clicked the icon.
                    for item in items.iter().filter(|item| item.enabled) {
                        let choice = item.choice.expect("only items with a choice can be chosen");
                        assert!(takes_away(choice), "{item:?}");
                    }
                    // The ways to take it away are there. Control counts as watching.
                    assert_eq!(find(&items, StopControl), ("Stop control", true, false));
                    assert_eq!(find(&items, StopWatching), ("Stop watching", true, false));
                    assert_eq!(find(&items, StopScreen), ("Stop RigWake Screen", true, false));
                    // The rest are greyed.
                    assert!(!find(&items, OpenLogFolder).1);
                }
            }
        }
        // Allow control ticked can be unticked; unticked, or with no bond, it can't be ticked.
        let allow = |allow: AllowItem| menu(&controlled, true, allow, AllowItem::Absent, AllowItem::Absent, "", None);
        assert_eq!(find(&allow(AllowItem::On), AllowControl(false)), ("Allow control", true, true));
        assert_eq!(find(&allow(AllowItem::Off), AllowControl(true)), ("Allow control", false, false));
        assert_eq!(find(&allow(AllowItem::NoBond), AllowControl(true)), ("Allow control (pair a phone first)", false, false));
        // The same for Allow away from home: ticked it can be unticked, never ticked.
        let away = |away: AllowItem| menu(&controlled, true, AllowItem::Absent, away, AllowItem::Absent, "", None);
        assert_eq!(find(&away(AllowItem::On), AllowAway(false)), ("Allow away from home", true, true));
        assert_eq!(find(&away(AllowItem::Off), AllowAway(true)), ("Allow away from home", false, false));
        assert_eq!(find(&away(AllowItem::NoBond), AllowAway(true)), ("Allow away from home (pair a phone first)", false, false));
        // The development build's three extra items stay: none of them gives access.
        #[cfg(feature = "dev")]
        {
            let items = menu(&controlled, true, AllowItem::On, AllowItem::Absent, AllowItem::Absent, "", Some(false));
            assert_eq!(find(&items, Drop(5)), ("Drop the link for 5 s", true, false));
            assert_eq!(find(&items, Drop(25)), ("Drop the link for 25 s", true, false));
            assert_eq!(find(&items, PretendLocked(true)), ("Pretend the PC is locked", true, false));
        }
        // The menu's own rule sorts every choice as this test does.
        for choice in every_choice() {
            assert_eq!(only_takes_away(choice), takes_away(choice), "{choice:?}");
        }
    }

    #[test]
    fn the_menu_counts_control_as_watching() {
        // Stop watching (and the development build's drops) can be chosen while a session runs,
        // control included.
        for (icon, running) in [
            (Icon::NotPaired, false),
            (Icon::Idle, false),
            (Icon::Watching, true),
            (Icon::Paused, true),
            (Icon::Error, false),
            (Icon::Controlled, true),
        ] {
            assert_eq!(watching(icon), running, "{icon:?}");
        }
    }

    #[test]
    fn icon_pixels_differ_by_state() {
        for size in [16, 20, 24, 32, 48] {
            let icons: Vec<Vec<u8>> = ALL.iter().map(|&icon| icon_pixels(icon, size)).collect();
            for (&icon, pixels) in ALL.iter().zip(&icons) {
                assert_eq!(pixels.len(), (size * size * 4) as usize, "{icon:?} at {size}");
                let alpha = |x: u32, y: u32| pixels[((y * size + x) * 4 + 3) as usize];
                // The corners are clear.
                for (x, y) in [(0, 0), (size - 1, 0), (0, size - 1), (size - 1, size - 1)] {
                    assert_eq!(alpha(x, y), 0, "{icon:?} at {size}: corner {x},{y}");
                }
                // The middle of the screen is filled, except when not paired: then it is empty.
                let middle = alpha(size / 2, size * 42 / 100);
                assert_eq!(middle == 0, icon == Icon::NotPaired, "{icon:?} at {size}: middle {middle}");
                // Something is solid, and where nothing is drawn there is no colour either.
                assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] == 255), "{icon:?} at {size}");
                for pixel in pixels.chunks_exact(4).filter(|pixel| pixel[3] == 0) {
                    assert_eq!(pixel[..3], [0, 0, 0], "{icon:?} at {size}");
                }
            }
            for a in 0..ALL.len() {
                for b in a + 1..ALL.len() {
                    assert_ne!(icons[a], icons[b], "{:?} and {:?} at {size}", ALL[a], ALL[b]);
                }
            }
        }
        // The same state and size always give the same pixels.
        assert_eq!(icon_pixels(Icon::Watching, 16), icon_pixels(Icon::Watching, 16));
    }

    #[test]
    fn controlled_is_red_to_its_frame_so_it_cant_be_taken_for_error() {
        for size in [16, 20, 24, 32, 48] {
            // Blue, green, red and alpha of the pixel at (x, y), in parts of the side.
            let at = |icon: Icon, x: f32, y: f32| {
                let pixels = icon_pixels(icon, size);
                let (column, row) = ((x * size as f32) as u32, (y * size as f32) as u32);
                let start = ((row * size + column) * 4) as usize;
                [pixels[start], pixels[start + 1], pixels[start + 2], pixels[start + 3]]
            };
            let red = |[blue, green, red, _]: [u8; 4]| {
                let (blue, green, red) = (u16::from(blue), u16::from(green), u16::from(red));
                red > 150 && red > green + 60 && red > blue + 60
            };
            let grey = |[blue, green, red, _]: [u8; 4]| red.abs_diff(green) < 20 && red.abs_diff(blue) < 25;
            // The frame, between the monitor's top edge and its screen: Error's is grey, Controlled's red.
            let frame = (0.5, 0.15);
            assert!(grey(at(Icon::Error, frame.0, frame.1)), "Error's frame at {size}");
            assert!(red(at(Icon::Controlled, frame.0, frame.1)), "Controlled's frame at {size}");
            assert_eq!(at(Icon::Controlled, frame.0, frame.1)[3], 255);
            // The stand too.
            assert!(red(at(Icon::Controlled, 0.5, 0.89)), "Controlled's foot at {size}");
            // The screen is red round a white pointer, whose tip is near the screen's top.
            assert!(red(at(Icon::Controlled, 0.2, 0.5)), "Controlled's screen at {size}");
            let white = |[blue, green, red, alpha]: [u8; 4]| blue > 200 && green > 200 && red > 200 && alpha == 255;
            assert!(white(at(Icon::Controlled, 0.44, 0.42)), "Controlled's pointer at {size}");
        }
    }

    #[test]
    fn the_words_while_the_phone_is_in_control_and_while_control_is_off() {
        assert_eq!(in_control_since(Some((14, 2))), "Phone in control since 14:02");
        assert_eq!(in_control_since(Some((9, 5))), "Phone in control since 09:05");
        assert_eq!(in_control_since(Some((0, 0))), "Phone in control since 00:00");
        // Without the PC's local time, no time.
        assert_eq!(in_control_since(None), "Phone in control");
        assert_eq!(ELEVATED_STATUS, "Started as administrator: control is off. Quit and start it normally.");
        assert_eq!(
            HOTKEY_TAKEN_STATUS,
            "Ctrl+Alt+Backspace (alone, or with Shift or Win) is taken by another program, so control is off."
        );
        // Each is whole in the tip, after the program's name, with room for the zero end.
        let room = NOTIFYICONDATAW::default().szTip.len() - 1;
        for status in [in_control_since(Some((23, 59))), ELEVATED_STATUS.into(), HOTKEY_TAKEN_STATUS.into()] {
            let tip = tip(&view(Icon::Watching, &status));
            assert!(tip.encode_utf16().count() <= room, "{tip}");
        }
    }

    #[test]
    fn each_session_change_and_what_it_makes() {
        use windows::Win32::UI::WindowsAndMessaging::{
            WTS_CONSOLE_CONNECT, WTS_CONSOLE_DISCONNECT, WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT, WTS_SESSION_CREATE,
            WTS_SESSION_LOGOFF, WTS_SESSION_LOGON, WTS_SESSION_REMOTE_CONTROL, WTS_SESSION_TERMINATE,
        };
        assert_eq!(session_change(WTS_SESSION_LOCK), Some(UiEvent::Locked(true)));
        assert_eq!(session_change(WTS_SESSION_UNLOCK), Some(UiEvent::Locked(false)));
        // Disconnected, taken over by Remote Desktop, left by it, or signed out: control ends as
        // at a lock, and stage 1's picture goes on as it was.
        for code in [WTS_CONSOLE_DISCONNECT, WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT, WTS_SESSION_LOGOFF] {
            assert_eq!(session_change(code), Some(UiEvent::SessionAway), "{code}");
        }
        // The rest tell nothing the session needs.
        for code in [
            WTS_CONSOLE_CONNECT,
            WTS_SESSION_LOGON,
            WTS_SESSION_REMOTE_CONTROL,
            WTS_SESSION_CREATE,
            WTS_SESSION_TERMINATE,
            0,
            12,
            u32::MAX,
        ] {
            assert_eq!(session_change(code), None, "{code}");
        }
    }

    #[test]
    fn the_trays_stops_raise_the_stopped_mark_on_its_thread_before_the_session_hears() {
        use MenuChoice::*;
        let stops = [
            UiEvent::Menu(StopControl),
            UiEvent::Menu(StopWatching),
            UiEvent::Menu(StopScreen),
            UiEvent::Menu(AllowControl(false)),
            UiEvent::Menu(AllowAway(false)),
            UiEvent::EndSession,
            UiEvent::Locked(true),
            UiEvent::SessionAway,
            UiEvent::CloseAsked,
        ];
        for event in stops {
            assert!(raises_stop(event), "{event:?}");
        }
        // Ticking Allow control gives access back: no stop.
        let mut others = vec![
            UiEvent::Locked(false),
            UiEvent::Resumed,
            UiEvent::Menu(OpenLogFolder),
            UiEvent::Menu(AllowControl(true)),
            UiEvent::Menu(AllowAway(true)),
            // Lock the PC after away control stops nothing either way.
            UiEvent::Menu(EndLock(true)),
            UiEvent::Menu(EndLock(false)),
            // Nor does "Clear the timer".
            UiEvent::Menu(TimerClear),
        ];
        // The development build's stand-ins reach the session's thread, which raises the mark for
        // the pretend lock there.
        #[cfg(feature = "dev")]
        others.extend([UiEvent::Menu(Drop(5)), UiEvent::Menu(PretendLocked(true)), UiEvent::Menu(PretendLocked(false))]);
        for event in others.iter().copied() {
            assert!(!raises_stop(event), "{event:?}");
        }
        // Passed on: the mark is up to grant 3 by the time the session's side hears each stop.
        for event in stops {
            let kill = KillSwitch::default();
            kill.publish(3);
            let heard = RefCell::new(Vec::new());
            pass_on(&kill, &|event| heard.borrow_mut().push((event, kill.stopped())), event);
            assert_eq!(heard.into_inner(), [(event, 3)]);
        }
        // Nothing else raises it.
        for event in others {
            let kill = KillSwitch::default();
            kill.publish(3);
            let heard = RefCell::new(Vec::new());
            pass_on(&kill, &|event| heard.borrow_mut().push((event, kill.stopped())), event);
            assert_eq!(heard.into_inner(), [(event, 0)]);
        }
    }

    /// A zero-ended text field as a string.
    fn text_of(field: &[u16]) -> String {
        String::from_utf16_lossy(&field[..field.iter().position(|&unit| unit == 0).unwrap_or(field.len())])
    }

    #[test]
    fn the_notice_at_a_grant_is_a_warning_with_each_builds_words() {
        // Only the notice's data is made here: nothing is shown.
        let data = notice_data(HWND::default(), Notice::Control);
        let (flags, info_flags, title, text) = (data.uFlags, data.dwInfoFlags, data.szInfoTitle, data.szInfo);
        assert_eq!(flags, NIF_INFO);
        assert_eq!(info_flags, NIIF_WARNING);
        assert_eq!(text_of(&title), "RigWake screen");
        // The development build registers no hotkey and touches nothing, so it says so.
        #[cfg(feature = "dev")]
        assert_eq!(text_of(&text), "(dev) The test page is controlling the test pattern. Nothing on this PC is touched.");
        #[cfg(not(feature = "dev"))]
        assert_eq!(text_of(&text), "Your phone is controlling this PC. Press Ctrl+Alt+Backspace to stop.");
        // Whole, with room for the zero end.
        assert_eq!(text_of(&text), control_notice());
        assert!(control_notice().encode_utf16().count() < text.len());
        // Stage 1's notice is as it was.
        let data = notice_data(HWND::default(), Notice::Watching);
        let (info_flags, text) = (data.dwInfoFlags, data.szInfo);
        assert_eq!(info_flags, NIIF_INFO);
        assert_eq!(text_of(&text), "Your phone started watching this screen");
    }

    #[test]
    fn the_bonds_notices_are_warnings_with_its_words() {
        for (said, words) in [
            (bond::Notice::NotHidden, "Windows wouldn't hide the pairing code, so nothing was shown."),
            (bond::Notice::Unconfirmed, "The phone didn't confirm. If it can't connect, pair again."),
        ] {
            let data = notice_data(HWND::default(), Notice::Bond(said));
            let (flags, info_flags, title, text) = (data.uFlags, data.dwInfoFlags, data.szInfoTitle, data.szInfo);
            assert_eq!(flags, NIF_INFO);
            assert_eq!(info_flags, NIIF_WARNING);
            assert_eq!(text_of(&title), "RigWake screen");
            assert_eq!(text_of(&text), words);
            // Each has a message of its own, and the window reads it back as the same notice.
            assert_eq!(bond_notice_of(bond_message(said)), Some(said));
        }
        assert_ne!(bond_message(bond::Notice::NotHidden), bond_message(bond::Notice::Unconfirmed));
        for taken in [WM_TRAY, WM_SHOW, WM_NOTICE, WM_FINISH, WM_CONTROL_NOTICE] {
            assert_eq!(bond_notice_of(taken), None);
        }
    }

    /// Reading 15: with no administrator half no ask is started, and the tray says why, in one
    /// sentence the owner can act on.
    #[test]
    fn no_ask_without_an_admin_half_and_the_tray_says_why() {
        for (said, words) in [
            (AskNotice::NoAdmin, "Allow control needs an administrator's account."),
            (AskNotice::NoPrompt, "Allow control needs Windows' permission prompt switched on."),
        ] {
            let data = notice_data(HWND::default(), Notice::Ask(said));
            let (flags, info_flags, title, text) = (data.uFlags, data.dwInfoFlags, data.szInfoTitle, data.szInfo);
            assert_eq!(flags, NIF_INFO);
            assert_eq!(info_flags, NIIF_WARNING);
            assert_eq!(text_of(&title), "RigWake screen");
            assert_eq!(text_of(&text), words);
            assert_eq!(ask_notice_of(ask_message(said)), Some(said));
        }
        assert_ne!(ask_message(AskNotice::NoAdmin), ask_message(AskNotice::NoPrompt));
        let taken = [WM_TRAY, WM_SHOW, WM_NOTICE, WM_FINISH, WM_CONTROL_NOTICE, WM_NOT_HIDDEN_NOTICE, WM_UNCONFIRMED_NOTICE, WM_ALIVE];
        for message in taken {
            assert_eq!(ask_notice_of(message), None);
        }
        #[cfg(feature = "dev")]
        assert_eq!(ask_notice_of(WM_DEV_FREEZE), None);
    }

    #[test]
    fn a_moment_is_read_in_the_pcs_local_time() {
        // 100 ns steps from 1601: the well-known count at 1970.
        let start = file_time(0).expect("1970 fits");
        assert_eq!((start.dwHighDateTime, start.dwLowDateTime), (0x019D_B1DE, 0xD53E_8000));
        let later = file_time(1).expect("a second later fits");
        assert_eq!(u64::from(later.dwHighDateTime) << 32 | u64::from(later.dwLowDateTime), 116_444_736_010_000_000);
        assert!(file_time(u64::MAX).is_none());
        // Windows' answer for 2024-02-29 12:00 UTC: a time of day a whole number of quarter
        // hours from noon, as every time zone is. It only reads the PC's zone.
        let (hour, minute) = local_hour_minute(1_709_208_000).expect("Windows reads the time zone");
        assert!(hour < 24 && minute < 60, "{hour}:{minute}");
        assert_eq!((i32::from(hour) * 60 + i32::from(minute) - 12 * 60).rem_euclid(15), 0, "{hour}:{minute}");
        // A moment Windows can't hold.
        assert_eq!(local_hour_minute(u64::MAX / 2), None);
    }

    /// How far the PC's clock is ahead of UTC, from the two dates Windows gives for one moment.
    #[test]
    fn how_far_the_pcs_clock_is_ahead_of_utc() {
        let time = |year, month, day, hour, minute| SYSTEMTIME {
            wYear: year,
            wMonth: month,
            wDay: day,
            wHour: hour,
            wMinute: minute,
            wSecond: 7,
            ..Default::default()
        };
        let noon = time(2026, 12, 21, 12, 0);
        assert_eq!(ahead_of(&noon, &noon), 0);
        assert_eq!(ahead_of(&noon, &time(2026, 12, 21, 14, 0)), 7_200);
        assert_eq!(ahead_of(&noon, &time(2026, 12, 21, 7, 15)), -(4 * 3_600 + 45 * 60));
        // The day before and the day after, over a month's and a year's end too.
        assert_eq!(ahead_of(&noon, &time(2026, 12, 22, 1, 0)), 13 * 3_600);
        assert_eq!(ahead_of(&time(2026, 12, 31, 23, 30), &time(2027, 1, 1, 0, 30)), 3_600);
        assert_eq!(ahead_of(&time(2027, 1, 1, 0, 30), &time(2026, 12, 31, 19, 30)), -5 * 3_600);
        assert_eq!(ahead_of(&time(2027, 2, 28, 23, 0), &time(2027, 3, 1, 1, 0)), 7_200);
        // Windows' own answer says the same time of day as the menu's. It only reads the PC's zone.
        for at in [1_709_208_000, 1_797_811_207] {
            let ahead = local_ahead(at).expect("Windows reads the time zone");
            let shown = (at as i64 + ahead).rem_euclid(86_400) / 60;
            assert_eq!(local_hour_minute(at), Some(((shown / 60) as u8, (shown % 60) as u8)));
        }
        assert_eq!(local_ahead(u64::MAX / 2), None);
    }

    #[test]
    fn the_lock_state_is_read_from_the_session_flags() {
        use windows::Win32::System::RemoteDesktop::{WTS_SESSIONSTATE_UNKNOWN, WTSINFOEX_LEVEL_W, WTSINFOEX_LEVEL1_W};
        let info = |level: u32, flags: u32| WTSINFOEXW {
            Level: level,
            Data: WTSINFOEX_LEVEL_W {
                WTSInfoExLevel1: WTSINFOEX_LEVEL1_W { SessionFlags: flags as i32, ..Default::default() },
            },
        };
        assert_eq!(locked_from(&info(1, WTS_SESSIONSTATE_LOCK)), Some(true));
        assert_eq!(locked_from(&info(1, WTS_SESSIONSTATE_UNLOCK)), Some(false));
        // Windows doesn't know: nothing is said, and the notices tell the changes.
        assert_eq!(locked_from(&info(1, WTS_SESSIONSTATE_UNKNOWN)), None);
        assert_eq!(locked_from(&info(1, 7)), None);
        // Any other level holds something else.
        assert_eq!(locked_from(&info(0, WTS_SESSIONSTATE_LOCK)), None);
        assert_eq!(locked_from(&info(2, WTS_SESSIONSTATE_UNLOCK)), None);
    }

    #[test]
    fn texts_fit_their_fields() {
        // The development build marks its tip; the installed build has no such text at all.
        #[cfg(feature = "dev")]
        {
            assert_eq!(tip(&view(Icon::Idle, "Ready")), "RigWake screen (dev): Ready");
            assert_eq!(tip(&view(Icon::Idle, "")), "RigWake screen (dev)");
        }
        #[cfg(not(feature = "dev"))]
        {
            assert_eq!(tip(&view(Icon::Idle, "Ready")), "RigWake screen: Ready");
            assert_eq!(tip(&view(Icon::Idle, "")), "RigWake screen");
        }
        let utf16 = |text: &str| -> Vec<u16> { text.encode_utf16().collect() };
        let mut field = [7u16; 8];
        fill(&mut field, "Ready");
        assert_eq!(field[..5], utf16("Ready")[..]);
        assert_eq!(field[5..], [0, 0, 0]);
        // Cut to leave room for the zero end.
        fill(&mut field, "Someone is watching");
        assert_eq!(field[..7], utf16("Someone")[..]);
        assert_eq!(field[7], 0);
        // Never half of a pair: one unit fits, a pair that would pass the end is left out.
        fill(&mut field, "abcdef\u{263A}\u{1F600}");
        assert_eq!(field[..7], utf16("abcdef\u{263A}")[..]);
        assert_eq!(field[7], 0);
        fill(&mut field, "abcdef\u{1F600}");
        assert_eq!(field[..6], utf16("abcdef")[..]);
        assert_eq!(field[6..], [0, 0]);
        fill(&mut [], "nothing fits");
    }
}
