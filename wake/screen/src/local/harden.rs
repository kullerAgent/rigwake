#![cfg(feature = "inject")]
// The first act of the ask, the pairing program, the service and the core: libraries from System32
// only, and the extension points off. Design: "How the ask process is started" in
// docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md; its build step 2 plan,
// Part J (and reading 21 for the pairing program, Part K), and its build step 3 plan, Part H.
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it. Each call is one short function that decides nothing and gives Windows' error number
// back as it came; ask.rs and pairmode.rs decide: if either fails, the program ends before it
// reads anything. service.rs at the crate's top and app.rs decide for the service and the core:
// each opens its log, says there how it went, and ends if either failed.
//
// The ask runs at high with no prompt, started by anything that can drive the face. So no library
// is looked for in its own folder, the current folder or the PATH (System32 only from here on),
// and Windows loads none of the old ways in that put a library into every program: the AppInit
// list, the window hooks of older programs, and the input method's and the shell's extensions.
//
// The service and the core run as the system, so the same holds for them. The NVIDIA library is
// asked for from System32 alone already (video/nvenc_sys.rs). As far as we know, Windows' graphics
// libraries load the driver's parts by full path, which this leaves alone; only the installed build
// shows it.

use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
use windows::Win32::System::Threading::{ProcessExtensionPointDisablePolicy, SetProcessMitigationPolicy};

use crate::service::win32_number;

// The first bit of PROCESS_MITIGATION_EXTENSION_POINT_DISABLE_POLICY's flags: DisableExtensionPoints.
const DISABLE_EXTENSION_POINTS: u32 = 1;

fn number(error: windows::core::Error) -> u32 {
    win32_number(error.code().0)
}

// Both, in this order, for the service and the core. The first that fails gives its number.
pub fn narrow() -> Result<(), u32> {
    system32_only()?;
    no_extension_points()
}

// From now on every library this process loads by name comes from System32 alone.
pub fn system32_only() -> Result<(), u32> {
    // SAFETY: takes one flag and changes only this process's search order.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }.map_err(number)
}

// The extension points off for this process, for good: Windows refuses to switch them back on.
pub fn no_extension_points() -> Result<(), u32> {
    let flags = DISABLE_EXTENSION_POINTS;
    // SAFETY: the policy's whole buffer is one u32 of flags, which lives through the call, and its
    // size is given.
    unsafe { SetProcessMitigationPolicy(ProcessExtensionPointDisablePolicy, (&raw const flags).cast(), size_of::<u32>()) }.map_err(number)
}
