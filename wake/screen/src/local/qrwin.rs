#![cfg(feature = "inject")]
// The pairing window: the pairing program's one window, which shows the new pairing's QR code for
// 120 s (full access, build step 2, Part K; its plan's reading 21). It takes the place of RigWake
// Setup's pairing window.
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it. So it decides nothing: pairmode.rs, which the tests read, says where each part sits, its
// words, the picture's pixels and the time left; codeview.rs says how Windows is asked to hide it.
// This file makes the calls, on the program's one thread, which owns its one window.
//
// The window is made unseen, hidden from capture (left out of it, else shown black in it), then
// sized and placed. If any of that fails, it is destroyed unseen and nothing is made: the program
// ends with 4. Only once the pairing is written is it shown, on top, without taking the keyboard.
// It has no button: its close box, or the end of its time, closes it, and its closing ends the
// program. It shows the squares, the words and the time left; no text in it holds the key.

use std::cell::RefCell;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WIN32_ERROR, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, CLEARTYPE_QUALITY, COLOR_WINDOW, COLOR_WINDOWTEXT, CreateFontIndirectW,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, FW_NORMAL, GetSysColor, HBRUSH, HDC, HFONT, InvalidateRect, LOGFONTW,
    PAINTSTRUCT, SelectObject, SetBkMode, SetDIBitsToDevice, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetSystemMetrics, IDC_ARROW, KillTimer,
    LoadCursorW, MA_NOACTIVATE, MSG, PostQuitMessage, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOZORDER, SetTimer, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, WINDOW_DISPLAY_AFFINITY,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_DESTROY, WM_DPICHANGED, WM_MOUSEACTIVATE, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_CAPTION,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU,
};
use windows::core::{PCWSTR, w};

use crate::bond::Hidden;
use crate::codeview::{self, Rect};
use crate::pairmode::{self, Frame, Pixels};
use crate::qr::Code;

const CLASS: PCWSTR = w!("RigWakeScreenPair");
const TIMER: usize = 1;
const TIMER_MS: u32 = pairmode::LOOK_EVERY.as_millis() as u32;
// Always on top, never activated, out of the taskbar and the task switcher; a title bar with only
// the close box.
const EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0);
const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_POPUP.0 | WS_CAPTION.0 | WS_SYSMENU.0);
const FACE: &str = "Segoe UI";

// The window, made and hidden, not shown yet.
pub struct Window {
    window: HWND,
    _hidden: Hidden,
}

// The window that is up: its handle, its parts, its code and picture (wiped when they go), when its
// time ends, and the seconds it showed last.
struct Up {
    window: HWND,
    frame: Frame,
    code: Code,
    pixels: Pixels,
    until: Instant,
    left_s: u64,
}

thread_local! {
    static UP: RefCell<Option<Up>> = const { RefCell::new(None) };
}

// Makes the window unseen, hides it from capture, and sizes and places it for a code of `size`
// squares a side. None when any step failed: the window is then destroyed unseen.
pub fn make(size: usize) -> Option<Window> {
    let instance = make_class()?;
    let title: Vec<u16> = pairmode::TITLE.encode_utf16().chain([0]).collect();
    // SAFETY: the class is registered, its name is a constant text and `title` ends in a zero and
    // lives through the call. Not visible: no WS_VISIBLE.
    let window = unsafe { CreateWindowExW(EX_STYLE, CLASS, PCWSTR(title.as_ptr()), STYLE, 0, 0, 1, 1, None, None, Some(instance), None) }.ok()?;
    // SAFETY: the window is this thread's own and top-level; the numbers are Windows' own.
    let hidden = codeview::hide(|affinity| unsafe { SetWindowDisplayAffinity(window, WINDOW_DISPLAY_AFFINITY(affinity.number())) }.is_ok());
    let Some(hidden) = hidden else {
        destroy(window);
        return None;
    };
    // SAFETY: the window is this thread's own.
    let frame = pairmode::frame(size, unsafe { GetDpiForWindow(window) });
    if place(window, &frame).is_none() {
        destroy(window);
        return None;
    }
    Some(Window { window, _hidden: hidden })
}

// Shows `code` in the window until its close box or the end of `shown_for`. The window, its code
// and its picture go when it ends.
pub fn show(window: Window, code: Code, shown_for: Duration) {
    let window = window.window;
    // SAFETY: the window is this thread's own.
    let frame = pairmode::frame(code.size(), unsafe { GetDpiForWindow(window) });
    let _ = place(window, &frame);
    let pixels = pairmode::pixels(&code, frame.square as usize);
    let until = Instant::now() + shown_for;
    let left_s = pairmode::left_s(shown_for);
    UP.with(|up| *up.borrow_mut() = Some(Up { window, frame, code, pixels, until, left_s }));
    // SAFETY: the window is this thread's own. It is shown without being activated.
    unsafe {
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        let _ = SetTimer(Some(window), TIMER, TIMER_MS, None);
    }
    run_messages();
    UP.with(|up| up.borrow_mut().take());
    // SAFETY: the window is this thread's own; one already destroyed makes the calls fail.
    unsafe {
        let _ = KillTimer(Some(window), TIMER);
    }
    destroy(window);
}

// The thread's messages until the window is destroyed.
fn run_messages() {
    let mut message = MSG::default();
    loop {
        // SAFETY: `message` is ours to fill. No window filter: this thread has its one window only.
        let got = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if got.0 == 0 || got.0 == -1 {
            return;
        }
        // SAFETY: `message` was just filled by GetMessageW.
        unsafe { DispatchMessageW(&message) };
    }
}

// Registers the window's class, and gives this program's module.
fn make_class() -> Option<HINSTANCE> {
    // SAFETY: with no name the call gives this program's own module; nothing to free.
    let instance: HINSTANCE = unsafe { GetModuleHandleW(PCWSTR::null()) }.ok()?.into();
    // SAFETY: a system cursor, by its constant; nothing to free.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(pair_proc),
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
    // SAFETY: the window is this thread's own. Not activated, its place on top kept.
    unsafe { SetWindowPos(window, None, x, y, width, height, SWP_NOACTIVATE | SWP_NOZORDER) }.ok()
}

fn destroy(window: HWND) {
    // SAFETY: the window is this thread's own; one already destroyed makes the call fail.
    let _ = unsafe { DestroyWindow(window) };
}

// The window's procedure. Its close box is Windows' own: it destroys the window.
extern "system" fn pair_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        // A click never activates it, so it never takes the keyboard.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_PAINT => {
            paint(window);
            return LRESULT(0);
        }
        WM_TIMER => {
            tick(window);
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            dpi_changed(window, wparam, lparam);
            return LRESULT(0);
        }
        // The window went: the program's messages end.
        WM_DESTROY => {
            // SAFETY: ends this thread's messages.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: the arguments are the ones Windows gave this call.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

// The timer: the time left looked at. At its end the window goes; a new second is drawn.
fn tick(window: HWND) {
    let (ended, changed) = UP.with(|up| {
        let mut up = up.borrow_mut();
        let Some(up) = up.as_mut().filter(|up| up.window == window) else { return (false, false) };
        let left_s = pairmode::left_s(up.until.saturating_duration_since(Instant::now()));
        let changed = left_s != up.left_s;
        up.left_s = left_s;
        (left_s == 0, changed)
    });
    if ended {
        destroy(window);
    } else if changed {
        // SAFETY: the window is this thread's own; the whole of it is drawn again.
        let _ = unsafe { InvalidateRect(Some(window), None, true) };
    }
}

// The window moved to a screen of another dpi: its frame and picture at that dpi, in the place
// Windows gives.
fn dpi_changed(window: HWND, wparam: WPARAM, lparam: LPARAM) {
    let dpi = (wparam.0 & 0xffff) as u32;
    UP.with(|up| {
        if let Some(up) = up.borrow_mut().as_mut().filter(|up| up.window == window) {
            up.frame = pairmode::frame(up.code.size(), dpi);
            up.pixels = pairmode::pixels(&up.code, up.frame.square as usize);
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

// Draws the words, the code and the time left.
fn paint(window: HWND) {
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: the window is this thread's own; `paint` is ours to fill.
    let dc = unsafe { BeginPaint(window, &mut paint) };
    UP.with(|up| {
        if let Some(up) = up.borrow().as_ref().filter(|up| up.window == window) {
            // SAFETY: the device context is the paint's own.
            unsafe { SetBkMode(dc, TRANSPARENT) };
            text(dc, pairmode::WORDS, up.frame.words, up.frame.font_px, DT_LEFT | DT_WORDBREAK);
            picture(dc, &up.pixels, up.frame.code);
            text(dc, &pairmode::closes_in(up.left_s), up.frame.countdown, up.frame.font_px, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
        }
    });
    // SAFETY: ends the paint begun above.
    let _ = unsafe { EndPaint(window, &paint) };
}

// Puts the picture's pixels on the window at the code's place: rows from the top, 4 bytes a pixel.
fn picture(dc: HDC, pixels: &Pixels, at: Rect) {
    let side = pixels.side as i32;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side,
            // Above zero would be rows from the bottom.
            biHeight: -side,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the device context is the paint's own; `pixels` holds side by side pixels of 4 bytes,
    // as `info` says, and both live through the call.
    unsafe {
        SetDIBitsToDevice(dc, at.left, at.top, side as u32, side as u32, 0, 0, 0, side as u32, pixels.bytes.as_ptr().cast(), &info, DIB_RGB_COLORS);
    }
}

// Draws one text in its rectangle, in the window's font and colour.
fn text(dc: HDC, words: &str, rect: Rect, font_px: i32, format: DRAW_TEXT_FORMAT) {
    // No words, no call: codeview.rs says why.
    let Some(mut wide) = codeview::wide(words) else { return };
    let mut font = LOGFONTW {
        lfHeight: -font_px,
        lfWeight: FW_NORMAL.0 as i32,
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
        SetTextColor(dc, COLORREF(GetSysColor(COLOR_WINDOWTEXT)));
        DrawTextW(dc, &mut wide, &mut place, format | DT_NOPREFIX);
        if let Some(before) = before {
            SelectObject(dc, before);
            let _ = DeleteObject(made.into());
        }
    }
}
