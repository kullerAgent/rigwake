#![cfg(feature = "inject")]
// Where Windows keeps its three folders the installed build needs: ProgramData (the data folder
// and the logs), Program Files (the program) and System32 (the parts' working folder and the only
// place libraries come from). Each is asked of Windows by the folder's fixed id, never read from
// the environment, which a normal program can set for what it starts. Design: "Files" and the
// ladder's "Replace the program file", in
// docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md; its build step 2 plan,
// reading 4.
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it. It decides nothing: store.rs composes the paths, and the service and the core compare
// their own path with Program Files'.
//
// Windows gives each path in memory the caller frees with the task allocator's free call. That
// call is in a part of the windows library the plan does not switch on, so the few hundred bytes
// of each answer stay until the program ends. Each path is asked once at a start.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::UI::Shell::{FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_System, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::GUID;

// %ProgramData%, as Windows names it.
pub fn program_data() -> io::Result<PathBuf> {
    known(&FOLDERID_ProgramData)
}

// %ProgramFiles%, as Windows names it: the 64-bit one, as the program is.
pub fn program_files() -> io::Result<PathBuf> {
    known(&FOLDERID_ProgramFiles)
}

// Windows' System32.
pub fn system32() -> io::Result<PathBuf> {
    known(&FOLDERID_System)
}

// One known folder's path, by its fixed id, for this process's own account.
fn known(id: &GUID) -> io::Result<PathBuf> {
    // SAFETY: the id is one of Windows' own fixed folder ids, no token is passed (the process's
    // own account), and on success Windows gives a string that ends in a zero.
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }?;
    // SAFETY: the string Windows gave is whole and is not freed (see above).
    let wide = unsafe { path.as_wide() };
    Ok(PathBuf::from(OsString::from_wide(wide)))
}
