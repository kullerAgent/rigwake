// Proof S's Windows calls: one short function for each, deciding nothing. Each gives Windows'
// answer back as it came (an error as its HRESULT), and main.rs decides what to do with it.
// This is the only file of the proof that names its service, token, desktop and stop key calls,
// and the one start of a program: the fence holds them here.
// Plan: docs/superpowers/plans/2026-12-19-rigwake-screen-full-access-proof-s.md, "What the
// program does". Calls were read about on Microsoft's own pages only.

use core::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, IsWellKnownSid, SecurityImpersonation, SetTokenInformation, TOKEN_ACCESS_MASK,
    TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY, TOKEN_USER,
    TokenPrimary, TokenSessionId, TokenUser, WinLocalSystemSid,
};
use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows::Win32::System::Services::{
    LPHANDLER_FUNCTION_EX, LPSERVICE_MAIN_FUNCTIONW, RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_STOP, SERVICE_RUNNING,
    SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    SetServiceStatus, StartServiceCtrlDispatcherW,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, GetUserObjectInformationW, HDESK, OpenDesktopW,
    OpenInputDesktop, SetThreadDesktop, UOI_NAME,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, PROCESS_INFORMATION,
    STARTUPINFOW, WaitForSingleObject,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY};
use windows::core::{PCWSTR, PWSTR, w};

use crate::lines::Desk;

// Windows' answer to a call that failed, as its HRESULT.
pub type Done<T> = Result<T, i32>;

fn code(error: windows::core::Error) -> i32 {
    error.code().0
}

// The service's name for Windows. A service of its own process may give any name; this is the one
// it is made with.
const SERVICE_NAME: PCWSTR = w!("RigWakeScreenProof");

// The desktop each child is started on: the PC's own screen.
const CHILD_DESKTOP: PCWSTR = w!("winsta0\\default");

// The secure desktop, by its name.
const SECURE_DESKTOP: PCWSTR = w!("Winlogon");

// ---- Tokens ----

// A token handle, closed when it goes.
pub struct Token(HANDLE);

impl Drop for Token {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by this file and is closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

// The service's own token, with the rights to read it and copy it.
pub fn own_token() -> Done<Token> {
    open_own(TOKEN_QUERY | TOKEN_DUPLICATE)
}

// The probe's own token, only to read it.
pub fn own_token_to_read() -> Done<Token> {
    open_own(TOKEN_QUERY)
}

fn open_own(access: TOKEN_ACCESS_MASK) -> Done<Token> {
    let mut token = HANDLE::default();
    // SAFETY: the process handle is the pseudo handle of this process, which needs no closing;
    // `token` is a live HANDLE the call writes once, and the guard closes it.
    unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) }.map_err(code)?;
    Ok(Token(token))
}

// Whether a token's account is the system's. None when it can't be read.
pub fn is_system(token: &Token) -> Option<bool> {
    // Room for the account and its SID, aligned for the pointer in it.
    let mut buffer = [0u64; 16];
    let bytes = u32::try_from(size_of_val(&buffer)).ok()?;
    let mut needed = 0u32;
    // SAFETY: `buffer` lives through the call and `bytes` is its size; `needed` is a live u32.
    unsafe { GetTokenInformation(token.0, TokenUser, Some(buffer.as_mut_ptr().cast()), bytes, &mut needed) }.ok()?;
    // SAFETY: the call wrote a TOKEN_USER at the start of the buffer, which is aligned for it.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    // SAFETY: the SID points into `buffer`, which is still alive; the call only reads it.
    Some(unsafe { IsWellKnownSid(user.User.Sid, WinLocalSystemSid) }.as_bool())
}

// A token's session. None when it can't be read.
pub fn session_of(token: &Token) -> Option<u32> {
    let mut session = 0u32;
    let bytes = u32::try_from(size_of::<u32>()).ok()?;
    let mut needed = 0u32;
    // SAFETY: `session` lives through the call and `bytes` is its size; `needed` is a live u32.
    unsafe { GetTokenInformation(token.0, TokenSessionId, Some((&raw mut session).cast()), bytes, &mut needed) }.ok()?;
    Some(session)
}

// The session at the PC's screen. 0xFFFFFFFF when there is none just now.
pub fn console_session() -> u32 {
    // SAFETY: takes nothing and only reads.
    unsafe { WTSGetActiveConsoleSessionId() }
}

// A copy of a token as a primary token, with the rights to start a program with it and to set its
// session.
pub fn copy_primary(token: &Token) -> Done<Token> {
    let access: TOKEN_ACCESS_MASK =
        TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT | TOKEN_ADJUST_SESSIONID;
    let mut copy = HANDLE::default();
    // SAFETY: the token is alive; no security attributes; `copy` is a live HANDLE the call writes
    // once, and the guard closes it.
    unsafe { DuplicateTokenEx(token.0, access, None, SecurityImpersonation, TokenPrimary, &mut copy) }.map_err(code)?;
    Ok(Token(copy))
}

// Sets the session in a token.
pub fn set_session(token: &Token, session: u32) -> Done<()> {
    let bytes = u32::try_from(size_of::<u32>()).map_err(|_| 0)?;
    // SAFETY: the token is alive; `session` lives through the call, and `bytes` is its size.
    unsafe { SetTokenInformation(token.0, TokenSessionId, (&raw const session).cast::<c_void>(), bytes) }.map_err(code)
}

// ---- Programs ----

// A started program's handle, closed when it goes.
pub struct Process(HANDLE);

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the handle was given by the start below and is closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

// Starts a program with a token: on the PC's own desktop, no window, no handle passed on, no
// environment block of its own (so the service's own), and `folder` as its current folder.
// `program` and `folder` end with a 0; so does `line`, which Windows may change in place.
// Microsoft's page for the call says it switches on the rights it needs for its own length, so
// nothing here switches a right on.
pub fn start_with(token: &Token, program: &[u16], line: &mut [u16], folder: &[u16]) -> Done<Process> {
    let startup = STARTUPINFOW {
        cb: u32::try_from(size_of::<STARTUPINFOW>()).map_err(|_| 0)?,
        lpDesktop: PWSTR(CHILD_DESKTOP.0.cast_mut()),
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: the token is alive; `program`, `line` and `folder` end with a 0 and live through the
    // call, and only `line` may be written; the desktop's name is only read; `startup` and `info`
    // live through the call, which writes only `info`. Its two handles are closed: the thread's
    // just below, the program's by the guard.
    unsafe {
        CreateProcessAsUserW(
            Some(token.0),
            PCWSTR(program.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW,
            None,
            PCWSTR(folder.as_ptr()),
            &raw const startup,
            &raw mut info,
        )
    }
    .map_err(code)?;
    // SAFETY: the thread's handle was just given and is closed only here.
    let _ = unsafe { CloseHandle(info.hThread) };
    Ok(Process(info.hProcess))
}

// Waits for a program to end, at most `ms`. True when it ended.
pub fn wait_for(process: &Process, ms: u32) -> bool {
    // SAFETY: the handle is alive; the call only waits.
    let ended = unsafe { WaitForSingleObject(process.0, ms) };
    ended == WAIT_OBJECT_0
}

// A program's exit code: 259 while it still runs. None when it can't be read.
pub fn exit_code(process: &Process) -> Option<u32> {
    let mut exit = 0u32;
    // SAFETY: the handle is alive; `exit` is a live u32 the call writes once.
    unsafe { GetExitCodeProcess(process.0, &mut exit) }.ok()?;
    Some(exit)
}

// ---- The service ----

// Hands this thread to Windows' service dispatcher, which calls `main` on a thread of its own and
// returns when the service has stopped.
pub fn run_service(main: LPSERVICE_MAIN_FUNCTIONW) -> Done<()> {
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(SERVICE_NAME.0.cast_mut()), lpServiceProc: main },
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR::null(), lpServiceProc: None },
    ];
    // SAFETY: the table ends with an empty entry and lives through the call; the name is only read.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.map_err(code)
}

// The handle the service reports its state with.
#[derive(Clone, Copy)]
pub struct Status(SERVICE_STATUS_HANDLE);

// Gives Windows the function that takes its controls (a stop).
pub fn take_controls(handler: LPHANDLER_FUNCTION_EX) -> Done<Status> {
    // SAFETY: the name is only read; no context is passed. The handle needs no closing.
    let status = unsafe { RegisterServiceCtrlHandlerExW(SERVICE_NAME, handler, None) }.map_err(code)?;
    Ok(Status(status))
}

// Tells Windows the service runs (and takes a stop), or has stopped.
pub fn report(status: Status, running: bool) -> Done<()> {
    let state = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: if running { SERVICE_RUNNING } else { SERVICE_STOPPED },
        dwControlsAccepted: if running { SERVICE_ACCEPT_STOP } else { 0 },
        ..Default::default()
    };
    // SAFETY: the handle came from take_controls; `state` lives through the call, which only reads it.
    unsafe { SetServiceStatus(status.0, &raw const state) }.map_err(code)
}

// ---- Desktops ----

// A desktop handle, closed when it goes. Windows refuses to close the one a thread is on, which
// then stays open until the program ends.
pub struct Desktop(HDESK);

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by this file and is closed only here.
        let _ = unsafe { CloseDesktop(self.0) };
    }
}

// The secure desktop, by its name, with full access, not passed on.
pub fn open_secure_desktop() -> Done<Desktop> {
    // SAFETY: the name is a constant and only read; no flags; the guard closes the handle.
    let desktop = unsafe { OpenDesktopW(SECURE_DESKTOP, DESKTOP_CONTROL_FLAGS(0), false, GENERIC_ALL.0) }.map_err(code)?;
    Ok(Desktop(desktop))
}

// The desktop that takes input now, with full access, not passed on.
pub fn open_input_desktop() -> Done<Desktop> {
    // SAFETY: no flags; the guard closes the handle.
    let desktop =
        unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0)) }.map_err(code)?;
    Ok(Desktop(desktop))
}

// The desktop that takes input now, as one of the five fixed words. It is opened with no right at
// all, used only for its name, and closed again; the name itself never leaves this function. A
// desktop that won't open, or whose name can't be read, is unread.
pub fn input_desktop_word() -> Desk {
    // SAFETY: no flags, no right, not passed on; the guard closes the handle.
    let opened = unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(0)) };
    let Ok(desktop) = opened else { return Desk::Unread };
    let desktop = Desktop(desktop);
    let mut name = [0u16; 256];
    let Ok(bytes) = u32::try_from(size_of_val(&name)) else { return Desk::Unread };
    // SAFETY: the handle is alive; `name` lives through the call, and `bytes` is its size. Only the
    // name is asked for.
    let read = unsafe { GetUserObjectInformationW(HANDLE(desktop.0.0), UOI_NAME, Some(name.as_mut_ptr().cast()), bytes, None) };
    if read.is_err() {
        return Desk::Unread;
    }
    let end = name.iter().position(|&unit| unit == 0).unwrap_or(name.len());
    Desk::of(String::from_utf16(&name[..end]).ok().as_deref())
}

// Moves the calling thread onto a desktop. Windows refuses while the thread has a window or a
// hook on the one it is on.
pub fn move_to(desktop: &Desktop) -> Done<()> {
    // SAFETY: the handle is alive, and the caller keeps it while the thread is there.
    unsafe { SetThreadDesktop(desktop.0) }.map_err(code)
}

// ---- The stop keys ----

// Registers one form of the stop key for the calling thread, with no window: Windows puts each
// press in this thread's own messages.
pub fn register_form(id: i32, modifiers: u32, key: u32) -> Done<()> {
    // SAFETY: no window; plain numbers.
    unsafe { RegisterHotKey(None, id, HOT_KEY_MODIFIERS(modifiers), key) }.map_err(code)
}

// Gives one form back. Only the thread that registered it can.
pub fn unregister_form(id: i32) -> Done<()> {
    // SAFETY: no window; a plain number.
    unsafe { UnregisterHotKey(None, id) }.map_err(code)
}

// Takes the next stop key press from the calling thread's own messages, without waiting: the
// form's id, or None when there is none.
pub fn next_press() -> Option<usize> {
    let mut message = MSG::default();
    // SAFETY: `message` lives through the call, which writes only it; no window, so only this
    // thread's own messages, and of them only the stop key's.
    let got = unsafe { PeekMessageW(&raw mut message, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE) }.as_bool();
    got.then_some(message.wParam.0)
}
