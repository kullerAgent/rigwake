#![cfg(feature = "inject")]
// The installed build's three folders read from a handle that is kept open: each folder opened
// with no link followed and with no delete shared, so while the handle is open nobody can delete,
// rename or replace it; its kind read from the handle's attributes; and its owner and list read
// from the same handle, as Windows' text form of them. Design: "Files" (checked on a kept handle,
// for the folder and its parent) and the ladder's "Plant a folder or a link where the core writes",
// in docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md; its build step 2
// plan, reading 3 and Part F.
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it. It decides nothing: folder.rs judges what is read and checks the folders in order,
// each after the folder it sits in, so an open of a full path below a kept folder can't be
// turned aside.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows::Win32::Security::{DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
use windows::core::PWSTR;

use crate::folder::{Kind, Look, Reader};

// The rights the handle is opened with: the owner and the list read, and the attributes. Nothing
// is written, and nothing in the folder is read.
const READ_THE_LIST: u32 = 0x0002_0000;
const READ_THE_ATTRIBUTES: u32 = 0x0000_0080;
// Others may read and write beside the kept handle; nobody may delete or rename the folder.
const SHARE_READ_AND_WRITE: u32 = 0x0000_0001 | 0x0000_0002;
// A folder is opened only with backup semantics; the reparse flag opens a link itself, never what
// it points at.
const A_FOLDER_NOT_FOLLOWED: u32 = 0x0200_0000 | 0x0020_0000;

// One folder, open.
pub struct Kept(File);

// The real reader of a folder's place, for folder::check.
pub struct Folders;

impl Reader for Folders {
    type Kept = Kept;

    fn read(&mut self, path: &Path) -> (Look, Option<Kept>) {
        let kept = match open(path) {
            Ok(kept) => kept,
            Err(error) => return (Look { kind: Kind::of_open_error(error.kind()), text: None }, None),
        };
        let kind = attributes(&kept).map_or(Kind::Unread, Kind::of_attributes);
        let text = owner_and_list(&kept);
        (Look { kind, text }, Some(kept))
    }
}

// Opens the place at `path` as it is, a link included, to read its kind, owner and list.
fn open(path: &Path) -> io::Result<Kept> {
    OpenOptions::new()
        .access_mode(READ_THE_LIST | READ_THE_ATTRIBUTES)
        .share_mode(SHARE_READ_AND_WRITE)
        .custom_flags(A_FOLDER_NOT_FOLLOWED)
        .open(path)
        .map(Kept)
}

// The attributes Windows gives for the open handle.
fn attributes(kept: &Kept) -> io::Result<u32> {
    Ok(kept.0.metadata()?.file_attributes())
}

// The owner and the list of the open handle, as Windows' text form. None when either read fails.
fn owner_and_list(kept: &Kept) -> Option<String> {
    let handle = HANDLE(kept.0.as_raw_handle());
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the handle is open for as long as `kept` lives and was opened with the right to read
    // the owner and the list. Windows fills in one descriptor of its own, freed below.
    let read = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            Some(&mut descriptor),
        )
    };
    if read.is_err() {
        return None;
    }
    let text = as_text(descriptor);
    // SAFETY: the descriptor is Windows' own, given above, and is not used after this.
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    text
}

// The descriptor's owner and list as Windows' text form.
fn as_text(descriptor: PSECURITY_DESCRIPTOR) -> Option<String> {
    let mut text = PWSTR::null();
    // SAFETY: the descriptor is the one Windows just gave. Windows allocates the text, freed below.
    unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut text,
            None,
        )
    }
    .ok()?;
    // SAFETY: Windows gave a whole string that ends in a zero.
    let read = unsafe { text.to_string() }.ok();
    // SAFETY: the text is Windows' own, given above, and is not used after this.
    unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
    read
}
