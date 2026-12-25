#![cfg(feature = "inject")]
// The real sink: the installed build's last step, "do it". Design: "The three sinks", "Injection
// in the helper" and "DPI awareness and the self-check" in
// docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//
// Built only with the inject feature, which no build Claude runs has. It holds no test and no doc
// comment: no test program may hold it, and the owner's checklist is its only test. So it decides
// nothing. Each call asks records.rs, which every build has and tests, for that call's records,
// and hands them to `send`, the one place Windows' input call is made. When Windows takes fewer
// than were sent, the ups of what it did take go at once, and the call answers `failed`, so
// nothing a character, text or a tap pressed stays down. Every other function here only reads.
// It reads no window title or class, and logs nothing.

use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_PER_MONITOR_AWARE, GetAwarenessFromDpiAwarenessContext, GetThreadDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetDoubleClickTime, GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC_EX,
    MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, MapVirtualKeyExW, SendInput, VIRTUAL_KEY, VK_L, VK_LBUTTON,
    VK_MBUTTON, VK_RBUTTON, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId, MONITORINFOF_PRIMARY,
    SM_CXSCREEN, SM_CYSCREEN, SM_SWAPBUTTON, SYSTEM_METRICS_INDEX, WindowFromPoint,
};

use super::records::{self, Layout, Monitor, Rec, SelfReads};
use super::sink::InputSink;
use super::target::{self, Found, Kept, Own, Reach, Readable, Target};
use super::wire::{Button, Reason};
use crate::desk::{Desk, Stand};
use crate::local::desk;

// records.rs keeps Windows' numbers as its own, so its tests need no Windows part. Each is held
// to the library's here, when this file is compiled.
const _: () = {
    assert!(records::MOUSE_MOVE == MOUSEEVENTF_MOVE.0);
    assert!(records::MOUSE_LEFT_DOWN == MOUSEEVENTF_LEFTDOWN.0);
    assert!(records::MOUSE_LEFT_UP == MOUSEEVENTF_LEFTUP.0);
    assert!(records::MOUSE_RIGHT_DOWN == MOUSEEVENTF_RIGHTDOWN.0);
    assert!(records::MOUSE_RIGHT_UP == MOUSEEVENTF_RIGHTUP.0);
    assert!(records::MOUSE_MIDDLE_DOWN == MOUSEEVENTF_MIDDLEDOWN.0);
    assert!(records::MOUSE_MIDDLE_UP == MOUSEEVENTF_MIDDLEUP.0);
    assert!(records::MOUSE_WHEEL == MOUSEEVENTF_WHEEL.0);
    assert!(records::MOUSE_HWHEEL == MOUSEEVENTF_HWHEEL.0);
    assert!(records::MOUSE_VIRTUAL_DESK == MOUSEEVENTF_VIRTUALDESK.0);
    assert!(records::MOUSE_ABSOLUTE == MOUSEEVENTF_ABSOLUTE.0);
    assert!(records::KEY_EXTENDED == KEYEVENTF_EXTENDEDKEY.0);
    assert!(records::KEY_UP == KEYEVENTF_KEYUP.0);
    assert!(records::KEY_UNICODE == KEYEVENTF_UNICODE.0);
    assert!(records::KEY_SCANCODE == KEYEVENTF_SCANCODE.0);
    assert!(records::PER_MONITOR == DPI_AWARENESS_PER_MONITOR_AWARE.0);
    assert!(records::VK_L == VK_L.0);
    assert!(records::VK_LEFT_BUTTON == VK_LBUTTON.0);
    assert!(records::VK_RIGHT_BUTTON == VK_RBUTTON.0);
    assert!(records::VK_MIDDLE_BUTTON == VK_MBUTTON.0);
};

// How long the aim check waits before it reads the pointer once more.
const AIM_AGAIN: Duration = Duration::from_millis(1);

// The real sink. It lives on the input thread, which makes it there.
pub struct RealSink {
    // The helper itself, read once, the way a window is read.
    own: Own,
    // The windows' levels read in the last second.
    kept: Kept,
    // The captured size, from the last self-check that passed. None before one, and after one
    // that failed: then no move counts as arrived.
    size: Option<(u32, u32)>,
    // Whether the owner swapped the mouse buttons, read at each self-check, so a button's down
    // and its up name the same button within an epoch.
    swapped: bool,
    // The core's reach, handed to each look: target.rs decides from it whether a window's level is
    // read at all.
    reach: Reach,
    // The desktop this thread stands on, with its handle. Each check compares it with the one that
    // takes input at that moment.
    stand: Stand<desk::Desktop>,
}

impl RealSink {
    // The sink, on the thread that calls it, at the core's reach. The installed build is the core,
    // which has no window of its own (2.7): only the parts it started, given by their ids as each
    // starts and ends, may show RigWake's windows.
    pub fn start(reach: Reach) -> RealSink {
        let started = Instant::now();
        RealSink {
            own: target::as_core(target::read_own()),
            kept: Kept::new(move || started.elapsed()),
            size: None,
            swapped: false,
            reach,
            stand: Stand::default(),
        }
    }
}

impl InputSink for RealSink {
    fn self_check(&mut self, w: u32, h: u32) -> Result<(), u8> {
        let reads = SelfReads { awareness: awareness(), screen: (metric(SM_CXSCREEN), metric(SM_CYSCREEN)), monitor: monitor_at_origin() };
        let result = records::self_check_of(&reads, w, h);
        self.size = result.is_ok().then_some((w, h));
        self.swapped = records::swapped_of(metric(SM_SWAPBUTTON));
        result
    }

    fn double_click(&mut self) -> Option<u32> {
        // SAFETY: takes nothing and only reads.
        let time = unsafe { GetDoubleClickTime() };
        (time != 0).then_some(time)
    }

    fn check(&mut self, to: Target) -> Found {
        let reading = match to {
            Target::At { x, y } => target::read_window_kept(window_at(x, y), &mut self.kept, self.reach),
            Target::Keyboard => target::read_front_kept(&mut self.kept, self.reach),
        };
        target::classify_on(&reading.look(), &self.own, self.stand.on())
    }

    fn move_to(&mut self, nx: u16, ny: u16) -> bool {
        if call(&records::move_to(nx, ny)).is_err() {
            return false;
        }
        let (w, h) = self.size.unwrap_or((0, 0));
        if records::arrived(pointer(), nx, ny, w, h) {
            return true;
        }
        thread::sleep(AIM_AGAIN);
        records::arrived(pointer(), nx, ny, w, h)
    }

    fn button(&mut self, button: Button, down: bool, nx: u16, ny: u16) -> Result<(), Reason> {
        call(&records::button(button, down, nx, ny, self.swapped))
    }

    fn wheel(&mut self, dx: i16, dy: i16, nx: u16, ny: u16) -> Result<(), Reason> {
        call(&records::wheel(dx, dy, nx, ny))
    }

    // The ids of the parts the core holds open: their windows are RigWake's own (target.rs).
    fn set_parts(&mut self, parts: &[u32]) {
        self.own.parts = parts.to_vec();
    }

    // This thread moves to the desktop that takes input, if that is the one it was told. A move that
    // fails leaves it where it was (desk.rs's Stand).
    fn stand_on(&mut self, to: Desk) -> Result<(), u32> {
        self.stand.step(to, desk::open, desk::name, desk::enter)
    }

    fn locked(&mut self) -> Option<bool> {
        crate::tray::session_locked()
    }

    fn key(&mut self, code: u8, down: bool) -> Result<(), Reason> {
        call(&records::key(code, down))
    }

    fn key_taps(&mut self, code: u8, count: u8) -> Result<(), Reason> {
        call(&records::key_taps(code, count))
    }

    fn char_key(&mut self, unit: u16, shift_held: bool, win_held: bool) -> Result<(), Reason> {
        let mut layout = FrontLayout::read().ok_or(Reason::NoKey)?;
        call(&records::char_plan(unit, shift_held, win_held, &mut layout)?)
    }

    fn text(&mut self, units: &[u16]) -> Result<(), Reason> {
        call(&records::text(units))
    }

    fn release(&mut self, buttons: u8, keys: &[u8]) {
        send(&records::release(buttons, keys, self.swapped));
    }

    fn can_read(&mut self) -> Readable {
        target::readable(self.check(Target::Keyboard))
    }

    fn still_down(&mut self, buttons: u8, keys: &[u8]) -> (u8, Vec<u8>) {
        records::still_down(buttons, keys, self.swapped, key_state)
    }
}

// One call: its records sent, and when Windows took fewer, the ups of what it took.
fn call(records: &[Rec]) -> Result<(), Reason> {
    let taken = send(records);
    if records::took_all(records, taken) {
        return Ok(());
    }
    send(&records::ups_owed(records, taken));
    Err(Reason::Failed)
}

// Windows' input call, the one place it is made: the records as the library's type, as one call,
// with the size of one record as Windows asks. How many Windows took. No record is no call.
fn send(records: &[Rec]) -> u32 {
    if records.is_empty() {
        return 0;
    }
    let Ok(size) = i32::try_from(size_of::<INPUT>()) else {
        return 0;
    };
    let inputs: Vec<INPUT> = records.iter().map(|&record| input_of(record)).collect();
    // SAFETY: `inputs` lives through the call, and `size` is the size of one INPUT.
    unsafe { SendInput(&inputs, size) }
}

// One record as the library's type, each number as records.rs made it.
fn input_of(record: Rec) -> INPUT {
    match record {
        Rec::Mouse { dx, dy, data, flags } => INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT { dx, dy, mouseData: data, dwFlags: MOUSE_EVENT_FLAGS(flags), time: 0, dwExtraInfo: 0 },
            },
        },
        Rec::Key { vk, scan, flags } => INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: KEYBD_EVENT_FLAGS(flags), time: 0, dwExtraInfo: 0 },
            },
        },
    }
}

// The layout of the window with the keyboard, as its thread has it. None when no window has the
// keyboard: then no character key is sent.
struct FrontLayout(HKL);

impl FrontLayout {
    fn read() -> Option<FrontLayout> {
        // SAFETY: takes nothing and only reads.
        let window = unsafe { GetForegroundWindow() };
        if window.is_invalid() {
            return None;
        }
        // SAFETY: only reads; no process id is asked for.
        let thread = unsafe { GetWindowThreadProcessId(window, None) };
        if thread == 0 {
            return None;
        }
        // SAFETY: only reads.
        Some(FrontLayout(unsafe { GetKeyboardLayout(thread) }))
    }
}

impl Layout for FrontLayout {
    fn key_for(&mut self, unit: u16) -> i16 {
        // SAFETY: only reads.
        unsafe { VkKeyScanExW(unit, self.0) }
    }

    fn scan_of(&mut self, vk: u16) -> u32 {
        // SAFETY: only reads.
        unsafe { MapVirtualKeyExW(u32::from(vk), MAPVK_VK_TO_VSC_EX, Some(self.0)) }
    }
}

// The window at a desktop pixel: the top one of the window found there, as Windows tells a
// click's target. None there reads as no window.
fn window_at(x: u16, y: u16) -> HWND {
    // SAFETY: only reads.
    let window = unsafe { WindowFromPoint(POINT { x: i32::from(x), y: i32::from(y) }) };
    if window.is_invalid() {
        return window;
    }
    // SAFETY: only reads; a window that went gives none.
    unsafe { GetAncestor(window, GA_ROOT) }
}

// The pointer's place in desktop pixels. None when it can't be read.
fn pointer() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    // SAFETY: `point` is a live POINT that the call writes once.
    unsafe { GetCursorPos(&mut point) }.ok()?;
    Some((point.x, point.y))
}

// One of Windows' numbers about the desktop, as this thread sees it.
fn metric(index: SYSTEM_METRICS_INDEX) -> i32 {
    // SAFETY: only reads.
    unsafe { GetSystemMetrics(index) }
}

// This thread's DPI awareness, by Windows' number.
fn awareness() -> i32 {
    // SAFETY: both only read; the context is this thread's own.
    unsafe { GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext()) }.0
}

// The monitor at desktop pixel (0, 0). None when there is none there, or it can't be read.
fn monitor_at_origin() -> Option<Monitor> {
    // SAFETY: only reads; with no monitor there it gives none.
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTONULL) };
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO { cbSize: u32::try_from(size_of::<MONITORINFO>()).ok()?, ..MONITORINFO::default() };
    // SAFETY: `info` lives through the call, and its cbSize is its size.
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let rect = info.rcMonitor;
    Some(Monitor { primary: info.dwFlags & MONITORINFOF_PRIMARY != 0, left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom })
}

// One key's or button's state now: down while the top bit is set.
fn key_state(vk: u16) -> i16 {
    // SAFETY: only reads.
    unsafe { GetAsyncKeyState(i32::from(vk)) }
}
