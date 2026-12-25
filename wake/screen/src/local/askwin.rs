#![cfg(feature = "inject")]
// The ask window: one window for every question, Allow control, the bond's code, and stage 3's away
// question and away code, in the ask process the core starts at high. Design: "The ask window" in
// docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md; the code question is
// stage 2's code window. It takes local/codewin.rs's place (build step 2, Part J). Stage 3, build
// step 2, Part D: the buttons are the frame's, as many as the question has (codeview.rs).
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it. So it decides nothing: codeview.rs, which the tests read, says what the window shows,
// where each part sits, which button a point is on, when a click counts, whether a window lies over
// it, how Windows is asked to hide it, and which messages never reach it. This file makes the calls,
// on the ask's one thread, which owns its one window.
//
// The window is made unseen, then hidden from capture (left out of it, else shown black in it). If
// Windows refuses both, it is destroyed unseen, `shown` is never said, and the ask says `closed`.
// Only once hidden is it shown, on top, without taking the keyboard: it is never activated, not
// even by a click, and every keyboard message on the thread is dropped before it is handed on. It
// has no button control and so no default button: its buttons are drawn and take the left mouse
// button only.
//
// Every 100 ms, and at each press and release, it reads the windows above it: from its own place in
// the order up to the top, each one's being visible, its place on the screen and, for a visible one,
// the compositor's cloak word (a cloaked window draws nothing, so it is left out). It reads nothing
// else of them and does nothing to them. The core's pipe is looked at between messages: its end
// ends the window with no answer, a second question too, with `closed`.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Instant;

use windows::Win32::Foundation::{COLORREF, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WIN32_ERROR, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, CreateFontIndirectW,
    DEFAULT_CHARSET, DFC_BUTTON, DFCS_BUTTONPUSH, DFCS_INACTIVE, DRAW_TEXT_FORMAT, DT_CENTER, DT_LEFT, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DeleteObject, DrawFrameControl, DrawTextW, EndPaint, FW_BOLD, FW_NORMAL,
    GetSysColor, HBRUSH, HDC, HFONT, InvalidateRect, LOGFONTW, PAINTSTRUCT, SYS_COLOR_INDEX, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GW_HWNDFIRST, GW_HWNDPREV, GetMessageW,
    GetSystemMetrics, GetWindow, GetWindowRect, IDC_ARROW, IsWindowVisible, KillTimer, LoadCursorW, MA_NOACTIVATE, MSG,
    RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetTimer,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR, WINDOW_DISPLAY_AFFINITY,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_DPICHANGED, WM_IME_CHAR, WM_IME_KEYDOWN, WM_IME_KEYLAST, WM_IME_KEYUP,
    WM_KEYFIRST, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_CAPTION,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU,
};
use windows::core::{PCWSTR, w};

use crate::bond::Hidden;
use crate::codeview::{self, Affinity, Ask, Frame, Part, Style};
use crate::parts::{FromAsk, Question, ToAsk};

// codeview.rs keeps Windows' numbers as its own, so its tests need no Windows part. Each is held to
// the library's here, when this file is compiled.
const _: () = {
    assert!(Affinity::Exclude.number() == WDA_EXCLUDEFROMCAPTURE.0);
    assert!(Affinity::Monitor.number() == WDA_MONITOR.0);
    assert!(codeview::KEY_FIRST == WM_KEYFIRST);
    assert!(codeview::KEY_LAST == WM_IME_KEYLAST);
    assert!(codeview::IME_CHAR == WM_IME_CHAR);
    assert!(codeview::IME_KEYDOWN == WM_IME_KEYDOWN);
    assert!(codeview::IME_KEYUP == WM_IME_KEYUP);
};

const CLASS: PCWSTR = w!("RigWakeScreenAsk");
// The window's timer: the windows above are read, and the clock looked at, this often.
const TIMER: usize = 1;
const TIMER_MS: u32 = codeview::READ_EVERY.as_millis() as u32;
// Always on top, never activated, out of the taskbar and the task switcher; a title bar with only
// the close box.
const EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0);
const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_POPUP.0 | WS_CAPTION.0 | WS_SYSMENU.0);
// The text's face.
const FACE: &str = "Segoe UI";

// The window that is up: its handle, its state, where its parts sit, and what it showed at the last
// look.
struct Up {
    window: HWND,
    ask: Ask,
    frame: Frame,
    looked: codeview::View,
}

thread_local! {
    static UP: RefCell<Option<Up>> = const { RefCell::new(None) };
    // The window's one answer, set by its procedure; the loop ends once it is there.
    static ANSWER: Cell<Option<FromAsk>> = const { Cell::new(None) };
}

// Shows `question` until its one answer, its time, or the core's end, and says what it has to say
// through `say`. Gives the exit code: 0, or 1 when a word couldn't be said.
pub fn run(question: Question, high: bool, hear: &Receiver<ToAsk>, say: &mut dyn FnMut(FromAsk) -> bool) -> i32 {
    let Some((window, hidden)) = show(question) else {
        return if say(FromAsk::Closed) { 0 } else { 1 };
    };
    if !say(FromAsk::Shown { hidden, high }) {
        close(window);
        return 1;
    }
    let answer = pump(hear);
    close(window);
    match answer {
        Some(answer) if !say(answer) => 1,
        _ => 0,
    }
}

// The thread's messages until the window's answer, the core's end (None), or a second question.
fn pump(hear: &Receiver<ToAsk>) -> Option<FromAsk> {
    let mut message = MSG::default();
    loop {
        if let Some(answer) = ANSWER.take() {
            return Some(answer);
        }
        match hear.try_recv() {
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => return None,
            // One question to an ask: a second one is not asked.
            Ok(_) => return Some(FromAsk::Closed),
        }
        // SAFETY: `message` is ours to fill. No window filter: this thread has its one window only.
        let got = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if got.0 == 0 || got.0 == -1 {
            return Some(FromAsk::Closed);
        }
        // No key reaches the window: every keyboard message on this thread is dropped.
        if codeview::is_key(message.message) {
            continue;
        }
        // SAFETY: `message` was just filled by GetMessageW.
        unsafe { DispatchMessageW(&message) };
    }
}

// Makes the window unseen, sizes and places it, hides it from capture, and only then shows it. None
// when nothing was shown: it couldn't be made or placed, or Windows wouldn't hide it.
fn show(question: Question) -> Option<(HWND, Hidden)> {
    let instance = make_class()?;
    // SAFETY: the class is registered and its name is a constant text. Not visible: no WS_VISIBLE.
    let window = unsafe { CreateWindowExW(EX_STYLE, CLASS, PCWSTR::null(), STYLE, 0, 0, 1, 1, None, None, Some(instance), None) }.ok()?;
    // SAFETY: the window is this thread's own.
    let frame = Frame::at(&question, unsafe { GetDpiForWindow(window) });
    if place(window, &frame).is_none() {
        close(window);
        return None;
    }
    // SAFETY: the window is this thread's own and top-level; the numbers are Windows' own.
    let hidden = codeview::hide(|affinity| unsafe { SetWindowDisplayAffinity(window, WINDOW_DISPLAY_AFFINITY(affinity.number())) }.is_ok());
    let Some(hidden) = hidden else {
        close(window);
        return None;
    };
    let now = Instant::now();
    let ask = Ask::new(question, now);
    let looked = look(&ask, now);
    UP.with(|up| *up.borrow_mut() = Some(Up { window, ask, frame, looked }));
    // SAFETY: the window is this thread's own. It is shown without being activated.
    unsafe {
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        let _ = SetTimer(Some(window), TIMER, TIMER_MS, None);
    }
    read_above(window);
    Some((window, hidden))
}

// Registers the window's class, and gives this program's module.
fn make_class() -> Option<HINSTANCE> {
    // SAFETY: with no name the call gives this program's own module; nothing to free.
    let instance: HINSTANCE = unsafe { GetModuleHandleW(PCWSTR::null()) }.ok()?.into();
    // SAFETY: a system cursor, by its constant; nothing to free.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(ask_proc),
        hInstance: instance,
        hCursor: cursor,
        // The window's own colour, Windows' way of naming a system colour as a brush.
        hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as usize as *mut c_void),
        lpszClassName: CLASS,
        ..Default::default()
    };
    // SAFETY: `class` is whole and lives through the call; its procedure has the right type and its
    // name is a constant.
    let made = unsafe { RegisterClassExW(&class) } != 0 || WIN32_ERROR::from_thread() == ERROR_CLASS_ALREADY_EXISTS;
    made.then_some(instance)
}

// Sizes the window for its frame and puts it in the middle of the main screen.
fn place(window: HWND, frame: &Frame) -> Option<()> {
    let mut outer = RECT { left: 0, top: 0, right: frame.width, bottom: frame.height };
    // SAFETY: `outer` is ours; the styles are the window's own.
    unsafe { AdjustWindowRectExForDpi(&mut outer, STYLE, false, EX_STYLE, frame.dpi) }.ok()?;
    let (width, height) = (outer.right - outer.left, outer.bottom - outer.top);
    // SAFETY: plain reads of the main screen's size.
    let (screen_w, screen_h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let (x, y) = codeview::centred(screen_w, screen_h, width, height);
    // SAFETY: the window is this thread's own. Not shown, not activated, its place on top kept.
    unsafe { SetWindowPos(window, None, x, y, width, height, SWP_NOACTIVATE | SWP_NOZORDER) }.ok()
}

// The window goes, with its timer.
fn close(window: HWND) {
    UP.with(|up| up.borrow_mut().take());
    // SAFETY: the window is this thread's own.
    unsafe {
        let _ = KillTimer(Some(window), TIMER);
        let _ = DestroyWindow(window);
    }
}

// A window's place on the screen. None when it can't be read.
fn screen_place(window: HWND) -> Option<codeview::Rect> {
    let mut place = RECT::default();
    // SAFETY: `place` is ours to fill; a window that went makes the call fail.
    unsafe { GetWindowRect(window, &mut place) }.ok()?;
    Some(codeview::Rect { left: place.left, top: place.top, right: place.right, bottom: place.bottom })
}

// The compositor's cloak word for a window: 0 when it is drawn. None when it can't be read.
fn cloak_of(window: HWND) -> Option<u32> {
    let mut word = 0u32;
    // SAFETY: `word` is ours to fill, a DWORD of 4 bytes, as Microsoft's page gives the value; a
    // window that went makes the call fail.
    unsafe { DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut word).cast(), size_of::<u32>() as u32) }.ok()?;
    Some(word)
}

// One read of the windows above `window`, from it up to the top of the order: each visible one's
// place and cloak word. The read is whole when the last window reached is the top one. codeview.rs
// judges it.
fn in_the_way(window: HWND) -> bool {
    let own = screen_place(window);
    let mut above = Vec::new();
    let mut last = window;
    for _ in 0..=codeview::MOST_ABOVE {
        // SAFETY: a read of the order only; a window that went makes the call fail.
        let Ok(next) = (unsafe { GetWindow(last, GW_HWNDPREV) }) else { break };
        // SAFETY: a read of one flag of a window; one that went reads as not visible.
        if unsafe { IsWindowVisible(next) }.as_bool() {
            above.push(codeview::Above { place: screen_place(next), cloaked: cloak_of(next) });
        }
        last = next;
    }
    // SAFETY: a read of the order only.
    let top = unsafe { GetWindow(window, GW_HWNDFIRST) }.ok();
    codeview::in_the_way(own, &above, top == Some(last))
}

// Reads the windows above, for the window that is up.
fn read_above(window: HWND) {
    let way = in_the_way(window);
    UP.with(|up| {
        if let Some(up) = up.borrow_mut().as_mut().filter(|up| up.window == window) {
            up.ask.read(Instant::now(), way);
        }
    });
}

// The window's procedure.
extern "system" fn ask_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        // A click never activates it, so it never takes the keyboard.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_PAINT => {
            paint(window);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP => {
            click(window, lparam, message == WM_LBUTTONDOWN);
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            moved(window, wparam, lparam);
            return LRESULT(0);
        }
        WM_TIMER => {
            tick(window);
            return LRESULT(0);
        }
        // The close box.
        WM_CLOSE => {
            let closed = UP.with(|up| up.borrow_mut().as_mut().filter(|up| up.window == window).and_then(|up| up.ask.close_box()));
            answer(closed);
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            dpi_changed(window, wparam, lparam);
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: the arguments are the ones Windows gave this call.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

// The window's answer, if there is one: the loop ends with it.
fn answer(said: Option<FromAsk>) {
    if said.is_some() {
        ANSWER.set(said);
    }
}

// The left button went down or came up at the place `lparam` holds. The windows above are read
// first, so codeview.rs judges the click on a read made at it.
fn click(window: HWND, lparam: LPARAM, down: bool) {
    read_above(window);
    let (x, y) = point_of(lparam);
    let said = UP.with(|up| {
        let mut up = up.borrow_mut();
        let up = up.as_mut().filter(|up| up.window == window)?;
        let on = up.frame.button_at(x, y);
        let now = Instant::now();
        if down {
            up.ask.down(on, now);
            None
        } else {
            up.ask.up(on, now)
        }
    });
    answer(said);
}

// The pointer moved over the window, to the place `lparam` holds; `wparam` says whether the left
// button is down. codeview.rs decides whether a press is forgotten.
fn moved(window: HWND, wparam: WPARAM, lparam: LPARAM) {
    let (x, y) = point_of(lparam);
    UP.with(|up| {
        if let Some(up) = up.borrow_mut().as_mut().filter(|up| up.window == window) {
            let on = up.frame.button_at(x, y);
            up.ask.moved(on, wparam.0 & codeview::LEFT_DOWN != 0);
        }
    });
}

// A mouse message's place in the window, from its `lparam`.
fn point_of(lparam: LPARAM) -> (i32, i32) {
    ((lparam.0 & 0xffff) as u16 as i16 as i32, ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32)
}

// What the window shows that a look can change: the seconds left, which buttons are live, the line
// about a window in the way.
fn look(ask: &Ask, now: Instant) -> codeview::View {
    ask.view(now)
}

// The timer: the windows above are read, the question's time looked at, and what changed is drawn
// again.
fn tick(window: HWND) {
    read_above(window);
    let (due, changed) = UP.with(|up| {
        let mut up = up.borrow_mut();
        let Some(up) = up.as_mut().filter(|up| up.window == window) else { return (None, false) };
        let now = Instant::now();
        let due = up.ask.due(now);
        let looked = look(&up.ask, now);
        let changed = looked != up.looked;
        up.looked = looked;
        (due, changed)
    });
    answer(due);
    if changed {
        // SAFETY: the window is this thread's own; the whole of it is drawn again.
        let _ = unsafe { InvalidateRect(Some(window), None, true) };
    }
}

// The window moved to a screen of another dpi: its frame at that dpi, in the place Windows gives.
fn dpi_changed(window: HWND, wparam: WPARAM, lparam: LPARAM) {
    let dpi = (wparam.0 & 0xffff) as u32;
    UP.with(|up| {
        if let Some(up) = up.borrow_mut().as_mut().filter(|up| up.window == window) {
            up.frame = Frame::at(&up.ask.question(), dpi);
        }
    });
    // SAFETY: Windows gives the place as a rectangle that lives through this message.
    let given = unsafe { *(lparam.0 as *const RECT) };
    // SAFETY: the window is this thread's own; not activated, its place on top kept.
    unsafe {
        let _ = SetWindowPos(window, None, given.left, given.top, given.right - given.left, given.bottom - given.top, SWP_NOACTIVATE | SWP_NOZORDER);
        let _ = InvalidateRect(Some(window), None, true);
    }
}

// Draws the window as codeview.rs says it is now. The first paint starts the dead time.
fn paint(window: HWND) {
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: the window is this thread's own; `paint` is ours to fill.
    let dc = unsafe { BeginPaint(window, &mut paint) };
    let shown = UP.with(|up| {
        let mut up = up.borrow_mut();
        let up = up.as_mut().filter(|up| up.window == window)?;
        let now = Instant::now();
        up.ask.painted(now);
        Some((up.ask.view(now), up.frame.clone()))
    });
    if let Some((view, frame)) = shown {
        draw(dc, &view, &frame);
    }
    // SAFETY: ends the paint begun above.
    let _ = unsafe { EndPaint(window, &paint) };
}

fn draw(dc: HDC, view: &codeview::View, frame: &Frame) {
    // SAFETY: the device context is the paint's own.
    unsafe { SetBkMode(dc, TRANSPARENT) };
    for (part, rect) in &frame.parts {
        let format = match part {
            Part::Code => DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            Part::Closes | Part::Way => DT_LEFT | DT_SINGLELINE | DT_VCENTER,
            _ => DT_LEFT | DT_WORDBREAK,
        };
        text(dc, &part.text(view), *rect, part.style(), frame, COLOR_WINDOWTEXT, format);
    }
    for &(button, rect) in &frame.buttons {
        let on = view.on(button);
        let mut outer = RECT { left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom };
        let state = if on { DFCS_BUTTONPUSH } else { DFCS_BUTTONPUSH | DFCS_INACTIVE };
        // SAFETY: the device context is the paint's own; `outer` is ours.
        let _ = unsafe { DrawFrameControl(dc, &mut outer, DFC_BUTTON, state) };
        let colour = if on { COLOR_BTNTEXT } else { COLOR_GRAYTEXT };
        text(dc, codeview::label(&view.question, button), rect, Style::Plain, frame, colour, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
    }
}

// Draws one text in its rectangle, in its own font and colour.
fn text(dc: HDC, words: &str, rect: codeview::Rect, style: Style, frame: &Frame, colour: SYS_COLOR_INDEX, format: DRAW_TEXT_FORMAT) {
    // No words, no call: codeview.rs says why.
    let Some(mut wide) = codeview::wide(words) else { return };
    let mut font = LOGFONTW {
        lfHeight: -frame.font_px(style),
        lfWeight: if style == Style::Plain { FW_NORMAL.0 as i32 } else { FW_BOLD.0 as i32 },
        lfCharSet: DEFAULT_CHARSET,
        lfQuality: CLEARTYPE_QUALITY,
        ..Default::default()
    };
    for (at, unit) in FACE.encode_utf16().enumerate() {
        font.lfFaceName[at] = unit;
    }
    let mut place = RECT { left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom };
    // SAFETY: `font` is whole; the device context is the paint's own; the font made here is put
    // back and deleted before the call ends; `wide` and `place` are ours, and `wide` is not empty.
    unsafe {
        let made: HFONT = CreateFontIndirectW(&font);
        let before = (!made.is_invalid()).then(|| SelectObject(dc, made.into()));
        SetTextColor(dc, COLORREF(GetSysColor(colour)));
        DrawTextW(dc, &mut wide, &mut place, format | DT_NOPREFIX);
        if let Some(before) = before {
            SelectObject(dc, before);
            let _ = DeleteObject(made.into());
        }
    }
}
