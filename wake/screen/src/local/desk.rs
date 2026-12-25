#![cfg(feature = "inject")]
// The desktop that takes input: the watcher's look at it, and the calls of a thread's move to it.
// Design: "The secure desktop" in docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md;
// its build step 3 plan, Part D, and Part F for the second stop thread's way to the secure desktop.
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it. Each call is one short function that decides nothing and gives Windows' error number back
// as it came. desk.rs at the crate's top decides: which desktop a name is, when a look is told
// (watch), whether the desktop that opened is the one to go to, and when a handle is closed (Stand).
//
// A handle's life: a thread that moved keeps the handle it stands on in its Stand, and the one it
// left is closed after the move. Windows refuses to close the one in use, so the last one, at the
// thread's end, goes with the program: one handle, not one for each prompt.

use std::time::Instant;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, DESKTOP_HOOKCONTROL, DESKTOP_JOURNALPLAYBACK, DESKTOP_JOURNALRECORD,
    DESKTOP_READOBJECTS, DESKTOP_WRITEOBJECTS, GetUserObjectInformationW, HDESK, OpenDesktopW, OpenInputDesktop, SetThreadDesktop, UOI_NAME,
};
use windows::core::w;

use super::token;
use crate::desk::{self, Desk, DeskName, Look, Stand, Watch, Who, signed_in_of};
use crate::input::target;
use crate::service::win32_number;

// What a thread may do on the desktop it moves to, and no more. Read objects: the window in front
// and the one under the pointer. Write objects and journal playback: input sent to it. Hook control
// and journal record: Windows gives the state of a key only to a thread that has them, and without
// them it says up for a key that is down, so a key left down would read as let go. Its page leaves
// open whether one of the two is enough. No hook is set and nothing is recorded: the fence refuses
// those calls. No window, no menu, no switch of desktops and no change of the desktop's own rights.
const TO_STAND_ON: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS(
    DESKTOP_READOBJECTS.0 | DESKTOP_WRITEOBJECTS.0 | DESKTOP_JOURNALPLAYBACK.0 | DESKTOP_HOOKCONTROL.0 | DESKTOP_JOURNALRECORD.0,
);

// What the second stop thread may do on the secure desktop: read its objects, and no more. It makes no
// window, sends no input and reads no key. Windows' pages name no right for a move to a desktop or for
// a hotkey. If one is missing all the same, Windows refuses the move or the forms, the log says which,
// and control stays off there.
const TO_LISTEN_ON: DESKTOP_ACCESS_FLAGS = DESKTOP_READOBJECTS;

// A desktop handle, closed when it goes.
pub struct Desktop(HDESK);

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by this file and is closed only here.
        let _ = unsafe { CloseDesktop(self.0) };
    }
}

fn number(error: windows::core::Error) -> u32 {
    win32_number(error.code().0)
}

// The desktop that takes input now, opened for a thread to stand on, not passed on to any program.
pub fn open() -> Result<Desktop, u32> {
    // SAFETY: no flags; the guard closes the handle.
    let desktop = unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, TO_STAND_ON) }.map_err(number)?;
    Ok(Desktop(desktop))
}

// The name of an opened desktop, as one of the five fixed words. The name itself stays here.
pub fn name(desktop: &Desktop) -> DeskName {
    let mut name = [0u16; 256];
    let Ok(bytes) = u32::try_from(size_of_val(&name)) else { return DeskName::Unread };
    // SAFETY: the handle is alive; `name` lives through the call, and `bytes` is its size. Only the
    // name is asked for.
    let read = unsafe { GetUserObjectInformationW(HANDLE(desktop.0.0), UOI_NAME, Some(name.as_mut_ptr().cast()), bytes, None) };
    if read.is_err() {
        return DeskName::Unread;
    }
    let end = name.iter().position(|&unit| unit == 0).unwrap_or(name.len());
    DeskName::of(String::from_utf16(&name[..end]).ok().as_deref())
}

// Puts the calling thread on a desktop. Windows refuses while the thread has a window or a hook.
pub fn enter(desktop: &Desktop) -> Result<(), u32> {
    // SAFETY: the handle is alive, and the thread's Stand keeps it while the thread is there.
    unsafe { SetThreadDesktop(desktop.0) }.map_err(number)
}

// The secure desktop, opened by its name whichever one shows, not passed on to any program.
fn open_secure() -> Result<Desktop, u32> {
    // SAFETY: the name is a constant with its end; no flags; the guard closes the handle.
    let desktop = unsafe { OpenDesktopW(w!("Winlogon"), DESKTOP_CONTROL_FLAGS(0), false, TO_LISTEN_ON.0) }.map_err(number)?;
    Ok(Desktop(desktop))
}

// Puts the calling thread on the secure desktop, for the second stop thread. Gives the handle it
// stands on, which the thread keeps.
pub fn take_post() -> Result<Desktop, (&'static str, u32)> {
    desk::take_post(open_secure, name, enter)
}

// The video thread's way from one desktop to another, made on that thread: its Stand, with the calls
// above, as the input thread has in input/inject.rs.
#[derive(Default)]
pub struct Mover(Stand<Desktop>);

impl desk::Mover for Mover {
    fn is_at(&self, to: Desk) -> bool {
        self.0.is_at(to)
    }

    fn step(&mut self, to: Desk) -> Result<(), u32> {
        self.0.step(to, open, name, enter)
    }
}

// The watcher, for the core's session: the input desktop's name, read with no right, and on the
// secure desktop whether anyone is signed in. When that is asked, Who decides. The user's token is
// closed at once.
pub struct Watcher {
    session: Option<u32>,
    who: Who,
}

impl Watcher {
    pub fn new(session: Option<u32>) -> Watcher {
        Watcher { session, who: Who::default() }
    }
}

impl Watch for Watcher {
    fn look(&mut self) -> Look {
        let name = DeskName::of(target::input_desktop_name().as_deref());
        let session = self.session;
        self.who.look(name, Instant::now(), || session.and_then(|session| signed_in_of(token::user_at(session).map(drop))))
    }
}
