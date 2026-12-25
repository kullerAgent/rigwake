#![cfg(feature = "inject")]
// The wake event: made by the core in its session with the list app.rs gives, waited on by the
// core's wake thread, and set by `--wake`, which the Start menu runs as the user. It carries no
// data and does one thing: undo the sleep. Design: "The pipe" (the `wake` event) in
// docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md; its build step 2 plan,
// reading 2 and Part H.
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it. Each call is one short function that decides nothing: app.rs makes the list, says what
// an event already there means, and turns each set into the wake. The event is the only object
// here, and its name is in this file alone.

use core::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0, WIN32_ERROR};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Threading::{CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject};
use windows::core::{HSTRING, PCWSTR, w};

use crate::service::win32_number;

// The event's name, in the session's own space.
const NAME: PCWSTR = w!("Local\\RigWakeScreenWake");

// The event, by its handle's number, so the wake thread can hold it. Closed when it goes.
pub struct WakeEvent(isize);

impl Drop for WakeEvent {
    fn drop(&mut self) {
        // SAFETY: the handle was given to this file and is closed only here.
        let _ = unsafe { CloseHandle(self.handle()) };
    }
}

impl WakeEvent {
    fn handle(&self) -> HANDLE {
        HANDLE(self.0 as *mut c_void)
    }

    // Waits until the event is set. False when the wait failed.
    pub fn wait(&self) -> bool {
        // SAFETY: the handle is open for as long as `self` lives.
        unsafe { WaitForSingleObject(self.handle(), INFINITE) == WAIT_OBJECT_0 }
    }
}

// Makes the event, with no one woken at first and each set waking one wait, with `list` as its
// owner and list. The event, and whether one of the name was there already. Err: Windows' number.
pub fn make(list: &str) -> Result<(WakeEvent, bool), u32> {
    let text = HSTRING::from(list);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `text` ends in a zero and lives through the call. Windows allocates the descriptor,
    // freed below.
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&text, SDDL_REVISION_1, &mut descriptor, None) }
        .map_err(|error| win32_number(error.code().0))?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0),
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: `attributes` and the descriptor in it live through the call; the name is a constant.
    let made = unsafe { CreateEventW(Some(&raw const attributes), false, false, NAME) };
    // The call's own answer, read before anything else can change it.
    let there = WIN32_ERROR::from_thread() == ERROR_ALREADY_EXISTS;
    // SAFETY: the descriptor is Windows' own, given above, and is not used after this.
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    let handle = made.map_err(|error| win32_number(error.code().0))?;
    Ok((WakeEvent(handle.0 as isize), there))
}

// Opens the event by its name with the right to set it, and sets it. Err: Windows' number, as when
// no core made it.
pub fn set() -> Result<(), u32> {
    // SAFETY: the name is a constant; the handle it gives is closed below.
    let handle = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, NAME) }.map_err(|error| win32_number(error.code().0))?;
    // SAFETY: the handle was opened just above with the right to set it.
    let set = unsafe { SetEvent(handle) }.map_err(|error| win32_number(error.code().0));
    // SAFETY: opened above and closed only here.
    let _ = unsafe { CloseHandle(handle) };
    set
}
