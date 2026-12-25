#![cfg(feature = "inject")]
// The stop thread: the stop hotkey registered with no window, on a thread that runs nothing but its
// wait. Design: "The stop hotkey" and "The kill switch" in
// docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md, and "The stop hotkey" (with no
// window at all, in the core) in docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md;
// its build step 2 plan, reading 12 and Part H, and its build step 3 plan, readings 5 and 8 and Part F.
//
// Two of them run, one for each desktop, and each is told its own as a word. The normal desktop's
// starts there. The secure desktop's goes there as its first act, before its queue is made, and
// stays, so its hotkeys are set from that desktop. If it can't, it ends with the step and Windows'
// number, and the other one knows nothing of it.
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it, and the owner's checklist is its only test. So it decides nothing: stopkey.rs, which
// every build has and tests, says which forms to register, which ids to give back and which message
// is a press, and this file makes the calls, on this thread. A hotkey with no window comes to the
// queue of the thread that registered it, so all four are registered here. Orders come on a
// channel, and an event of this thread's own, with no name, wakes it for them: no message is ever
// posted to the thread. A press raises the stopped mark and sends the note, and does nothing else.
// It sees no other key, logs nothing and names no key. A thread that ends, for any reason, goes out
// by StopKeys::over: the stopped mark first, and the word that it ended last.

use core::ffi::c_void;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey, VK_BACK,
};
use windows::Win32::UI::WindowsAndMessaging::{MSG, MsgWaitForMultipleObjects, PM_NOREMOVE, PM_REMOVE, PeekMessageW, QS_HOTKEY, WM_HOTKEY};
use windows::core::PCWSTR;

use super::desk;
use crate::control::{HotkeyOrder, KillSwitch};
use crate::log::os_number;
use crate::service::win32_number;
use crate::stopkey::{self, Form, StopDesk, StopKeys, StopNote};

// stopkey.rs keeps Windows' numbers as its own, so its tests need no Windows part. Each is held to
// the library's here, when this file is compiled.
const _: () = {
    assert!(stopkey::MOD_ALT == MOD_ALT.0);
    assert!(stopkey::MOD_CONTROL == MOD_CONTROL.0);
    assert!(stopkey::MOD_SHIFT == MOD_SHIFT.0);
    assert!(stopkey::MOD_WIN == MOD_WIN.0);
    assert!(stopkey::MOD_NOREPEAT == MOD_NOREPEAT.0);
    assert!(stopkey::VK_BACKSPACE == VK_BACK.0 as u32);
    assert!(stopkey::WM_HOTKEY == WM_HOTKEY);
};

// What the stop thread is told: an order of a grant's, or the way out.
enum Told {
    Order(HotkeyOrder),
    End,
}

// The event that wakes the stop thread, by its handle's number. Closed when the last holder goes.
struct Wake(isize);

impl Wake {
    fn handle(&self) -> HANDLE {
        HANDLE(self.0 as *mut c_void)
    }

    fn set(&self) -> bool {
        // SAFETY: the handle is open for as long as `self` lives.
        unsafe { SetEvent(self.handle()) }.is_ok()
    }
}

impl Drop for Wake {
    fn drop(&mut self) {
        // SAFETY: made in `start` and closed only here.
        let _ = unsafe { CloseHandle(self.handle()) };
    }
}

// The way other threads reach the stop thread.
pub struct StopThread {
    wake: Arc<Wake>,
    told: Sender<Told>,
    thread: JoinHandle<()>,
}

impl StopThread {
    // Starts the stop thread of `desk` and waits until it stands there and its queue is made. Each
    // registration's answer and each press goes to `notes`, on the stop thread; a press raises
    // `kill`'s stopped mark first. A failure says which step failed, as a fixed word, and Windows'
    // number (0 when it gave none).
    pub fn start(desk: StopDesk, kill: KillSwitch, notes: impl Fn(StopNote) + Send + 'static) -> Result<StopThread, (&'static str, u32)> {
        // SAFETY: no attributes and no name: an event of this program's alone, reset by each wait.
        let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.map_err(|error| ("event", win32_number(error.code().0)))?;
        let wake = Arc::new(Wake(event.0 as isize));
        let (told, inbox) = mpsc::channel();
        let (ready, ready_heard) = mpsc::channel();
        let woken = Arc::clone(&wake);
        let thread = thread::Builder::new()
            .name("stop".into())
            .spawn(move || {
                // The handle of the desktop it stands on, kept until the thread ends.
                let _post = match (desk == StopDesk::Secure).then(|| desk::take_post()).transpose() {
                    Ok(post) => post,
                    Err(failed) => {
                        let _ = ready.send(Err(failed));
                        return;
                    }
                };
                make_queue();
                let _ = ready.send(Ok(()));
                run(desk, &woken, inbox, &kill, &notes);
            })
            .map_err(|error| ("thread", os_number(&error)))?;
        let failed = match ready_heard.recv() {
            Ok(Ok(())) => return Ok(StopThread { wake, told, thread }),
            Ok(Err(failed)) => failed,
            Err(_) => ("queue", 0),
        };
        let _ = thread.join();
        Err(failed)
    }

    // Hands the stop thread an order. False when it can't take it: it has ended.
    pub fn send(&self, order: HotkeyOrder) -> bool {
        self.told.send(Told::Order(order)).is_ok() && self.wake.set()
    }

    // The way out: the stop thread gives back its own four and ends. Gives the thread, for the
    // caller to wait on.
    pub fn quit(self) -> JoinHandle<()> {
        let _ = self.told.send(Told::End);
        self.wake.set();
        self.thread
    }
}

// Makes this thread's message queue, so a hotkey registered here has somewhere to come.
fn make_queue() {
    let mut message = MSG::default();
    // SAFETY: `message` is ours to fill; nothing is taken from the queue.
    let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE) };
}

// The stop thread's life: it waits for its event or a hotkey message, and nothing else, until the
// way out. A wait that fails ends it too, with Windows' number: it would hear no press any more.
fn run(desk: StopDesk, wake: &Wake, inbox: Receiver<Told>, kill: &KillSwitch, notes: &dyn Fn(StopNote)) {
    let mut keys = StopKeys::default();
    let events = [wake.handle()];
    let err = loop {
        // SAFETY: the event is open for as long as `wake` lives, which outlives this loop.
        let woke = unsafe { MsgWaitForMultipleObjects(Some(&events), false, INFINITE, QS_HOTKEY) };
        if woke == WAIT_OBJECT_0 {
            if !take_orders(desk, &inbox, &mut keys, notes) {
                break 0;
            }
        } else if woke.0 == WAIT_OBJECT_0.0 + 1 {
            take_messages(desk, kill, notes);
        } else {
            break os_number(&std::io::Error::last_os_error());
        }
    };
    keys.over((kill, desk, err), give_back, || drop(inbox), notes);
}

// Every message waiting. A press of one of the four: the stopped mark first, then the note.
fn take_messages(desk: StopDesk, kill: &KillSwitch, notes: &dyn Fn(StopNote)) {
    let mut message = MSG::default();
    // SAFETY: `message` is ours to fill. No window: the hotkeys have none, and the thread has none.
    while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
        if stopkey::pressed(message.message, message.wParam.0) {
            stopkey::press(kill, desk, notes);
        }
    }
}

// Every order waiting, in turn. stopkey.rs says what each one does, with this thread's two calls.
// False at the way out, or when the sender is gone.
fn take_orders(desk: StopDesk, inbox: &Receiver<Told>, keys: &mut StopKeys, notes: &dyn Fn(StopNote)) -> bool {
    let register = |form: Form| {
        // SAFETY: no window: the hotkey comes to this thread's queue. The id, the modifiers and the
        // key are stopkey.rs's numbers.
        unsafe { RegisterHotKey(None, form.id, HOT_KEY_MODIFIERS(form.modifiers), stopkey::VK_BACKSPACE) }.is_ok()
    };
    loop {
        match inbox.try_recv() {
            Ok(Told::Order(order)) => {
                if let Some(note) = keys.carry(order, desk, register, give_back) {
                    notes(note);
                }
            }
            Ok(Told::End) | Err(mpsc::TryRecvError::Disconnected) => return false,
            Err(mpsc::TryRecvError::Empty) => return true,
        }
    }
}

// Gives back these ids of this thread's. One that isn't registered makes the call fail, which
// changes nothing.
fn give_back(ids: &[i32]) {
    for &id in ids {
        // SAFETY: no window: the ids are this thread's own, from stopkey.rs.
        let _ = unsafe { UnregisterHotKey(None, id) };
    }
}
