#![cfg(feature = "inject")]
// The Timer's two calls to Windows: put the PC to sleep now, and wake it at a set time. Design:
// "How it works" and rules 3, 4 and 12 in
// docs/superpowers/specs/2026-12-23-rigwake-timer-design.md.
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it, and the owner's checks are its only test. It decides nothing: timer.rs says when, and
// has a stand-in for both in every other build. wake/tools/timer-proof made the same calls once.

use core::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, HANDLE, SetLastError, WAIT_OBJECT_0, WIN32_ERROR};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, TIMER_ALL_ACCESS, WaitForSingleObject};
use windows::core::PCWSTR;

use crate::service::win32_number;
use crate::timer::{answer, windows_time};

// Puts the PC to sleep: no hibernate, nothing forced, and wake events left on, so the wake timer
// still wakes it. It may come back only after the wake. Err: Windows' number, when it said no. No
// right is switched on for it.
pub fn sleep_pc() -> Result<(), u32> {
    // SAFETY: the call takes three plain values and no pointer. The number is cleared first, so what
    // is read after a no is this call's own.
    let (slept, err) = unsafe {
        SetLastError(WIN32_ERROR(0));
        (SetSuspendState(0, 0, 0) != 0, GetLastError())
    };
    answer(slept, err.0)
}

// The one wake timer, by its handle's number, while it is set.
#[derive(Default)]
pub struct WakeTimer(Option<Held>);

struct Held(isize);

impl Held {
    fn handle(&self) -> HANDLE {
        HANDLE(self.0 as *mut c_void)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: the handle was made in `set` and is closed only here. With it goes the timer.
        let _ = unsafe { CloseHandle(self.handle()) };
    }
}

impl WakeTimer {
    // Has Windows wake the PC at `at` (unix seconds), in place of any time before; None takes the
    // timer back. Err: Windows' number. A PC that can't wake by a timer says so after a yes. The new
    // timer stands before the old one goes, so no moment is without one, and one that can't be made
    // leaves the old.
    pub fn set(&mut self, at: Option<u64>) -> Result<(), u32> {
        let Some(at) = at else {
            self.0 = None;
            return Ok(());
        };
        let due = windows_time(at).ok_or(ERROR_INVALID_PARAMETER.0)?;
        // SAFETY: no attributes and no name are given, so no pointer is read.
        let made = unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), 0, TIMER_ALL_ACCESS.0) };
        let held = Held(made.map_err(|error| win32_number(error.code().0))?.0 as isize);
        // SAFETY: the handle is a live timer, `due` lives through the call, and no routine is given.
        // The number is cleared first, so what is read after a yes is this call's own.
        let (set, err) = unsafe {
            SetLastError(WIN32_ERROR(0));
            (SetWaitableTimer(held.handle(), &due, 0, None, None, true), GetLastError())
        };
        set.map_err(|error| win32_number(error.code().0))?;
        self.0 = Some(held);
        if err.0 == 0 { Ok(()) } else { Err(err.0) }
    }

    // Whether it came due since it was set or last asked. It never waits.
    pub fn rang(&mut self, _now: u64) -> bool {
        // SAFETY: the handle is open for as long as it is held.
        self.0.as_ref().is_some_and(|held| unsafe { WaitForSingleObject(held.handle(), 0) == WAIT_OBJECT_0 })
    }
}
