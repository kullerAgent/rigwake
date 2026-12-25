#![cfg(feature = "inject")]
// The job each core runs in: made with no name, so no other program can open it by one, and set
// so that Windows ends everything in it when its last handle closes. The service keeps the one
// handle, so a core never outlives the service, and nothing a core started outlives the core.
// Design: "The service" (the job, ended when the service's handle closes) in
// docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md; its build step 2 plan,
// Part G.
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it. Each call is one short function that decides nothing. The core is put in the job as it
// starts, named in the start's attribute list (startas.rs), so it never runs outside it.

use core::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_LIMIT_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::core::PCWSTR;

use crate::service::win32_number;

// A job, and the service's one handle to it. Closing it ends everything in the job.
pub struct Job(HANDLE);

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle was given to this file and is closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Job {
    // The handle, for the start's attribute list. It stays this job's.
    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

fn number(error: windows::core::Error) -> u32 {
    win32_number(error.code().0)
}

// A new job with no name, which ends everything in it when its handle closes.
pub fn make() -> Result<Job, u32> {
    // SAFETY: no security attributes and no name; the guard closes the handle.
    let job = Job(unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(number)?);
    let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
            LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            ..Default::default()
        },
        ..Default::default()
    };
    let bytes = u32::try_from(size_of_val(&limits)).map_err(|_| 0u32)?;
    // SAFETY: the job's handle is alive; `limits` lives through the call, which only reads it, and
    // `bytes` is its size.
    unsafe { SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const limits).cast::<c_void>(), bytes) }
        .map_err(number)?;
    Ok(job)
}
