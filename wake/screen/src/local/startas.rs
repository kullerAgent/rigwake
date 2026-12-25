#![cfg(feature = "inject")]
// The one start of a program with a given token: on the PC's own desktop (winsta0\default), with
// no window, the program named in full, its line and its current folder. Design: "The service",
// "The pipe" and "How the ask process is started" in
// docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md; its build step 2 plan,
// Part G (the core's start) and Part I (the face's, and later the ask's).
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it. It decides nothing: what it starts, with which token, in which job, with which two
// handles and whose environment is the caller's (the service's, or start.rs's StartPlan).
//
// What a start may be given, and nothing more:
// - a job, named in the start's attribute list, so the program never runs a moment outside it
//   (the core's start);
// - two handles, the part's pipe ends, as its standard input and output (a part's start). They
//   are the caller's own copies, taken here: each is made inheritable just before the call, named
//   in the attribute list's handle list, which is all that Windows then hands on, and closed just
//   after it, whatever the call gave. Its error output is no handle. Without two handles nothing
//   is handed on at all;
// - the user's environment, made by Windows from the token, and destroyed after the call (the
//   face's start). Without it the program gets the caller's own environment.
//
// The installed core runs no other start, and runs all of its starts on one thread, one at a
// time, so no other start can pick up the two handles while they are inheritable.
//
// Microsoft's page for the call says it switches on the rights it needs for its own length, so
// nothing here switches a right on.

use core::ffi::c_void;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR, w};

use crate::local::job::Job;
use crate::local::token::Token;
use crate::service::win32_number;

// The desktop every start is on: the PC's own screen.
const DESKTOP: PCWSTR = w!("winsta0\\default");

// Windows' number when a path or a line holds a zero, which would cut it short.
const BAD_TEXT: u32 = 87;

// The exit code of a part the core ends.
const ENDED: u32 = 1;

// What one start is given.
pub struct Plan<'a> {
    pub token: &'a Token,
    // The program, by its full path.
    pub program: &'a Path,
    // Its whole line, the program's path in quotes first.
    pub line: &'a OsStr,
    // Its current folder.
    pub folder: &'a Path,
    // The job it runs in from its first moment, or none: a part runs in the core's job already.
    pub job: Option<&'a Job>,
    // Its standard input and output, the only handles it gets, or none for no handle at all. The
    // start takes them, and they are closed when it returns.
    pub ends: Option<[OwnedHandle; 2]>,
    // The user's environment, made from the token, or none for the caller's own.
    pub user_environment: bool,
}

// A started program's handle, closed when it goes, and its id.
pub struct Started {
    process: HANDLE,
    id: u32,
}

// SAFETY: a process handle may be waited on, read and closed from any thread.
unsafe impl Send for Started {}

impl Drop for Started {
    fn drop(&mut self) {
        // SAFETY: the handle was given by the start below and is closed only here.
        let _ = unsafe { CloseHandle(self.process) };
    }
}

impl Started {
    // Its process id, which no other program can take while the handle is held.
    pub fn id(&self) -> u32 {
        self.id
    }
}

fn number(error: windows::core::Error) -> u32 {
    win32_number(error.code().0)
}

// Text as Windows takes it: wide, ending in a zero, and holding no other zero.
fn wide(text: &OsStr) -> Result<Vec<u16>, u32> {
    let mut units: Vec<u16> = text.encode_wide().collect();
    if units.contains(&0) {
        return Err(BAD_TEXT);
    }
    units.push(0);
    Ok(units)
}

// The start's attribute list, made for a number of attributes and deleted when it goes. Its room
// is u64s, so it is aligned for the pointers Windows keeps in it.
struct List {
    room: Vec<u64>,
}

impl List {
    fn with(count: u32) -> Result<List, u32> {
        let mut bytes = 0usize;
        // SAFETY: no list, so the call only says the size it needs in `bytes`, a live usize. It
        // answers that it had no room, as it must; the size is what is used.
        let _ = unsafe { InitializeProcThreadAttributeList(None, count, None, &mut bytes) };
        if bytes == 0 {
            return Err(BAD_TEXT);
        }
        let mut list = List { room: vec![0u64; bytes.div_ceil(size_of::<u64>())] };
        let mut room = list.room.len() * size_of::<u64>();
        // SAFETY: the room is at least `bytes` long, lives as long as the list, and does not move
        // (the Vec is never grown); `room` is its size. A list made here is deleted by Drop.
        let made = unsafe { InitializeProcThreadAttributeList(Some(list.raw()), count, None, &mut room) };
        if let Err(error) = made {
            // Nothing was made, so nothing is deleted.
            list.room = Vec::new();
            return Err(number(error));
        }
        Ok(list)
    }

    fn raw(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.room.as_mut_ptr().cast())
    }

    // Sets one attribute to a slice of handles. The slice must outlive the start.
    fn set(&mut self, attribute: u32, handles: &[HANDLE]) -> Result<(), u32> {
        let attribute = usize::try_from(attribute).map_err(|_| BAD_TEXT)?;
        // SAFETY: the list was made above and lives; `handles` is read by Windows at the start,
        // and the caller keeps it alive until then; its size in bytes is given.
        unsafe {
            UpdateProcThreadAttribute(
                self.raw(),
                0,
                attribute,
                Some(handles.as_ptr().cast::<c_void>()),
                size_of_val(handles),
                None,
                None,
            )
        }
        .map_err(number)
    }
}

impl Drop for List {
    fn drop(&mut self) {
        if self.room.is_empty() {
            return;
        }
        // SAFETY: the list was made in `with` and is deleted only here, before its room goes.
        unsafe { DeleteProcThreadAttributeList(self.raw()) };
    }
}

// The user's environment, made by Windows from the token alone (none of the caller's is taken
// into it), and destroyed when it goes.
struct Block(*mut c_void);

impl Block {
    fn of(token: &Token) -> Result<Block, u32> {
        let mut block: *mut c_void = core::ptr::null_mut();
        // SAFETY: the token is alive; `block` is a live pointer the call writes once, and the
        // guard destroys what it points to. False: the caller's environment is not taken in.
        unsafe { CreateEnvironmentBlock(&mut block, Some(token.raw()), false) }.map_err(number)?;
        Ok(Block(block))
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: the block was made in `of` and is destroyed only here, after the start read it.
        let _ = unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

// Makes one of the caller's two handles inheritable. It is closed after the start, so it is
// inheritable only for the call.
fn inheritable(handle: HANDLE) -> Result<(), u32> {
    // SAFETY: the handle is the caller's own and alive; only its inherit flag is set.
    unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }.map_err(number)
}

// Starts the program of `plan`. The thread's handle is closed at once; the program's is kept. The
// two handles of `plan`, if any, are closed when this returns, whatever the start gave.
pub fn start(plan: Plan) -> Result<Started, u32> {
    let Plan { token, program, line, folder, job, ends, user_environment } = plan;
    let program = wide(program.as_os_str())?;
    let mut line = wide(line)?;
    let folder = wide(folder.as_os_str())?;
    // What the list names, kept until after the start, which reads it: declared before the list,
    // so it goes after it. `ends` itself goes last of all, which closes the two handles.
    let jobs: Vec<HANDLE> = job.map(Job::raw).into_iter().collect();
    let handed: Vec<HANDLE> = ends.iter().flatten().map(|end| HANDLE(end.as_raw_handle())).collect();
    let environment = if user_environment { Some(Block::of(token)?) } else { None };
    let count = u32::from(!jobs.is_empty()) + u32::from(!handed.is_empty());
    let mut list = List::with(count)?;
    if !jobs.is_empty() {
        list.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
    }
    let mut info = STARTUPINFOW {
        cb: u32::try_from(size_of::<STARTUPINFOEXW>()).map_err(|_| BAD_TEXT)?,
        lpDesktop: PWSTR(DESKTOP.0.cast_mut()),
        ..Default::default()
    };
    if let [input, output] = handed[..] {
        list.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handed)?;
        inheritable(input)?;
        inheritable(output)?;
        // Its standard input and output; its error output is no handle.
        info.dwFlags = STARTF_USESTDHANDLES;
        info.hStdInput = input;
        info.hStdOutput = output;
        info.hStdError = HANDLE::default();
    }
    let inherit = !handed.is_empty();
    let mut flags = CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT;
    if environment.is_some() {
        flags |= CREATE_UNICODE_ENVIRONMENT;
    }
    let startup = STARTUPINFOEXW { StartupInfo: info, lpAttributeList: list.raw() };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: the token is alive; `program`, `line` and `folder` end with a 0 and live through the
    // call, and only `line` may be written; the desktop's name is only read; `startup` is the
    // extended form, as the flag says, and it, its list, the job's handle, the two handles and the
    // environment live through the call, which writes only `process`. Handles are passed on only
    // with two of them, and then only those the list names. Its two handles are closed: the
    // thread's just below, the program's by the guard.
    let started = unsafe {
        CreateProcessAsUserW(
            Some(token.raw()),
            PCWSTR(program.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            inherit,
            flags,
            environment.as_ref().map(|block| block.0.cast_const()),
            PCWSTR(folder.as_ptr()),
            &raw const startup.StartupInfo,
            &raw mut process,
        )
    };
    // The caller's two handles go now, whatever the call gave.
    drop(ends);
    started.map_err(number)?;
    // SAFETY: the thread's handle was just given and is closed only here.
    let _ = unsafe { CloseHandle(process.hThread) };
    Ok(Started { process: process.hProcess, id: process.dwProcessId })
}

// Waits for a started program to end, at most `ms`. True when it has ended.
pub fn wait(started: &Started, ms: u32) -> bool {
    // SAFETY: the handle is alive; the call only waits.
    unsafe { WaitForSingleObject(started.process, ms) == WAIT_OBJECT_0 }
}

// A started program's exit code. None when it can't be read.
pub fn exit_code(started: &Started) -> Option<u32> {
    let mut exit = 0u32;
    // SAFETY: the handle is alive; `exit` is a live u32 the call writes once.
    unsafe { GetExitCodeProcess(started.process, &mut exit) }.ok()?;
    Some(exit)
}

// Ends a started program now. Its handle stays held until it goes.
pub fn end(started: &Started) {
    // SAFETY: the handle is alive; the call only ends that program.
    let _ = unsafe { TerminateProcess(started.process, ENDED) };
}
