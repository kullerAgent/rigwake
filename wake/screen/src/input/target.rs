//! The target check: whether input may go where it is aimed. Design: "What is checked before a
//! click or a key" in docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//! Two halves. The pure decision: what the reads make of a target (`Found`), and what that means
//! for a click, a key and a read of the keys. And the reading of real windows, which only reads:
//! the input desktop's name, the window in front's process, and that process's integrity level,
//! with the helper's own read the same way. It reads no title, class or program name, and nothing
//! it reads is logged. Nothing is kept past the look but a window's level, for 1 s, in memory
//! (`Kept`), and only where the caller hands a keeping in. Both halves compile in every build.
//! Today only proof 4's mode (`--admin-check`, in the development build) calls the reading; the
//! real sink of build step 5 finds the window at a click's place and hands it to `read_window`.
//! Beside it, the helper's read of its own token's elevation, once at start in a build that can
//! do control, and what that means for control.

use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsValidSid, TOKEN_ELEVATION, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenElevation, TokenIntegrityLevel,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, GetUserObjectInformationW, HDESK, OpenInputDesktop, UOI_NAME,
};
use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::wire::Reason;

/// Where input would go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A click or a wheel step: the window at this desktop pixel.
    At { x: u16, y: u16 },
    /// A key, a character key or text: the window that has the keyboard.
    Keyboard,
}

/// What the gate lets through. Design: "Reach: what the gate lets through" in
/// docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md. Read at an epoch's
/// start, so a change holds from the next epoch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reach {
    /// Stage 2's checks: an admin window, one whose level can't be told and any desktop but the
    /// normal one are refused. The tests', the fallback, and the development build's `reach normal`.
    #[default]
    Normal,
    /// Full access: no level is checked, and the desktop the input thread stands on takes input.
    /// RigWake's own windows, no window with the keyboard and the aim are checked as before. The
    /// installed core's, which runs as the system, and the development build's, where the model
    /// stands in for it.
    Full,
}

/// What the check found at a target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    /// An ordinary window on the normal desktop.
    Normal,
    /// A window whose process runs above the helper's level.
    Admin,
    /// A window whose level couldn't be told: its process wouldn't open, or its level couldn't
    /// be read.
    Unknown,
    /// One of the helper's own windows.
    Own,
    /// Windows is not showing the normal desktop, and the input thread doesn't stand on the one it
    /// shows: the lock screen, a permission prompt, Ctrl+Alt+Del, or a desktop that wouldn't open.
    OtherDesktop,
    /// Windows shows the secure desktop (a permission prompt, the lock screen, the sign-in screen)
    /// and the input thread stands on it. Only `full` lets input go there.
    Secure,
    /// No window there: nothing has the keyboard.
    NoWindow,
}

/// Whether a read of the keys' states can be believed now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readable {
    /// The normal desktop is showing and the window with the keyboard isn't an admin one.
    Yes,
    /// Windows is locked or asks for permission. The owed list's 60 s stand still.
    OtherDesktop,
    /// The window with the keyboard is an admin one, or can't be told. The 60 s run.
    Admin,
    /// The secure desktop shows and the input thread stands on it. Believed under `full` only;
    /// under `normal` it is another desktop.
    Secure,
}

/// The name the normal desktop has.
pub const NORMAL_DESKTOP: &str = "Default";
/// The name Windows' secure desktop has.
pub const SECURE_DESKTOP: &str = "Winlogon";

/// The integrity level an administrator's programs run at (High). A helper started the normal way
/// runs below it, so a window at it is above the helper's.
pub const ADMIN_LEVEL: u32 = 0x3000;

/// What the real check read for one target. It holds a process id, so it can't be printed.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    /// The input desktop's name. None when it wouldn't open, or its name couldn't be read.
    pub desktop: Option<&'a str>,
    /// Whether a window is there at all, its owner read or not.
    pub window: bool,
    /// The target window's process. None when there is no window, or its owner couldn't be read.
    pub process: Option<u32>,
    /// That process's integrity level. None when it wouldn't open, or its level couldn't be read.
    pub level: Option<u32>,
}

impl<'a> Look<'a> {
    /// A look whose window's owner was read when `process` is some, and with no window when it is
    /// none.
    pub const fn of(desktop: Option<&'a str>, process: Option<u32>, level: Option<u32>) -> Look<'a> {
        Look { desktop, window: process.is_some(), process, level }
    }
}

/// RigWake itself: the helper's process, read once at its start the same way as a window's, and
/// the processes of the parts it started. A window of any of them is RigWake's own. It holds
/// process ids, so it can't be printed.
#[derive(Clone)]
pub struct Own {
    pub process: u32,
    /// None when the helper couldn't read its own level: then no window's level can be told.
    pub level: Option<u32>,
    /// The processes of the parts the core started, given as each starts and ends. The core holds
    /// each one open while its id is here, so an id can't pass to another program.
    pub parts: Vec<u32>,
    /// Whether the helper's own process may show a window: the one-process build's tray.
    pub shows: bool,
}

impl Own {
    /// Whether a window of this process is RigWake's own.
    pub fn holds(&self, process: u32) -> bool {
        process == self.process || self.parts.contains(&process)
    }

    /// Whether a window of RigWake's may be in front: the helper's own process may show one, or a
    /// part runs.
    pub fn may_be_in_front(&self) -> bool {
        self.shows || !self.parts.is_empty()
    }
}

/// Which of the two desktops the input thread stands on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stands {
    #[default]
    Normal,
    /// Windows' secure desktop: a permission prompt, the lock screen, the sign-in screen.
    Secure,
}

/// What the reads make of a target for a thread on the normal desktop. In this order: a desktop that
/// isn't the normal one, by its exact name; no window, or one whose owner can't be read; a process of
/// RigWake's; a level that can't be told; a level above the helper's.
pub fn classify(look: &Look<'_>, own: &Own) -> Found {
    classify_on(look, own, Stands::Normal)
}

/// As `classify`, for a thread that stands on `stands`: the desktop Windows shows now must be that
/// one. On the secure desktop no level counts: a window there that isn't RigWake's is `Secure`.
pub fn classify_on(look: &Look<'_>, own: &Own, stands: Stands) -> Found {
    let shows = match stands {
        Stands::Normal => look.desktop == Some(NORMAL_DESKTOP),
        Stands::Secure => look.desktop.is_some_and(|name| name.eq_ignore_ascii_case(SECURE_DESKTOP)),
    };
    if !shows {
        return Found::OtherDesktop;
    }
    let Some(process) = look.process else {
        // A window whose owner can't be read may be one of RigWake's: it is refused as its own
        // while one may be in front.
        return if look.window && own.may_be_in_front() { Found::Own } else { Found::NoWindow };
    };
    if own.holds(process) {
        return Found::Own;
    }
    if stands == Stands::Secure {
        return Found::Secure;
    }
    match (look.level, own.level) {
        (Some(level), Some(helper)) if level > helper => Found::Admin,
        (Some(_), Some(_)) => Found::Normal,
        _ => Found::Unknown,
    }
}

/// Whether input may go to the target under `reach`, or why not. Under `normal` only an ordinary
/// window passes. Under `full` no level is checked, so an admin window, one whose level can't be
/// told and a place with no window pass too, and so does the desktop the input thread stands on.
/// Under both, RigWake's own window is `own`, a desktop the thread isn't on is `desktop`, and no
/// window with the keyboard is `nofocus`.
pub fn decide(found: Found, target: Target, reach: Reach) -> Result<(), Reason> {
    match (found, reach) {
        (Found::Normal, _) => Ok(()),
        (Found::Own, _) => Err(Reason::Own),
        (Found::OtherDesktop, _) | (Found::Secure, Reach::Normal) => Err(Reason::Desktop),
        (Found::NoWindow, _) if target == Target::Keyboard => Err(Reason::NoFocus),
        (Found::Admin | Found::Unknown | Found::Secure | Found::NoWindow, Reach::Full) => Ok(()),
        // A click on no window can't be told apart from one Windows would drop.
        (Found::Admin | Found::Unknown | Found::NoWindow, Reach::Normal) => Err(Reason::Admin),
    }
}

/// What a check does to the answer's `blocked` flag: Some(true) when `decide` refused it `admin`
/// (an admin window, one it can't tell, or no window at a place) or `desktop`, Some(false) when it
/// passed, None to leave the flag (`own`, and no window with the keyboard, `nofocus`).
pub fn blocks(found: Found, target: Target, reach: Reach) -> Option<bool> {
    match decide(found, target, reach) {
        Ok(()) => Some(false),
        Err(Reason::Admin | Reason::Desktop) => Some(true),
        Err(_) => None,
    }
}

/// Whether a read of the keys' states can be believed, from what the check finds at the keyboard.
/// A read is believed only on the normal desktop with an ordinary window, or none of the helper's
/// own, in front: anything else might read a key as up when Windows dropped its up. The gate
/// reads the answer under its reach.
pub fn readable(keyboard: Found) -> Readable {
    match keyboard {
        Found::Normal | Found::Own => Readable::Yes,
        Found::OtherDesktop => Readable::OtherDesktop,
        Found::Secure => Readable::Secure,
        Found::Admin | Found::Unknown | Found::NoWindow => Readable::Admin,
    }
}

/// A sink's answer to whether a read can be believed, under `reach`. Under `full` a read is
/// believed whenever the input thread stands on the input desktop, as no window is above the
/// helper then: only a desktop the thread isn't on stays unread. Under `normal` the secure desktop
/// is another desktop.
pub fn readable_under(readable: Readable, reach: Reach) -> Readable {
    match (readable, reach) {
        (Readable::Admin | Readable::Secure, Reach::Full) => Readable::Yes,
        (Readable::Secure, Reach::Normal) => Readable::OtherDesktop,
        (readable, _) => readable,
    }
}

/// Proof 4's word for the window in front: whether it runs as admin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Front {
    /// It runs at the helper's level or below, or it is one of the helper's own.
    Normal,
    /// It runs above the helper's level.
    Admin,
    /// It can't be told: its level couldn't be read, the helper's own couldn't, or nothing is
    /// in front.
    Unknown,
}

/// Proof 4's word for the desktop that takes input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputDesktop {
    /// It opened, and its name is `Default` exactly.
    Default,
    /// Any other: the lock screen, a permission prompt, Ctrl+Alt+Del, or a desktop that wouldn't
    /// open or whose name couldn't be read.
    Other,
}

/// Proof 4's two words from one look, each half as `classify` reads it. The window's half is
/// judged as if the desktop were the normal one, so it shows on another desktop too: `classify`
/// itself puts another desktop first.
pub fn admin_check(look: &Look<'_>, own: &Own) -> (Front, InputDesktop) {
    let front = match classify(&Look { desktop: Some(NORMAL_DESKTOP), ..*look }, own) {
        // A window whose owner can't be read is refused as RigWake's own, but its level can't be
        // told.
        Found::Own if look.process.is_none() => Front::Unknown,
        // The helper's own window runs at the helper's level: not an admin one.
        Found::Normal | Found::Own => Front::Normal,
        Found::Admin => Front::Admin,
        Found::Unknown | Found::NoWindow | Found::OtherDesktop | Found::Secure => Front::Unknown,
    };
    let desktop = match classify(look, own) {
        Found::OtherDesktop | Found::Secure => InputDesktop::Other,
        Found::Normal | Found::Admin | Found::Unknown | Found::Own | Found::NoWindow => InputDesktop::Default,
    };
    (front, desktop)
}

/// Proof 4's line, exactly as the design gives it: `front: normal desktop: default`.
pub fn admin_check_line(front: Front, desktop: InputDesktop) -> String {
    let front = match front {
        Front::Normal => "normal",
        Front::Admin => "admin",
        Front::Unknown => "unknown",
    };
    let desktop = match desktop {
        InputDesktop::Default => "default",
        InputDesktop::Other => "other",
    };
    format!("front: {front} desktop: {desktop}")
}

/// Why proof 4's check can't tell admin windows with the helper as it was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blind {
    /// The helper couldn't read its own level, so every window would read unknown.
    OwnLevelUnread,
    /// The helper runs at an administrator's level or above, so an admin window is not above it
    /// and would read normal.
    Elevated,
}

/// Whether proof 4's check can tell admin windows with this helper: None when it can. It tells a
/// window by a level above the helper's own, so it needs that level read, and below an
/// administrator's. A helper started from an administrator's window runs at that level itself.
pub fn admin_check_blind(own: &Own) -> Option<Blind> {
    match own.level {
        None => Some(Blind::OwnLevelUnread),
        Some(level) if level >= ADMIN_LEVEL => Some(Blind::Elevated),
        Some(_) => None,
    }
}

/// How the helper was started, for control. Design: "Limits": a helper started as administrator
/// refuses every ask (`ctl_no` / `elevated`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Started {
    /// The normal way: control can be given.
    Normally,
    /// As administrator: control is off.
    Elevated,
    /// Its token couldn't be read. Taken as elevated: control is off.
    Unread,
    /// The installed core, which passed its own check that it runs as the system, at full reach.
    /// It runs at that level by design, so stage 2's rule is not for it: control is not switched
    /// off for its level, and its token is not read for it.
    System,
}

impl Started {
    /// Every ask is refused `elevated`.
    pub fn control_off(self) -> bool {
        matches!(self, Started::Elevated | Started::Unread)
    }
}

/// What the read of the helper's own token makes of how it was started.
pub fn started(read: Option<bool>) -> Started {
    match read {
        Some(false) => Started::Normally,
        Some(true) => Started::Elevated,
        None => Started::Unread,
    }
}

// ---- The 1 s keeping --------------------------------------------------------------------------

/// How long a window's answer is kept, so a burst of typing costs one look.
pub const KEPT_FOR: Duration = Duration::from_secs(1);

/// The most answers kept at once. The window with the keyboard and the one at a click's place
/// are two; the rest is room for a pointer that crosses a few windows within the second.
pub const KEPT_MOST: usize = 16;

/// One kept answer: the level read for a window of a process, and when it was read.
struct KeptLevel {
    window: isize,
    process: u32,
    level: u32,
    read_at: Duration,
}

/// The levels read in the last second, by window and process id. Design: "A window's answer is
/// kept for 1 s, by window and process id". Only the level is kept, the costly read. The
/// desktop's name and the window's process are read at every look, so a lock or a permission
/// prompt is seen at once, and a window that passed to another process is read anew. A level
/// that couldn't be read is never kept. It holds process ids, so it can't be printed, and it is
/// kept in memory only.
pub struct Kept {
    clock: Box<dyn FnMut() -> Duration>,
    /// In the order read, the oldest first.
    answers: Vec<KeptLevel>,
}

impl Kept {
    /// A keeping on this clock: the time since some fixed moment, which only goes forward.
    pub fn new(clock: impl FnMut() -> Duration + 'static) -> Kept {
        Kept { clock: Box::new(clock), answers: Vec::new() }
    }

    /// The level of this window of this process: the kept one while it was read under 1 s ago,
    /// else what `read` reads now, which is kept when it could be told. An answer ends 1 s after
    /// its own read, however often it was used, and one read after now (a clock that went back)
    /// ends at once.
    pub fn level(&mut self, window: isize, process: u32, read: impl FnOnce() -> Option<u32>) -> Option<u32> {
        let now = (self.clock)();
        self.answers.retain(|kept| now.checked_sub(kept.read_at).is_some_and(|age| age < KEPT_FOR));
        if let Some(kept) = self.answers.iter().find(|kept| kept.window == window && kept.process == process) {
            return Some(kept.level);
        }
        let level = read()?;
        if self.answers.len() >= KEPT_MOST {
            self.answers.remove(0);
        }
        self.answers.push(KeptLevel { window, process, level, read_at: now });
        Some(level)
    }
}

// ---- The reading of real windows ------------------------------------------------------------
// It only reads. Every handle it opens is closed by its guard on every path, a failed read
// included. A read that fails is None, which `classify` takes as another desktop, no window or
// a level it can't tell: never as normal.

/// The access asked of the input desktop: the least that lets its name be read, which is none at
/// all. The handle is used for nothing but the name, and a test checks that wherever the desktop
/// opens for a read right, it opens for none and gives the same name. To confirm in proof 4. If the
/// owner's run says `desktop: other` with Notepad in front, this is the one line to change, and
/// `DESKTOP_READOBJECTS`, a read and nothing more, is the next least.
pub const DESKTOP_ACCESS: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS(0);

/// The access asked of a window's process, as the design names it: the least that lets its token
/// be opened.
const PROCESS_ACCESS: PROCESS_ACCESS_RIGHTS = PROCESS_QUERY_LIMITED_INFORMATION;

/// What one look read, kept only until it is judged. It holds no title and no name, and it can't
/// be printed.
pub struct Reading {
    desktop: Option<String>,
    window: bool,
    process: Option<u32>,
    level: Option<u32>,
}

impl Reading {
    /// The reads as the pure decision takes them.
    pub fn look(&self) -> Look<'_> {
        Look { desktop: self.desktop.as_deref(), window: self.window, process: self.process, level: self.level }
    }
}

/// Whether a look reads the level of a window's process under `reach`: only at normal. At full no
/// level is checked (the design's "Reach"), so no window's process and no token is opened for it.
/// The level is left unread, which `classify` makes `Unknown`, and at full that passes and reads as
/// believed exactly as `Normal` and `Admin` do. RigWake's own windows are still told by the
/// window's process id, which needs nothing opened.
pub fn reads_level(reach: Reach) -> bool {
    reach == Reach::Normal
}

/// Reads the input desktop's name, the window in front's process and that process's level: what
/// the check reads for keys and text. Stage 2's read, at normal reach (proof 4's check).
pub fn read_front() -> Reading {
    let desktop = input_desktop_name();
    look_at(desktop, front_window(), None, Reach::Normal)
}

/// Reads the input desktop's name, this window's process and that process's level: what the
/// check reads for a click or a wheel step. The real sink finds the window at the place and
/// hands it over; a window that is none reads as no window. At normal reach.
pub fn read_window(window: HWND) -> Reading {
    look_at(input_desktop_name(), window, None, Reach::Normal)
}

/// As `read_front`, under `reach`, with the level taken from `kept` while it holds one for the
/// window. At full no level is read (`reads_level`).
pub fn read_front_kept(kept: &mut Kept, reach: Reach) -> Reading {
    let desktop = input_desktop_name();
    look_at(desktop, front_window(), Some(kept), reach)
}

/// As `read_window`, under `reach`, with the level taken from `kept` while it holds one for the
/// window. At full no level is read (`reads_level`).
pub fn read_window_kept(window: HWND, kept: &mut Kept, reach: Reach) -> Reading {
    look_at(input_desktop_name(), window, Some(kept), reach)
}

/// The name of the desktop that takes input, read with no right. None when it won't open, or its name
/// can't be read. The installed build's watcher asks it too (local/desk.rs).
pub fn input_desktop_name() -> Option<String> {
    open_input_desktop().and_then(|desktop| desktop_name(&desktop))
}

/// The window that has the keyboard. None of it is kept: it is asked at every look.
fn front_window() -> HWND {
    // SAFETY: takes nothing and only reads.
    unsafe { GetForegroundWindow() }
}

/// One window's process and that process's level, beside the desktop's name read just before.
/// The process is read at every look. With a keeping, the level is read only when none is kept
/// for this window of this process.
fn look_at(desktop: Option<String>, window: HWND, kept: Option<&mut Kept>, reach: Reach) -> Reading {
    // The window is asked again once its process is open, so a process id that passed to another
    // program in between gives no level, never that other program's.
    look_with(desktop, window, kept, reach, process_of, |process| level_while(process, || process_of(window)))
}

/// One look with its two reads handed in: `owner`, the window's process (no open), and `open`, a
/// process's level, which opens the process and its token. `open` is called only under a reach
/// that reads the level (`reads_level`), and only when no level is kept for the window.
fn look_with(
    desktop: Option<String>,
    window: HWND,
    kept: Option<&mut Kept>,
    reach: Reach,
    owner: impl Fn(HWND) -> Option<u32>,
    open: impl FnOnce(u32) -> Option<u32>,
) -> Reading {
    let process = owner(window);
    let level = process.filter(|_| reads_level(reach)).and_then(|process| match kept {
        Some(kept) => kept.level(window.0 as isize, process, || open(process)),
        None => open(process),
    });
    Reading { desktop, window: !window.is_invalid(), process, level }
}

/// The helper itself: its process, and its level read the same way as a window's. No part is
/// started yet, and the helper as it was started may show a window of its own.
pub fn read_own() -> Own {
    let process = std::process::id();
    Own { process, level: level_of(process), parts: Vec::new(), shows: true }
}

/// How the input thread sees the installed core (2.7): it has no window of its own, so its own
/// process may show none. Only the parts it started may, by the ids it gives as each starts.
pub fn as_core(own: Own) -> Own {
    Own { shows: false, parts: Vec::new(), ..own }
}

/// Whether the helper itself was started elevated: its own token's elevation, read once at its
/// start. None when it couldn't be read.
pub fn read_elevation() -> Option<bool> {
    // SAFETY: asks the least right and isn't inherited; the guard closes the handle it gives.
    let opened = Handle(unsafe { OpenProcess(PROCESS_ACCESS, false, std::process::id()) }.ok()?);
    let mut token = HANDLE::default();
    // SAFETY: `token` is a live HANDLE that the call writes once; the guard below closes it.
    unsafe { OpenProcessToken(opened.0, TOKEN_QUERY, &mut token) }.ok()?;
    token_elevated(&Handle(token))
}

/// Whether a token is elevated: Windows' own answer for a program started as administrator.
fn token_elevated(token: &Handle) -> Option<bool> {
    let mut elevation = TOKEN_ELEVATION::default();
    let bytes = u32::try_from(size_of::<TOKEN_ELEVATION>()).ok()?;
    let mut needed = 0u32;
    // SAFETY: `elevation` lives through the call, `bytes` is its size, and `needed` is a live u32.
    unsafe { GetTokenInformation(token.0, TokenElevation, Some((&raw mut elevation).cast()), bytes, &mut needed) }.ok()?;
    Some(elevation.TokenIsElevated != 0)
}

/// A process or token handle, closed when it goes.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: opened by this file's reads, and closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// An input desktop handle, closed when it goes.
struct DesktopHandle(HDESK);

impl Drop for DesktopHandle {
    fn drop(&mut self) {
        // SAFETY: opened by `open_input_desktop`, and closed only here.
        let _ = unsafe { CloseDesktop(self.0) };
    }
}

/// The desktop that takes input. None when it won't open: the sign-in screen, a permission prompt
/// and Ctrl+Alt+Del have another desktop, or one that won't open (the design's words).
fn open_input_desktop() -> Option<DesktopHandle> {
    // SAFETY: no flags and not inherited; the guard closes the handle it gives.
    let desktop = unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS) }.ok()?;
    Some(DesktopHandle(desktop))
}

/// A desktop's name. None when it can't be read, or isn't text.
fn desktop_name(desktop: &DesktopHandle) -> Option<String> {
    let mut name = [0u16; 256];
    let bytes = u32::try_from(size_of_val(&name)).ok()?;
    // SAFETY: `name` lives through the call, and `bytes` is its size.
    unsafe { GetUserObjectInformationW(HANDLE(desktop.0.0), UOI_NAME, Some(name.as_mut_ptr().cast()), bytes, None) }.ok()?;
    let end = name.iter().position(|&unit| unit == 0)?;
    String::from_utf16(&name[..end]).ok()
}

/// A window's process. None when there is no window, or it went before its process could be read.
fn process_of(window: HWND) -> Option<u32> {
    if window.is_invalid() {
        return None;
    }
    let mut process = 0u32;
    // SAFETY: `process` is a live u32 that the call writes once; a window that went gives 0.
    let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    (thread != 0 && process != 0).then_some(process)
}

/// A process's integrity level. None when it won't open, or its level can't be read.
fn level_of(process: u32) -> Option<u32> {
    level_while(process, || Some(process))
}

/// A process's integrity level, read only when `still`, asked once the process is open, names the
/// same process: while a handle to it is open, its id can't pass to another. None when it won't
/// open, when `still` names another process or none, or when its level can't be read.
fn level_while(process: u32, still: impl FnOnce() -> Option<u32>) -> Option<u32> {
    // SAFETY: asks the least right and isn't inherited; the guard closes the handle it gives.
    let opened = Handle(unsafe { OpenProcess(PROCESS_ACCESS, false, process) }.ok()?);
    if still() != Some(process) {
        return None;
    }
    let mut token = HANDLE::default();
    // SAFETY: `token` is a live HANDLE that the call writes once; the guard below closes it.
    unsafe { OpenProcessToken(opened.0, TOKEN_QUERY, &mut token) }.ok()?;
    token_level(&Handle(token))
}

/// A token's integrity level: the last part of its mandatory label's SID, the number Windows
/// compares when it drops input sent to a window above the sender.
fn token_level(token: &Handle) -> Option<u32> {
    token_level_of(token.0)
}

/// A token's integrity level, by a handle that stays the caller's (the installed core's read of
/// the owner's token, for the ask's start). It only reads. None when it can't be read.
pub fn token_level_of(token: HANDLE) -> Option<u32> {
    // Room for the label (16 bytes) and its SID (12), aligned for the label's pointer.
    let mut label = [0u64; 8];
    let bytes = u32::try_from(size_of_val(&label)).ok()?;
    let mut needed = 0u32;
    // SAFETY: `label` lives through the call, `bytes` is its size, and `needed` is a live u32. A
    // handle that is no token makes the call fail.
    unsafe { GetTokenInformation(token, TokenIntegrityLevel, Some(label.as_mut_ptr().cast()), bytes, &mut needed) }.ok()?;
    // SAFETY: the call wrote a TOKEN_MANDATORY_LABEL at the start of `label`, which is aligned for it.
    let sid = unsafe { label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>().read() }.Label.Sid;
    // SAFETY: `sid` points into `label`, which lives to the end of this function; it only reads.
    if !unsafe { IsValidSid(sid) }.as_bool() {
        return None;
    }
    // SAFETY: `sid` is a valid SID, so its count lies inside it.
    let last = u32::from(unsafe { *GetSidSubAuthorityCount(sid) }).checked_sub(1)?;
    // SAFETY: `sid` is valid and `last` is below its count, so the part read lies inside it.
    Some(unsafe { *GetSidSubAuthority(sid, last) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEDIUM: u32 = 0x2000;
    const HIGH: u32 = 0x3000;
    const SYSTEM: u32 = 0x4000;
    const LOW: u32 = 0x1000;
    const HELPER: Own = Own { process: 4242, level: Some(MEDIUM), parts: Vec::new(), shows: false };

    fn look(desktop: Option<&str>, process: Option<u32>, level: Option<u32>) -> Found {
        classify(&Look::of(desktop, process, level), &HELPER)
    }

    const POINT: Target = Target::At { x: 10, y: 20 };

    const FOUNDS: [Found; 7] =
        [Found::Normal, Found::Admin, Found::Unknown, Found::Own, Found::OtherDesktop, Found::Secure, Found::NoWindow];

    #[test]
    fn the_made_up_answers_decide_a_click_and_a_key() {
        let rows = [
            (Found::Normal, Ok(()), Ok(())),
            (Found::Admin, Err(Reason::Admin), Err(Reason::Admin)),
            (Found::Unknown, Err(Reason::Admin), Err(Reason::Admin)),
            (Found::Own, Err(Reason::Own), Err(Reason::Own)),
            (Found::OtherDesktop, Err(Reason::Desktop), Err(Reason::Desktop)),
            (Found::Secure, Err(Reason::Desktop), Err(Reason::Desktop)),
            // Nothing in front: a key has nowhere to go; a click on nothing can't be told.
            (Found::NoWindow, Err(Reason::Admin), Err(Reason::NoFocus)),
        ];
        for (found, click, key) in rows {
            assert_eq!(decide(found, POINT, Reach::Normal), click, "{found:?} for a click");
            assert_eq!(decide(found, Target::Keyboard, Reach::Normal), key, "{found:?} for a key");
        }
    }

    #[test]
    fn under_normal_every_stage_2_refusal_stands() {
        // Stage 2's decision, written out again: only an ordinary window passes; another desktop
        // is `desktop` whether or not the thread stands on it.
        let stage_2 = |found: Found, target: Target| match found {
            Found::Normal => Ok(()),
            Found::Admin | Found::Unknown => Err(Reason::Admin),
            Found::Own => Err(Reason::Own),
            Found::OtherDesktop | Found::Secure => Err(Reason::Desktop),
            Found::NoWindow if target == Target::Keyboard => Err(Reason::NoFocus),
            Found::NoWindow => Err(Reason::Admin),
        };
        for found in FOUNDS {
            for target in [POINT, Target::Keyboard] {
                assert_eq!(decide(found, target, Reach::Normal), stage_2(found, target), "{found:?} at {target:?}");
            }
            // A read under normal is believed as stage 2 believed it; the secure desktop is another.
            let read = readable_under(readable(found), Reach::Normal);
            let stage_2_read = match found {
                Found::Normal | Found::Own => Readable::Yes,
                Found::OtherDesktop | Found::Secure => Readable::OtherDesktop,
                Found::Admin | Found::Unknown | Found::NoWindow => Readable::Admin,
            };
            assert_eq!(read, stage_2_read, "{found:?}");
        }
        assert_eq!(Reach::default(), Reach::Normal);
    }

    #[test]
    fn under_full_no_level_is_checked() {
        for target in [POINT, Target::Keyboard] {
            assert_eq!(decide(Found::Admin, target, Reach::Full), Ok(()), "{target:?}");
            assert_eq!(decide(Found::Unknown, target, Reach::Full), Ok(()), "{target:?}");
            assert_eq!(blocks(Found::Admin, target, Reach::Full), Some(false), "{target:?}");
        }
        // No level is checked, so a click on no window passes too; a key with no window to take it
        // still has nowhere to go.
        assert_eq!(decide(Found::NoWindow, POINT, Reach::Full), Ok(()));
        assert_eq!(decide(Found::NoWindow, Target::Keyboard, Reach::Full), Err(Reason::NoFocus));
        // A read with an admin window in front is believed.
        assert_eq!(readable_under(readable(Found::Admin), Reach::Full), Readable::Yes);
        assert_eq!(readable_under(readable(Found::Unknown), Reach::Full), Readable::Yes);
    }

    #[test]
    fn under_full_another_desktop_is_refused_only_when_the_thread_is_not_on_it() {
        for target in [POINT, Target::Keyboard] {
            assert_eq!(decide(Found::Secure, target, Reach::Full), Ok(()), "{target:?}");
            assert_eq!(decide(Found::OtherDesktop, target, Reach::Full), Err(Reason::Desktop), "{target:?}");
            assert_eq!(blocks(Found::OtherDesktop, target, Reach::Full), Some(true), "{target:?}");
            assert_eq!(blocks(Found::Secure, target, Reach::Full), Some(false), "{target:?}");
        }
        // A read is believed where the thread stands, and not where it doesn't.
        assert_eq!(readable_under(readable(Found::Secure), Reach::Full), Readable::Yes);
        assert_eq!(readable_under(readable(Found::OtherDesktop), Reach::Full), Readable::OtherDesktop);
    }

    #[test]
    fn rigwakes_own_window_is_refused_as_own_under_both() {
        for reach in [Reach::Normal, Reach::Full] {
            for target in [POINT, Target::Keyboard] {
                assert_eq!(decide(Found::Own, target, reach), Err(Reason::Own), "{reach:?} {target:?}");
                assert_eq!(blocks(Found::Own, target, reach), None, "{reach:?} {target:?}");
            }
        }
    }

    #[test]
    fn the_reads_make_the_answers() {
        let normal = Some(NORMAL_DESKTOP);
        assert_eq!(look(normal, Some(7), Some(MEDIUM)), Found::Normal);
        assert_eq!(look(normal, Some(7), Some(LOW)), Found::Normal);
        assert_eq!(look(normal, Some(7), Some(HIGH)), Found::Admin);
        assert_eq!(look(normal, Some(7), Some(SYSTEM)), Found::Admin);
        assert_eq!(look(normal, Some(7), None), Found::Unknown);
        assert_eq!(look(normal, Some(HELPER.process), Some(MEDIUM)), Found::Own);
        assert_eq!(look(normal, None, None), Found::NoWindow);
        // The helper that couldn't read its own level can tell no window's.
        let blind = Own { level: None, ..HELPER };
        assert_eq!(classify(&Look::of(normal, Some(7), Some(LOW)), &blind), Found::Unknown);
        assert_eq!(classify(&Look::of(normal, Some(4242), None), &blind), Found::Own);
    }

    #[test]
    fn a_window_of_any_rigwake_process_is_own_under_both_reaches() {
        let normal = Some(NORMAL_DESKTOP);
        // The core started a face (77) and an ask (78).
        let own = Own { parts: vec![77, 78], ..HELPER };
        for process in [HELPER.process, 77, 78] {
            // Before its level, whatever that is.
            for level in [Some(MEDIUM), Some(HIGH), Some(SYSTEM), None] {
                let found = classify(&Look::of(normal, Some(process), level), &own);
                assert_eq!(found, Found::Own, "{process} {level:?}");
                for reach in [Reach::Normal, Reach::Full] {
                    for target in [POINT, Target::Keyboard] {
                        assert_eq!(decide(found, target, reach), Err(Reason::Own), "{process} {reach:?} {target:?}");
                    }
                }
            }
        }
        // Another program's window is judged as before.
        assert_eq!(classify(&Look::of(normal, Some(79), Some(MEDIUM)), &own), Found::Normal);
        assert_eq!(classify(&Look::of(normal, Some(79), Some(HIGH)), &own), Found::Admin);
        // Once the ask has ended its id is no longer RigWake's.
        let own = Own { parts: vec![77], ..HELPER };
        assert_eq!(classify(&Look::of(normal, Some(78), Some(MEDIUM)), &own), Found::Normal);
        assert_eq!(classify(&Look::of(normal, Some(77), Some(MEDIUM)), &own), Found::Own);
        // Another desktop still comes first.
        assert_eq!(classify(&Look::of(Some("Winlogon"), Some(77), Some(MEDIUM)), &own), Found::OtherDesktop);
    }

    #[test]
    fn a_window_whose_owner_cant_be_read_is_refused_while_a_rigwake_window_may_be_in_front() {
        let normal = Some(NORMAL_DESKTOP);
        let unread = Look { desktop: normal, window: true, process: None, level: None };
        let nothing = Look::of(normal, None, None);
        // A part runs, or the helper's own process may show a window: refused as own, under both.
        for own in [Own { parts: vec![77], ..HELPER }, Own { shows: true, ..HELPER }] {
            let found = classify(&unread, &own);
            assert_eq!(found, Found::Own);
            for reach in [Reach::Normal, Reach::Full] {
                for target in [POINT, Target::Keyboard] {
                    assert_eq!(decide(found, target, reach), Err(Reason::Own), "{reach:?} {target:?}");
                }
            }
            // No window at all is still no window.
            assert_eq!(classify(&nothing, &own), Found::NoWindow);
        }
        // No RigWake window can be in front: as no window, as before.
        assert_eq!(classify(&unread, &HELPER), Found::NoWindow);
        // Proof 4 can't tell such a window's level.
        let own = Own { parts: vec![77], ..HELPER };
        assert_eq!(admin_check(&unread, &own), (Front::Unknown, InputDesktop::Default));
    }

    #[test]
    fn the_installed_core_shows_no_window_of_its_own() {
        // As the core reads itself: its process and level kept, no window of its own, no part yet.
        let read = Own { shows: true, parts: vec![9], ..HELPER };
        let core = as_core(read);
        assert!(!core.shows && core.parts.is_empty());
        assert_eq!((core.process, core.level), (HELPER.process, HELPER.level));
        assert!(!core.may_be_in_front());
        // So a window whose owner can't be read is no RigWake window until a part runs. Its own
        // process is still never a target, and a part's window is its own.
        let normal = Some(NORMAL_DESKTOP);
        let unread = Look { desktop: normal, window: true, process: None, level: None };
        assert_eq!(classify(&unread, &core), Found::NoWindow);
        assert_eq!(classify(&Look::of(normal, Some(HELPER.process), Some(MEDIUM)), &core), Found::Own);
        let with_face = Own { parts: vec![77], ..core };
        assert_eq!(classify(&unread, &with_face), Found::Own);
        assert_eq!(classify(&Look::of(normal, Some(77), Some(MEDIUM)), &with_face), Found::Own);
    }

    #[test]
    fn only_the_desktop_named_default_exactly_is_the_normal_one() {
        for name in [None, Some(""), Some("Winlogon"), Some("Screen-saver"), Some("default"), Some("DEFAULT"), Some("Default ")] {
            assert_eq!(look(name, Some(7), Some(MEDIUM)), Found::OtherDesktop, "{name:?}");
            // Another desktop comes first, whatever is in front.
            assert_eq!(look(name, None, None), Found::OtherDesktop, "{name:?}");
            assert_eq!(look(name, Some(HELPER.process), None), Found::OtherDesktop, "{name:?}");
        }
    }

    /// Full access, build step 3: before each press and key the input desktop's name is compared with
    /// where the input thread stands. A desktop that changed before the watcher saw it is refused both
    /// ways, so nothing meant for one goes to the other.
    #[test]
    fn input_goes_only_to_the_desktop_the_thread_stands_on() {
        let core = as_core(HELPER);
        let with_face = Own { parts: vec![77], ..core.clone() };
        let found = |desktop, process, stands| classify_on(&Look::of(desktop, process, None), &core, stands);
        // The thread on the normal desktop, as `classify` says.
        for name in [None, Some("Default"), Some("Winlogon"), Some("Screen-saver")] {
            assert_eq!(found(name, Some(7), Stands::Normal), classify(&Look::of(name, Some(7), None), &core), "{name:?}");
        }
        assert_eq!(found(Some("Winlogon"), Some(7), Stands::Normal), Found::OtherDesktop);
        // The thread on the secure one: only that name passes, in any case of letters.
        for name in [Some("Winlogon"), Some("winlogon")] {
            assert_eq!(found(name, Some(7), Stands::Secure), Found::Secure, "{name:?}");
        }
        for name in [None, Some(""), Some("Default"), Some("Screen-saver"), Some("Winlogon2")] {
            assert_eq!(found(name, Some(7), Stands::Secure), Found::OtherDesktop, "{name:?}");
            assert_eq!(found(name, None, Stands::Secure), Found::OtherDesktop, "{name:?}");
            for target in [POINT, Target::Keyboard] {
                assert_eq!(decide(found(name, Some(7), Stands::Secure), target, Reach::Full), Err(Reason::Desktop), "{name:?} {target:?}");
            }
            assert_eq!(readable_under(readable(found(name, Some(7), Stands::Secure)), Reach::Full), Readable::OtherDesktop, "{name:?}");
        }
        // The rest as on the normal desktop under full: RigWake's own window, and no window with the
        // keyboard, are refused there too.
        let secure = Some("Winlogon");
        let of = |look: &Look<'_>| classify_on(look, &with_face, Stands::Secure);
        assert_eq!(of(&Look::of(secure, Some(77), None)), Found::Own);
        assert_eq!(of(&Look::of(secure, Some(HELPER.process), None)), Found::Own);
        assert_eq!(of(&Look { desktop: secure, window: true, process: None, level: None }), Found::Own);
        let nothing = found(secure, None, Stands::Secure);
        assert_eq!(nothing, Found::NoWindow);
        assert_eq!(decide(nothing, Target::Keyboard, Reach::Full), Err(Reason::NoFocus));
        assert_eq!(decide(nothing, POINT, Reach::Full), Ok(()));
        // Under normal nothing passes there.
        for process in [Some(7), None] {
            for target in [POINT, Target::Keyboard] {
                assert!(decide(found(secure, process, Stands::Secure), target, Reach::Normal).is_err(), "{process:?} {target:?}");
            }
        }
    }

    #[test]
    fn the_own_window_comes_before_its_level() {
        assert_eq!(look(Some(NORMAL_DESKTOP), Some(HELPER.process), None), Found::Own);
        assert_eq!(look(Some(NORMAL_DESKTOP), Some(HELPER.process), Some(SYSTEM)), Found::Own);
    }

    #[test]
    fn the_blocked_flag_is_set_by_admin_or_another_desktop_and_cleared_by_a_pass() {
        let normal = Reach::Normal;
        for target in [POINT, Target::Keyboard] {
            assert_eq!(blocks(Found::Normal, target, normal), Some(false), "{target:?}");
            assert_eq!(blocks(Found::Admin, target, normal), Some(true), "{target:?}");
            assert_eq!(blocks(Found::Unknown, target, normal), Some(true), "{target:?}");
            assert_eq!(blocks(Found::OtherDesktop, target, normal), Some(true), "{target:?}");
            assert_eq!(blocks(Found::Secure, target, normal), Some(true), "{target:?}");
            assert_eq!(blocks(Found::Own, target, normal), None, "{target:?}");
        }
        // No window: a click refused `admin` sets it; a key refused `nofocus` leaves it.
        assert_eq!(blocks(Found::NoWindow, POINT, normal), Some(true));
        assert_eq!(blocks(Found::NoWindow, Target::Keyboard, normal), None);
    }

    #[test]
    fn every_admin_refusal_sets_the_blocked_flag_and_nothing_else_does() {
        for reach in [Reach::Normal, Reach::Full] {
            for found in FOUNDS {
                for target in [POINT, Target::Keyboard] {
                    let refused = decide(found, target, reach).err();
                    let sets = blocks(found, target, reach) == Some(true);
                    assert_eq!(sets, matches!(refused, Some(Reason::Admin | Reason::Desktop)), "{found:?} at {target:?} {reach:?}");
                    // Under full nothing is ever refused `admin`.
                    assert!(reach == Reach::Normal || refused != Some(Reason::Admin), "{found:?} at {target:?}");
                }
            }
        }
    }

    #[test]
    fn a_read_of_the_keys_counts_only_with_an_ordinary_window_on_the_normal_desktop() {
        assert_eq!(readable(Found::Normal), Readable::Yes);
        assert_eq!(readable(Found::Own), Readable::Yes);
        assert_eq!(readable(Found::Secure), Readable::Secure);
        assert_eq!(readable(Found::OtherDesktop), Readable::OtherDesktop);
        assert_eq!(readable(Found::Admin), Readable::Admin);
        assert_eq!(readable(Found::Unknown), Readable::Admin);
        assert_eq!(readable(Found::NoWindow), Readable::Admin);
    }

    // ---- Proof 4: the admin check's words, from made-up reads ----

    /// A desktop that opened under another name.
    const OTHER: Option<&str> = Some("Winlogon");
    const LEVELS: [Option<u32>; 5] = [None, Some(LOW), Some(MEDIUM), Some(HIGH), Some(SYSTEM)];

    fn words(desktop: Option<&str>, process: Option<u32>, level: Option<u32>) -> (Front, InputDesktop) {
        admin_check(&Look::of(desktop, process, level), &HELPER)
    }

    #[test]
    fn the_admin_checks_line_is_the_two_words_the_design_gives() {
        let rows = [
            (Front::Normal, InputDesktop::Default, "front: normal desktop: default"),
            (Front::Admin, InputDesktop::Default, "front: admin desktop: default"),
            (Front::Unknown, InputDesktop::Default, "front: unknown desktop: default"),
            (Front::Normal, InputDesktop::Other, "front: normal desktop: other"),
            (Front::Admin, InputDesktop::Other, "front: admin desktop: other"),
            (Front::Unknown, InputDesktop::Other, "front: unknown desktop: other"),
        ];
        for (front, desktop, line) in rows {
            assert_eq!(admin_check_line(front, desktop), line);
        }
    }

    #[test]
    fn the_reads_make_the_admin_checks_words() {
        let normal = Some(NORMAL_DESKTOP);
        assert_eq!(words(normal, Some(7), Some(MEDIUM)), (Front::Normal, InputDesktop::Default));
        assert_eq!(words(normal, Some(7), Some(LOW)), (Front::Normal, InputDesktop::Default));
        assert_eq!(words(normal, Some(7), Some(HIGH)), (Front::Admin, InputDesktop::Default));
        assert_eq!(words(normal, Some(7), Some(SYSTEM)), (Front::Admin, InputDesktop::Default));
        // Each half is its own read: the window's answer shows on another desktop too.
        assert_eq!(words(OTHER, Some(7), Some(MEDIUM)), (Front::Normal, InputDesktop::Other));
        assert_eq!(words(OTHER, Some(7), Some(HIGH)), (Front::Admin, InputDesktop::Other));
        assert_eq!(words(OTHER, None, None), (Front::Unknown, InputDesktop::Other));
    }

    #[test]
    fn a_read_that_fails_says_unknown_and_never_normal() {
        let normal = Some(NORMAL_DESKTOP);
        // The window's process wouldn't open, or its level couldn't be read.
        assert_eq!(words(normal, Some(7), None), (Front::Unknown, InputDesktop::Default));
        // Nothing in front.
        assert_eq!(words(normal, None, None), (Front::Unknown, InputDesktop::Default));
        // The helper couldn't read its own level, so no other window's level can be told.
        let blind = Own { level: None, ..HELPER };
        for level in LEVELS {
            assert_eq!(admin_check(&Look::of(normal, Some(7), level), &blind).0, Front::Unknown, "{level:?}");
        }
        // Every mix of reads: a read that failed on either side gives unknown, and normal comes only
        // from a window with two levels read, its own not above the helper's, or from the helper's own.
        for desktop in [None, normal, OTHER] {
            for process in [None, Some(7), Some(HELPER.process)] {
                for level in LEVELS {
                    for helper in [None, Some(MEDIUM)] {
                        let own = Own { level: helper, ..HELPER };
                        let (front, _) = admin_check(&Look::of(desktop, process, level), &own);
                        let ours = process == Some(own.process);
                        let both_read = process.is_some() && matches!((level, helper), (Some(l), Some(h)) if l <= h);
                        assert_eq!(front == Front::Normal, ours || both_read, "{desktop:?} {process:?} {level:?} {helper:?}");
                        if !ours && (process.is_none() || level.is_none() || helper.is_none()) {
                            assert_eq!(front, Front::Unknown, "{desktop:?} {process:?} {level:?} {helper:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_desktop_is_default_only_when_it_opened_and_its_name_is_default_exactly() {
        // A desktop that wouldn't open, or whose name couldn't be read, is read as None: other.
        let names = [None, Some(""), Some("Winlogon"), Some("Screen-saver"), Some("Disconnect"), Some("default"), Some("DEFAULT"),
                     Some("Default "), Some("Default\0")];
        for name in names {
            for process in [None, Some(7), Some(HELPER.process)] {
                for level in LEVELS {
                    assert_eq!(words(name, process, level).1, InputDesktop::Other, "{name:?} {process:?} {level:?}");
                }
            }
        }
        for process in [None, Some(7), Some(HELPER.process)] {
            for level in LEVELS {
                assert_eq!(words(Some(NORMAL_DESKTOP), process, level).1, InputDesktop::Default, "{process:?} {level:?}");
            }
        }
    }

    #[test]
    fn the_admin_check_runs_only_when_the_helpers_own_level_was_read_below_an_administrators() {
        assert_eq!(ADMIN_LEVEL, HIGH);
        let at = |level| admin_check_blind(&Own { level, ..HELPER });
        assert_eq!(at(Some(MEDIUM)), None);
        assert_eq!(at(Some(LOW)), None);
        assert_eq!(at(Some(HIGH - 1)), None);
        assert_eq!(at(Some(HIGH)), Some(Blind::Elevated));
        assert_eq!(at(Some(SYSTEM)), Some(Blind::Elevated));
        assert_eq!(at(Some(u32::MAX)), Some(Blind::Elevated));
        assert_eq!(at(None), Some(Blind::OwnLevelUnread));
        // Why. A helper started as administrator reads Task Manager as normal, and one that couldn't
        // read its own level reads Notepad as unknown: either would look like a failed proof.
        let task_manager = Look::of(Some(NORMAL_DESKTOP), Some(7), Some(HIGH));
        assert_eq!(admin_check(&task_manager, &Own { level: Some(HIGH), ..HELPER }).0, Front::Normal);
        let notepad = Look::of(Some(NORMAL_DESKTOP), Some(7), Some(MEDIUM));
        assert_eq!(admin_check(&notepad, &Own { level: None, ..HELPER }).0, Front::Unknown);
    }

    #[test]
    fn the_helpers_own_window_reads_normal_whatever_its_level() {
        // It runs at the helper's own level, so it is not an admin one; its process comes before any
        // level, as in `classify`, so even a level that couldn't be read leaves it normal.
        let blind = Own { level: None, ..HELPER };
        for level in LEVELS {
            assert_eq!(words(Some(NORMAL_DESKTOP), Some(HELPER.process), level), (Front::Normal, InputDesktop::Default), "{level:?}");
            assert_eq!(words(OTHER, Some(HELPER.process), level), (Front::Normal, InputDesktop::Other), "{level:?}");
            let look = Look::of(Some(NORMAL_DESKTOP), Some(HELPER.process), level);
            assert_eq!(admin_check(&look, &blind), (Front::Normal, InputDesktop::Default), "{level:?}");
        }
    }

    // ---- The reading of real windows ----
    // Only that an answer of the right kind comes back. These tests print and keep nothing of what
    // they read: each assert has a fixed message and shows no value.

    use windows::Win32::System::StationsAndDesktops::DESKTOP_READOBJECTS;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

    /// How many handles this test program holds open now.
    fn handles() -> u32 {
        let mut count = 0u32;
        // SAFETY: the pseudo handle needs no closing, and `count` is a live u32 that the call writes once.
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) }.expect("the handle count");
        count
    }

    #[test]
    fn the_helper_reads_its_own_level_the_way_it_reads_a_windows() {
        let own = read_own();
        assert!(own.process == std::process::id(), "the helper's own process is not its own");
        assert!(own.level.is_some(), "the helper's own level couldn't be read");
        assert!(level_of(own.process) == own.level, "a second read of the helper's own level differs");
    }

    #[test]
    fn a_process_that_wont_open_has_no_level() {
        // No process can be opened by the number 0.
        assert!(level_of(0).is_none(), "a process that won't open gave a level");
    }

    #[test]
    fn a_window_whose_process_changed_once_open_gives_no_level() {
        // The helper's own process opens. Its level is read only when the window, asked again once
        // the process is open, still names that process: not another, and not none (the window went).
        let me = std::process::id();
        assert!(level_while(me, || Some(me)).is_some(), "a window that still names its process gave no level");
        assert!(level_while(me, || Some(me.wrapping_add(4))).is_none(), "a process id that passed to another program gave a level");
        assert!(level_while(me, || None).is_none(), "a window that went gave a level");
    }

    #[test]
    fn an_input_desktop_that_opens_has_a_name_that_can_be_read() {
        // The access asked for must let the name be read. When the input desktop won't open (the
        // PC is locked, say), there is nothing to check here.
        if let Some(desktop) = open_input_desktop() {
            assert!(desktop_name(&desktop).is_some_and(|name| !name.is_empty()), "the input desktop opened but its name couldn't be read");
        }
    }

    /// The input desktop's name as a read right reads it: the right next above the one asked.
    fn name_by_a_read_right() -> Option<String> {
        // SAFETY: no flags and not inherited; the guard closes the handle it gives.
        let read = unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) }.ok().map(DesktopHandle);
        read.as_ref().and_then(desktop_name)
    }

    #[test]
    fn a_real_look_on_the_normal_desktop_says_default() {
        // Three real looks. Each one taken while a read right names the input desktop Default, just
        // before and just after it, must say default. While Windows is locked or asks for
        // permission there is nothing to check.
        let own = read_own();
        for _ in 0..3 {
            let before = name_by_a_read_right().as_deref() == Some(NORMAL_DESKTOP);
            let (_, desktop) = admin_check(&read_front().look(), &own);
            let after = name_by_a_read_right().as_deref() == Some(NORMAL_DESKTOP);
            if before && after {
                assert!(desktop == InputDesktop::Default, "a look on the normal desktop didn't say default");
            }
        }
    }

    #[test]
    fn the_least_right_reads_whatever_a_read_right_reads() {
        // Wherever the input desktop opens for a read right, it opens for the right asked and gives
        // the same name. When it won't open for a read right (the PC is locked, say), there is
        // nothing to compare.
        if let Some(name) = name_by_a_read_right() {
            let asked = open_input_desktop().and_then(|desktop| desktop_name(&desktop));
            assert!(asked.as_deref() == Some(name.as_str()), "the right asked doesn't read what a read right reads");
        }
    }

    // ---- A look at one window: what the real sink asks for a click's place ----

    #[test]
    fn a_window_that_is_none_has_no_process_and_no_level() {
        // No window at a place: the look reads no process and no level, so the decision can only
        // say no window, or another desktop.
        let reading = read_window(HWND::default());
        let look = reading.look();
        assert!(look.process.is_none() && look.level.is_none(), "no window gave a process or a level");
        let found = classify(&look, &read_own());
        assert!(matches!(found, Found::NoWindow | Found::OtherDesktop), "no window was found to be a window");
    }

    #[test]
    fn a_look_at_the_window_in_front_reads_what_the_look_in_front_reads() {
        // The same window, looked at both ways. The window in front can change between the two
        // looks, so up to three tries.
        let own = read_own();
        let same = || {
            // SAFETY: takes nothing and only reads.
            let window = unsafe { GetForegroundWindow() };
            let (front, at) = (read_front(), read_window(window));
            front.look().process == at.look().process && classify(&front.look(), &own) == classify(&at.look(), &own)
        };
        assert!((0..3).any(|_| same()), "a look at the window in front differs from the look in front");
    }

    // ---- The 1 s keeping, on a clock the test moves by hand ----

    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    /// A clock at 0, and a keeping that reads it.
    fn keeping() -> (Rc<Cell<Duration>>, Kept) {
        let now = Rc::new(Cell::new(Duration::ZERO));
        let clock = Rc::clone(&now);
        (now, Kept::new(move || clock.get()))
    }

    /// A read that counts itself and gives `level`.
    fn counted(reads: &Cell<u32>, level: Option<u32>) -> impl FnOnce() -> Option<u32> {
        move || {
            reads.set(reads.get() + 1);
            level
        }
    }

    #[test]
    fn an_answer_is_kept_1_s_by_window_and_process() {
        let ms = Duration::from_millis;
        assert_eq!(KEPT_FOR, ms(1000));
        let (now, mut kept) = keeping();
        let reads = Cell::new(0);
        // The first look reads.
        assert_eq!(kept.level(100, 7, counted(&reads, Some(MEDIUM))), Some(MEDIUM));
        assert_eq!(reads.get(), 1);
        // Under 1 s later the same window of the same process is not read again, whatever a read
        // would say now: a burst of typing costs one look.
        for at in [0, 1, 500, 999] {
            now.set(ms(at));
            assert_eq!(kept.level(100, 7, counted(&reads, Some(HIGH))), Some(MEDIUM), "at {at} ms");
        }
        assert_eq!(reads.get(), 1);
        // At 1 s it is read again, and that read is kept for its own second.
        now.set(ms(1000));
        assert_eq!(kept.level(100, 7, counted(&reads, Some(HIGH))), Some(HIGH));
        assert_eq!(reads.get(), 2);
        now.set(ms(1999));
        assert_eq!(kept.level(100, 7, counted(&reads, Some(LOW))), Some(HIGH));
        assert_eq!(reads.get(), 2);
        now.set(ms(2000));
        assert_eq!(kept.level(100, 7, counted(&reads, Some(LOW))), Some(LOW));
        assert_eq!(reads.get(), 3);

        // By window and by process: another window of the same process, and the same window
        // under another process, each get a look of their own, and each answer is its own.
        let (now, mut kept) = keeping();
        let reads = Cell::new(0);
        assert_eq!(kept.level(100, 7, counted(&reads, Some(MEDIUM))), Some(MEDIUM));
        assert_eq!(kept.level(101, 7, counted(&reads, Some(LOW))), Some(LOW));
        assert_eq!(kept.level(100, 8, counted(&reads, Some(HIGH))), Some(HIGH));
        assert_eq!(reads.get(), 3);
        now.set(ms(999));
        assert_eq!(kept.level(100, 7, counted(&reads, None)), Some(MEDIUM));
        assert_eq!(kept.level(101, 7, counted(&reads, None)), Some(LOW));
        assert_eq!(kept.level(100, 8, counted(&reads, None)), Some(HIGH));
        assert_eq!(reads.get(), 3);
    }

    #[test]
    fn using_a_kept_answer_never_makes_it_last_longer() {
        let ms = Duration::from_millis;
        let (now, mut kept) = keeping();
        let reads = Cell::new(0);
        kept.level(100, 7, counted(&reads, Some(MEDIUM)));
        // Used again and again, it still ends 1 s after its own read.
        for at in [300, 600, 900, 999] {
            now.set(ms(at));
            assert_eq!(kept.level(100, 7, counted(&reads, Some(HIGH))), Some(MEDIUM), "at {at} ms");
        }
        assert_eq!(reads.get(), 1);
        now.set(ms(1000));
        assert_eq!(kept.level(100, 7, counted(&reads, Some(HIGH))), Some(HIGH));
        assert_eq!(reads.get(), 2);
    }

    #[test]
    fn a_doubt_is_never_kept_and_never_stands_in_for_an_answer() {
        let ms = Duration::from_millis;
        let (now, mut kept) = keeping();
        let reads = Cell::new(0);
        // A level that couldn't be read is not kept: the next look reads again.
        assert_eq!(kept.level(100, 7, counted(&reads, None)), None);
        assert_eq!(kept.level(100, 7, counted(&reads, None)), None);
        assert_eq!(kept.level(100, 7, counted(&reads, Some(MEDIUM))), Some(MEDIUM));
        assert_eq!(reads.get(), 3);
        // Once the second is over, a read that fails gives the doubt, not the old answer, and
        // the old answer is gone for good.
        now.set(ms(1000));
        assert_eq!(kept.level(100, 7, counted(&reads, None)), None);
        now.set(ms(1001));
        assert_eq!(kept.level(100, 7, counted(&reads, None)), None);
        assert_eq!(reads.get(), 5);
        assert!(kept.answers.is_empty(), "a doubt was kept");
        // A clock that went back keeps nothing.
        now.set(ms(5000));
        assert_eq!(kept.level(100, 7, counted(&reads, Some(MEDIUM))), Some(MEDIUM));
        now.set(ms(4000));
        assert_eq!(kept.level(100, 7, counted(&reads, Some(HIGH))), Some(HIGH));
        assert_eq!(reads.get(), 7);
    }

    #[test]
    fn no_more_than_a_few_answers_are_kept_and_the_oldest_goes_first() {
        let ms = Duration::from_millis;
        let (now, mut kept) = keeping();
        let reads = Cell::new(0);
        let most = isize::try_from(KEPT_MOST).unwrap();
        // One more window than there is room for, each read 1 ms after the one before.
        for window in 0..=most {
            now.set(ms(u64::try_from(window).unwrap()));
            assert_eq!(kept.level(window, 7, counted(&reads, Some(MEDIUM))), Some(MEDIUM));
        }
        assert_eq!(kept.answers.len(), KEPT_MOST);
        let before = reads.get();
        // The newest are still kept; the oldest was dropped, and is read again.
        assert_eq!(kept.level(most, 7, counted(&reads, None)), Some(MEDIUM));
        assert_eq!(kept.level(1, 7, counted(&reads, None)), Some(MEDIUM));
        assert_eq!(reads.get(), before);
        assert_eq!(kept.level(0, 7, counted(&reads, Some(HIGH))), Some(HIGH));
        assert_eq!(reads.get(), before + 1);
        assert_eq!(kept.answers.len(), KEPT_MOST);
        // Answers past their second make room by themselves.
        now.set(ms(10_000));
        assert_eq!(kept.level(500, 7, counted(&reads, Some(LOW))), Some(LOW));
        assert_eq!(kept.answers.len(), 1);
    }

    #[test]
    fn a_look_through_the_keeping_reads_what_a_plain_look_reads() {
        // The window in front, looked at plainly, then twice through the keeping: the second of
        // those takes the kept level. The window in front can change between looks, so up to
        // three tries.
        let own = read_own();
        let same = || {
            let (_, mut kept) = keeping();
            let (plain, first, second) =
                (read_front(), read_front_kept(&mut kept, Reach::Normal), read_front_kept(&mut kept, Reach::Normal));
            let found = |reading: &Reading| (reading.look().process, classify(&reading.look(), &own));
            found(&plain) == found(&first) && found(&first) == found(&second)
        };
        assert!((0..3).any(|_| same()), "a look through the keeping differs from a plain look");
        // No window: nothing is read, and nothing is kept.
        let (_, mut kept) = keeping();
        let reading = read_window_kept(HWND::default(), &mut kept, Reach::Normal);
        assert!(reading.look().process.is_none() && reading.look().level.is_none(), "no window gave a process or a level");
        assert!(kept.answers.is_empty(), "no window left an answer behind");
    }

    // ---- The level's read under each reach ----

    /// One look at a made-up window on `desktop` through made-up reads: its owner is `process`,
    /// and each open of a process for its level is counted and gives `level`.
    fn counted_look(reach: Reach, desktop: &str, process: Option<u32>, level: Option<u32>, kept: Option<&mut Kept>) -> (Reading, u32) {
        let opens = std::cell::Cell::new(0);
        let window = HWND(42 as *mut std::ffi::c_void);
        let reading = look_with(Some(desktop.to_string()), window, kept, reach, |_| process, |_| {
            opens.set(opens.get() + 1);
            level
        });
        (reading, opens.get())
    }

    #[test]
    fn at_full_reach_no_target_process_or_token_is_opened() {
        assert!(!reads_level(Reach::Full));
        // The core started a face (77).
        let own = Own { parts: vec![77], ..HELPER };
        // An ordinary window, an admin one, the system's and one that can't be told: none is opened.
        for level in [Some(LOW), Some(MEDIUM), Some(HIGH), Some(SYSTEM), None] {
            let (reading, opens) = counted_look(Reach::Full, NORMAL_DESKTOP, Some(7), level, None);
            assert_eq!(opens, 0, "{level:?}");
            assert_eq!(reading.look().level, None, "{level:?}");
            // Every outcome at full is the one the level's read would have given.
            let found = classify(&reading.look(), &own);
            let with_level = classify(&Look { level, ..reading.look() }, &own);
            for target in [POINT, Target::Keyboard] {
                assert_eq!(decide(found, target, Reach::Full), decide(with_level, target, Reach::Full), "{level:?}");
                assert_eq!(blocks(found, target, Reach::Full), blocks(with_level, target, Reach::Full), "{level:?}");
            }
            assert_eq!(readable_under(readable(found), Reach::Full), readable_under(readable(with_level), Reach::Full));
            let elsewhere = |found: Found| matches!(readable(found), Readable::OtherDesktop | Readable::Secure);
            assert_eq!(elsewhere(found), elsewhere(with_level), "{level:?}");
        }
        // RigWake's own window, by its process id alone: own, with nothing opened.
        let (reading, opens) = counted_look(Reach::Full, NORMAL_DESKTOP, Some(77), Some(MEDIUM), None);
        assert_eq!((classify(&reading.look(), &own), opens), (Found::Own, 0));
        // 2.7: an owner that can't be read while a part runs is refused as own; with no part, no window.
        let (reading, opens) = counted_look(Reach::Full, NORMAL_DESKTOP, None, None, None);
        assert_eq!((classify(&reading.look(), &own), opens), (Found::Own, 0));
        assert_eq!(classify(&reading.look(), &HELPER), Found::NoWindow);
        assert_eq!(decide(classify(&reading.look(), &HELPER), Target::Keyboard, Reach::Full), Err(Reason::NoFocus));
        // Another desktop is refused as before.
        let (reading, opens) = counted_look(Reach::Full, "Winlogon", Some(7), Some(MEDIUM), None);
        assert_eq!((decide(classify(&reading.look(), &own), POINT, Reach::Full), opens), (Err(Reason::Desktop), 0));
        // Through the keeping: nothing opened and nothing kept.
        let (_, mut kept) = keeping();
        let (_, opens) = counted_look(Reach::Full, NORMAL_DESKTOP, Some(7), Some(HIGH), Some(&mut kept));
        assert_eq!(opens, 0);
        assert!(kept.answers.is_empty());
    }

    #[test]
    fn at_normal_reach_the_level_is_still_read() {
        assert!(reads_level(Reach::Normal));
        for (level, found) in [(Some(MEDIUM), Found::Normal), (Some(HIGH), Found::Admin), (None, Found::Unknown)] {
            let (reading, opens) = counted_look(Reach::Normal, NORMAL_DESKTOP, Some(7), level, None);
            assert_eq!((classify(&reading.look(), &HELPER), opens), (found, 1), "{level:?}");
        }
        // No owner: nothing to open.
        let (_, opens) = counted_look(Reach::Normal, NORMAL_DESKTOP, None, None, None);
        assert_eq!(opens, 0);
        // Through the keeping: read once, then kept for its second.
        let (_, mut kept) = keeping();
        let (first, opens) = counted_look(Reach::Normal, NORMAL_DESKTOP, Some(7), Some(HIGH), Some(&mut kept));
        assert_eq!((first.look().level, opens), (Some(HIGH), 1));
        let (second, opens) = counted_look(Reach::Normal, NORMAL_DESKTOP, Some(7), Some(MEDIUM), Some(&mut kept));
        assert_eq!((second.look().level, opens), (Some(HIGH), 0));
    }

    // ---- Started as administrator: control is off ----

    #[test]
    fn a_helper_started_elevated_or_unread_has_control_off() {
        assert_eq!(started(Some(false)), Started::Normally);
        assert_eq!(started(Some(true)), Started::Elevated);
        // A token that couldn't be read is taken as elevated: control stays off.
        assert_eq!(started(None), Started::Unread);
        assert!(!Started::Normally.control_off());
        assert!(Started::Elevated.control_off());
        assert!(Started::Unread.control_off());
    }

    #[test]
    fn the_helper_reads_whether_it_was_started_elevated() {
        // Only that an answer comes back: the test prints and keeps nothing of it.
        assert!(read_elevation().is_some(), "the helper's own elevation couldn't be read");
        assert!(read_elevation() == read_elevation(), "two reads of the helper's own elevation differ");
    }

    #[test]
    fn every_handle_the_elevation_read_opens_is_closed() {
        let growth = || {
            let before = handles();
            for _ in 0..500 {
                let _ = read_elevation();
            }
            handles().saturating_sub(before)
        };
        assert!((0..3).any(|_| growth() < 250), "the elevation read left handles open");
    }

    #[test]
    fn every_handle_the_reads_open_is_closed() {
        let own = read_own();
        let me = std::process::id();
        // How many more handles this test program holds after 500 rounds of every path: a look; the
        // helper's own level; a process that won't open; System (process 4 on every Windows), which
        // opens with the least right while its token, as a rule, won't; and a process that opens
        // whose window then went.
        let growth = || {
            let before = handles();
            for _ in 0..500 {
                let _ = admin_check(&read_front().look(), &own);
                let _ = read_own();
                let _ = level_of(0);
                let _ = level_of(4);
                let _ = level_while(me, || None);
            }
            handles().saturating_sub(before)
        };
        // A leak of one handle a round leaves 500 or more every time. The tests that run beside
        // this one (the desktop's capture among them) open and close their own, so a count is taken
        // up to three times and one that stays low passes.
        assert!((0..3).any(|_| growth() < 250), "the reads left handles open");
    }
}
