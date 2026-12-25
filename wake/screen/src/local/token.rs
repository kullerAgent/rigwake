#![cfg(feature = "inject")]
// The service's tokens: its own token opened and copied as a primary token, the session at the
// PC's screen set in the copy, and that session read from Windows. Design: "The service" (a copy
// of its own token with the console session set) in
// docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md; its build step 2 plan,
// Part G.
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it. Each call is one short function that decides nothing and gives Windows' error number
// back as it came; service.rs at the crate's top decides. The service opens no other program's
// token and switches no right on. Part J adds the reads of the owner's token for the ask: its
// elevation type, and its linked token, the administrator half; app.rs decides.
//
// Part H adds the core's reads: its own token opened to read only, the account id in a token as
// Windows' text form, and the token of the user signed in at a session. The id goes into no log
// line: app.rs compares it in pure code and logs only the words.

use core::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, SetTokenInformation, TOKEN_ACCESS_MASK, TOKEN_ADJUST_DEFAULT,
    TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_ELEVATION_TYPE, TOKEN_LINKED_TOKEN, TOKEN_QUERY, TOKEN_USER,
    TokenElevationType, TokenLinkedToken, TokenPrimary, TokenSessionId, TokenUser,
};
use windows::Win32::System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::PWSTR;

use crate::service::win32_number;

// A token handle, closed when it goes.
pub struct Token(HANDLE);

impl Drop for Token {
    fn drop(&mut self) {
        // SAFETY: the handle was given to this file and is closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Token {
    // The handle, for the start. It stays this token's.
    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

fn number(error: windows::core::Error) -> u32 {
    win32_number(error.code().0)
}

// The service's own token, with the rights to read it and copy it.
pub fn own() -> Result<Token, u32> {
    let mut token = HANDLE::default();
    // SAFETY: the process handle is the pseudo handle of this process, which needs no closing;
    // `token` is a live HANDLE the call writes once, and the guard closes it.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token) }.map_err(number)?;
    Ok(Token(token))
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

// Windows' answer for the session at the PC's screen: 0xFFFFFFFF when there is none just now.
pub fn console() -> u32 {
    // SAFETY: takes nothing and only reads.
    unsafe { WTSGetActiveConsoleSessionId() }
}

// A copy of a token as a primary token, with the rights to start a program with it and to set
// its session.
pub fn copy_primary(token: &Token) -> Result<Token, u32> {
    let access: TOKEN_ACCESS_MASK =
        TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT | TOKEN_ADJUST_SESSIONID;
    let mut copy = HANDLE::default();
    // SAFETY: the token is alive; no security attributes; `copy` is a live HANDLE the call writes
    // once, and the guard closes it.
    unsafe { DuplicateTokenEx(token.0, access, None, SecurityImpersonation, TokenPrimary, &mut copy) }.map_err(number)?;
    Ok(Token(copy))
}

// Sets the session in a token.
pub fn set_session(token: &Token, session: u32) -> Result<(), u32> {
    let bytes = u32::try_from(size_of::<u32>()).map_err(|_| 0u32)?;
    // SAFETY: the token is alive; `session` lives through the call, and `bytes` is its size.
    unsafe { SetTokenInformation(token.0, TokenSessionId, (&raw const session).cast::<c_void>(), bytes) }.map_err(number)
}

// This program's own token, with the right to read it and no other.
pub fn own_to_read() -> Result<Token, u32> {
    let mut token = HANDLE::default();
    // SAFETY: the process handle is the pseudo handle of this process, which needs no closing;
    // `token` is a live HANDLE the call writes once, and the guard closes it.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(number)?;
    Ok(Token(token))
}

// The account id in a token, as Windows' text form. None when it can't be read.
pub fn account_text(token: &Token) -> Option<String> {
    // A TOKEN_USER and the id after it: an id is at most 68 bytes.
    let mut buffer = [0u64; 16];
    let bytes = u32::try_from(size_of_val(&buffer)).ok()?;
    let mut needed = 0u32;
    // SAFETY: `buffer` lives through the call, is aligned for a TOKEN_USER and `bytes` is its size;
    // `needed` is a live u32.
    unsafe { GetTokenInformation(token.0, TokenUser, Some(buffer.as_mut_ptr().cast()), bytes, &mut needed) }.ok()?;
    // SAFETY: the call filled the buffer with a TOKEN_USER whose id points inside it.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    let mut text = PWSTR::null();
    // SAFETY: the id is the one Windows just wrote, alive in `buffer`. Windows allocates the text,
    // freed below.
    unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) }.ok()?;
    // SAFETY: Windows gave a whole string that ends in a zero.
    let read = unsafe { text.to_string() }.ok();
    // SAFETY: the text is Windows' own, given above, and is not used after this.
    unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
    read
}

// The token of the user signed in at `session`, for the core to read the account from and for
// Part I to start the face with. Err: Windows' number, as when nobody is signed in there.
pub fn user_at(session: u32) -> Result<Token, u32> {
    let mut token = HANDLE::default();
    // SAFETY: `token` is a live HANDLE the call writes once, and the guard closes it.
    unsafe { WTSQueryUserToken(session, &mut token) }.map_err(number)?;
    Ok(Token(token))
}

// Part J: a token's elevation type, Windows' number (1 no other half, 2 the administrator half,
// 3 the limited half). None when it can't be read.
pub fn elevation_type(token: &Token) -> Option<i32> {
    let mut kind = TOKEN_ELEVATION_TYPE::default();
    let bytes = u32::try_from(size_of::<TOKEN_ELEVATION_TYPE>()).ok()?;
    let mut needed = 0u32;
    // SAFETY: `kind` lives through the call and `bytes` is its size; `needed` is a live u32.
    unsafe { GetTokenInformation(token.0, TokenElevationType, Some((&raw mut kind).cast()), bytes, &mut needed) }.ok()?;
    Some(kind.0)
}

// Part J: a limited token's administrator half, for the ask's start only. Read as the system, it
// comes as a primary token. Err: Windows' number.
pub fn linked(token: &Token) -> Result<Token, u32> {
    let mut linked = TOKEN_LINKED_TOKEN::default();
    let bytes = u32::try_from(size_of::<TOKEN_LINKED_TOKEN>()).map_err(|_| 0u32)?;
    let mut needed = 0u32;
    // SAFETY: `linked` lives through the call and `bytes` is its size; `needed` is a live u32.
    // Windows writes a new handle into it, which the guard closes.
    unsafe { GetTokenInformation(token.0, TokenLinkedToken, Some((&raw mut linked).cast()), bytes, &mut needed) }.map_err(number)?;
    Ok(Token(linked.LinkedToken))
}
