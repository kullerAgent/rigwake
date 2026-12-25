// Proof S: one small program, two modes. `--service` runs as the system in session 0, started by
// Windows; it starts one child at the PC's screen, as the system: this program's `--probe`. The
// probe shows, in one minute of the owner's, whether a thread can move to the secure desktop with
// its capture and encoder, whether the NVIDIA encoder opens and encodes as the system, and whether
// the stop key is heard there. Both write numbers and yes or no only, one line at a time, into the
// program's own folder. Neither takes anything from the command line but its mode, nor from the
// environment, the registry or a file. No window, no hook, no network, no pipe, nothing of a frame
// kept. It opens no other program's process or token: only its own token is read, and the input
// desktop's name is read in win.rs, which gives back one of five fixed words.
// Plan: docs/superpowers/plans/2026-12-19-rigwake-screen-full-access-proof-s.md; design:
// docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md, "Proofs first".
// This crate holds no test: the fence refuses one in the proof. Its log lines are built in
// lines.rs, its Windows calls made in win.rs.

#![windows_subsystem = "windows"]

mod lines;
mod win;

use core::ffi::c_void;
use std::fs::File;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rigwake_screen::stopkey::{FORMS, VK_BACKSPACE};
use rigwake_screen::video::desktop::Desktop as Capture;
use rigwake_screen::video::nvenc::{Encoder, EncoderSettings, Profile};
use rigwake_screen::video::source::{FrameSource, Gpu};
use windows::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
use windows::Win32::System::Services::{SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_STOP};
use windows::core::PWSTR;

use lines::{Desk, Shot, Why};

// ---- Times ----

// The service waits this long for the probe at most.
const CHILD_MOST: Duration = Duration::from_secs(150);
// The slice a wait for the probe is cut into, so a stop from Windows is seen soon.
const CHILD_SLICE_MS: u32 = 250;
// How often the watcher reads the input desktop's name.
const WATCH_EVERY: Duration = Duration::from_millis(100);
// After the secure desktop showed, the normal desktop must show this long without a break before
// the capture thread moves back and the probe ends. A shorter switch back does not end it.
const BACK_FOR: Duration = Duration::from_millis(1500);
// A fresh frame is waited for this long at most.
const FRAME_MOST: Duration = Duration::from_secs(2);
// Between two reads of a frame.
const FRAME_EVERY: Duration = Duration::from_millis(16);
// The capture is opened again this long at most after a move, one try every REOPEN_EVERY.
const REOPEN_MOST: Duration = Duration::from_secs(3);
const REOPEN_EVERY: Duration = Duration::from_millis(100);
// How often a stop thread looks at its own messages and its orders.
const KEYS_EVERY: Duration = Duration::from_millis(20);
// A stop thread is waited for this long at most to do what the watcher told it.
const ORDER_MOST: Duration = Duration::from_secs(1);
// The watchdog: `end` `timeout` this long after `ready`, and the end of the program this long
// after its start, whatever happens.
const AFTER_READY_MOST_MS: u64 = 120_000;
const PROGRAM_MOST_MS: u64 = 150_000;

// The encoder's settings, as the development build's capture check has them.
const FPS: u32 = 60;
const BITRATE: u32 = 15_000_000;

// The exit codes. 2: an argument that is not a mode; 3: a panic; 4: no folder or no log.
const EXIT_DONE: i32 = 0;
const EXIT_TIMEOUT: i32 = 1;
const EXIT_ARGUMENT: i32 = 2;
const EXIT_PANIC: i32 = 3;
const EXIT_NO_LOG: i32 = 4;

// ---- The log ----

struct Log {
    file: Mutex<File>,
    start: Instant,
}

static LOG: OnceLock<Log> = OnceLock::new();

// Milliseconds since the program's start.
fn ms() -> u64 {
    LOG.get().map_or(0, |log| u64::try_from(log.start.elapsed().as_millis()).unwrap_or(u64::MAX))
}

// Writes one line and flushes it, so a line is on disk before the next thing is tried.
fn write(line: String) {
    if let Some(log) = LOG.get() {
        let mut file = log.file.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        put(&mut file, line);
    }
}

fn put(file: &mut File, mut line: String) {
    line.push('\n');
    let _ = file.write_all(line.as_bytes());
    let _ = file.flush();
}

// A panic writes its step, its time, its thread as a fixed word and its source line as a number,
// with nothing of its message or its file, and ends the program. The log is only tried, so a
// panic while a line is written can't wait on itself.
fn on_panic() {
    std::panic::set_hook(Box::new(|info| {
        let thread = lines::thread_word(thread::current().name());
        let line = info.location().map(|at| at.line());
        if let Some(log) = LOG.get() {
            if let Ok(mut file) = log.file.try_lock() {
                put(&mut file, lines::panic(ms(), thread, line));
            }
        }
        std::process::exit(EXIT_PANIC);
    }));
}

// Starts a thread with one of the fixed names of lines.rs. None when it could not be started.
fn named<F: FnOnce() + Send + 'static>(name: &'static str, work: F) -> Option<JoinHandle<()>> {
    thread::Builder::new().name(name.to_string()).spawn(work).ok()
}

// Windows' number for a failed call.
fn err(hresult: i32) -> i64 {
    lines::win32_number(hresult)
}

fn err_of<T>(result: &Result<T, i32>) -> i64 {
    result.as_ref().err().map_or(0, |hresult| err(*hresult))
}

// ---- The start ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Service,
    Probe,
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let mode = match (args.next(), args.next()) {
        (Some(word), None) if word == "--service" => Mode::Service,
        (Some(word), None) if word == "--probe" => Mode::Probe,
        _ => std::process::exit(EXIT_ARGUMENT),
    };
    let start = Instant::now();
    let Some(folder) = std::env::current_exe().ok().and_then(|program| program.parent().map(Path::to_path_buf)) else {
        std::process::exit(EXIT_NO_LOG);
    };
    let name = if mode == Mode::Service { "service.log" } else { "probe.log" };
    let Ok(file) = File::create(folder.join(name)) else {
        std::process::exit(EXIT_NO_LOG);
    };
    let _ = LOG.set(Log { file: Mutex::new(file), start });
    on_panic();
    match mode {
        Mode::Service => service(folder),
        Mode::Probe => probe(),
    }
}

// ---- --service ----

// The folder, for the service's main function, which Windows calls with nothing of the program's.
static FOLDER: OnceLock<PathBuf> = OnceLock::new();
// Set when Windows asks the service to stop.
static STOP: AtomicBool = AtomicBool::new(false);

fn service(folder: PathBuf) {
    let _ = FOLDER.set(folder);
    if let Err(hresult) = win::run_service(Some(service_main)) {
        write(lines::dispatch(ms(), err(hresult)));
    }
}

// Windows calls this on a thread of its own once the service starts.
unsafe extern "system" fn service_main(_count: u32, _words: *mut PWSTR) {
    let status = match win::take_controls(Some(on_control)) {
        Ok(status) => status,
        Err(hresult) => {
            write(lines::controls(ms(), err(hresult)));
            return;
        }
    };
    let _ = win::report(status, true);
    if let Some(folder) = FOLDER.get() {
        serve(folder);
    }
    write(lines::service_end(ms()));
    let _ = win::report(status, false);
}

// Windows' controls: a stop, and the question whether it still runs. Nothing else is taken.
unsafe extern "system" fn on_control(control: u32, _kind: u32, _data: *mut c_void, _context: *mut c_void) -> u32 {
    if control == SERVICE_CONTROL_STOP {
        STOP.store(true, Ordering::SeqCst);
        NO_ERROR.0
    } else if control == SERVICE_CONTROL_INTERROGATE {
        NO_ERROR.0
    } else {
        ERROR_CALL_NOT_IMPLEMENTED.0
    }
}

// The service's work, in the plan's order.
fn serve(folder: &Path) {
    let own = win::own_token();
    let (system, session) = match &own {
        Ok(token) => (win::is_system(token), win::session_of(token)),
        Err(_) => (None, None),
    };
    write(lines::service_start(ms(), system, session));
    let console = win::console_session();
    write(lines::console(ms(), console));

    let copy = match &own {
        Ok(token) => win::copy_primary(token),
        Err(hresult) => Err(*hresult),
    };
    write(lines::token(ms(), copy.is_ok(), err_of(&copy)));
    drop(own);
    let Ok(copy) = copy else { return };
    let set = win::set_session(&copy, console);
    write(lines::set_session(ms(), set.is_ok(), err_of(&set)));
    // A copy still in session 0 would start the probe where nobody sees it: it is not started.
    if set.is_err() {
        return;
    }

    let me = folder.join("rigwake-system-proof.exe");
    let line = [quoted(&me), wide(" --probe")].concat();
    if let Some(code) = run_child(&copy, &me, line, folder) {
        write(lines::exit(ms(), code));
    }
}

// Starts the probe with the copied token, once, and waits for it. Nothing switches a right on:
// the start switches on what it needs itself. None when it did not start; else its exit code, if
// read.
fn run_child(copy: &win::Token, program: &Path, line: Vec<u16>, folder: &Path) -> Option<Option<i64>> {
    let program = with_end(program.as_os_str().encode_wide().collect());
    let folder = with_end(folder.as_os_str().encode_wide().collect());
    let mut line = with_end(line);
    let started = win::start_with(copy, &program, &mut line, &folder);
    write(lines::child(ms(), started.is_ok(), err_of(&started)));
    let child = started.ok()?;
    let until = Instant::now() + CHILD_MOST;
    while !STOP.load(Ordering::SeqCst) && Instant::now() < until {
        if win::wait_for(&child, CHILD_SLICE_MS) {
            break;
        }
    }
    Some(win::exit_code(&child).map(i64::from))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

// A path in quotes, for a command line.
fn quoted(path: &Path) -> Vec<u16> {
    [wide("\""), path.as_os_str().encode_wide().collect(), wide("\"")].concat()
}

fn with_end(mut text: Vec<u16>) -> Vec<u16> {
    text.push(0);
    text
}

// ---- --probe ----

// Set by whoever writes the one `end` line.
static ENDED: AtomicBool = AtomicBool::new(false);
// The time of `ready`, in ms since the start; u64::MAX before it.
static READY_AT: AtomicU64 = AtomicU64::new(u64::MAX);
// Set when the stop threads are to give their forms back and end.
static KEYS_DONE: AtomicBool = AtomicBool::new(false);
// How many forms each stop thread holds just now. Each is written by its own thread only.
static HELD_A: AtomicU8 = AtomicU8::new(0);
static HELD_B: AtomicU8 = AtomicU8::new(0);

// Writes the one `end` line, and ends the program.
fn end(why: Why, code: i32) -> ! {
    if !ENDED.swap(true, Ordering::SeqCst) {
        write(lines::end(ms(), why));
    }
    std::process::exit(code)
}

fn probe() {
    // 1. Its account, its session, and the session at the PC's screen.
    let own = win::own_token_to_read();
    let (system, session) = match &own {
        Ok(token) => (win::is_system(token), win::session_of(token)),
        Err(_) => (None, None),
    };
    drop(own);
    write(lines::probe_start(ms(), system, session, win::console_session()));
    let _ = named(lines::THREAD_WATCHDOG, watchdog);

    // 2. The capture thread, with its first line.
    let (go_tx, go_rx) = mpsc::channel::<Desk>();
    let (started_tx, started_rx) = mpsc::channel::<()>();
    let capture = named(lines::THREAD_CAPTURE, move || capture_thread(&go_rx, &started_tx));

    // 3. The two stop threads, in a fixed order: B moves to the secure desktop and registers the
    // four forms there first; only when its line is written does A register its four on the
    // normal desktop.
    let (b, keys_b) = start_stop(lines::THREAD_STOP_B, &HELD_B, stop_thread_b);
    let (a, keys_a) = start_stop(lines::THREAD_STOP_A, &HELD_A, stop_thread_a);
    // The capture thread says once that its first line is written; one that ended says it too, by
    // dropping its end.
    let _ = started_rx.recv();

    // 4. Ready, and the watcher.
    write(lines::ready(ms()));
    READY_AT.store(ms(), Ordering::SeqCst);
    watch(&go_tx, &a, &b);
    drop(go_tx);

    // 7. The capture thread has moved back and read its frame. The stop threads give their forms
    // back, then the end.
    if let Some(capture) = capture {
        let _ = capture.join();
    }
    KEYS_DONE.store(true, Ordering::SeqCst);
    for keys in [keys_a, keys_b].into_iter().flatten() {
        let _ = keys.join();
    }
    end(Why::Done, EXIT_DONE);
}

// Ends the probe 120 s after `ready`, and 150 s after its start whatever happens.
fn watchdog() {
    loop {
        thread::sleep(WATCH_EVERY);
        let now = ms();
        let ready = READY_AT.load(Ordering::SeqCst);
        if now >= PROGRAM_MOST_MS || (ready != u64::MAX && now >= ready.saturating_add(AFTER_READY_MOST_MS)) {
            end(Why::Timeout, EXIT_TIMEOUT);
        }
    }
}

// Reads the input desktop's name every 100 ms and logs each real change. A read that fails is
// logged once as unread, and is no change: the desktop before it still counts.
// When the secure desktop first shows, it sends the capture thread there. Each time the secure
// desktop shows while stop thread B holds fewer than four forms (once at most), A gives its forms
// back and B takes them again. When the normal desktop has shown for 1.5 s without a break after
// that, and A holds fewer than four, B gives its forms back and A takes them again; then the
// capture thread is sent back, and the watcher is done.
fn watch(go: &Sender<Desk>, a: &StopLink, b: &StopLink) {
    let mut last = Desk::Default;
    let mut unread = false;
    let mut secure_seen = false;
    let mut b_again = false;
    let mut back_since: Option<Instant> = None;
    loop {
        thread::sleep(WATCH_EVERY);
        let now = win::input_desktop_word();
        if now == Desk::Unread {
            if !unread {
                write(lines::desktop(ms(), now));
                unread = true;
            }
        } else {
            unread = false;
            if now != last {
                write(lines::desktop(ms(), now));
                last = now;
                if now == Desk::Winlogon {
                    if !secure_seen {
                        secure_seen = true;
                        let _ = go.send(Desk::Winlogon);
                    }
                    if !b_again && !b.holds_all() {
                        b_again = true;
                        a.order(Order::GiveBack);
                        b.order(Order::TakeAgain);
                    }
                }
                back_since = (now == Desk::Default && secure_seen).then(Instant::now);
            }
        }
        if back_since.is_some_and(|since| since.elapsed() >= BACK_FOR) {
            if !a.holds_all() {
                b.order(Order::GiveBack);
                a.order(Order::TakeAgain);
            }
            let _ = go.send(Desk::Default);
            return;
        }
    }
}

// ---- The capture thread ----

// The capture and the encoder, made once on a thread and held to its end.
struct Kit {
    gpu: Option<Gpu>,
    capture: Option<Capture>,
    encoder: Option<Encoder>,
}

// 2. Makes the Gpu, the capture (opened) and the encoder, reads one fresh frame on the normal
// desktop and encodes it. 5. On the secure desktop, still holding them, moves there, opens the
// capture again, reads one frame and encodes one; if the move or the capture fails, tries once the
// second way (new_thread_try). 7. Back on the normal desktop, moves back and reads one frame.
fn capture_thread(go: &Receiver<Desk>, started: &Sender<()>) {
    let (mut kit, mut shot) = make_kit();
    if shot.opened {
        read_frame(&mut kit, &mut shot);
    }
    if shot.frame {
        encode_one(&mut kit, &mut shot);
    }
    write(lines::capture(ms(), Desk::Default, &shot));
    let _ = started.send(());

    // The desktop the thread is on, kept open while it is there.
    let mut here: Option<win::Desktop> = None;
    while let Ok(to) = go.recv() {
        let moved = win::open_input_desktop().and_then(|desktop| win::move_to(&desktop).map(|()| desktop));
        let moved_ok = moved.is_ok();
        write(lines::moved(ms(), to, moved_ok, err_of(&moved)));
        if let Ok(desktop) = moved {
            here = Some(desktop);
        }
        let mut shot = Shot { encoder: kit.encoder.is_some(), w: size(&kit).0, h: size(&kit).1, ..Shot::default() };
        reopen(&mut kit, &mut shot);
        if shot.opened {
            read_frame(&mut kit, &mut shot);
        }
        if to == Desk::Winlogon && shot.frame {
            encode_one(&mut kit, &mut shot);
        }
        write(lines::capture(ms(), to, &shot));
        if to == Desk::Winlogon && (!moved_ok || !shot.opened) {
            if let Some(second) = named(lines::THREAD_CAPTURE_NEW, new_thread_try) {
                let _ = second.join();
            }
        }
        if to == Desk::Default {
            break;
        }
    }
    drop(here);
}

// The second way, tried once when the capture thread's own move or capture failed: a fresh
// thread that moves to the input desktop first, and only then makes its own Gpu, capture and
// encoder, reads one fresh frame and encodes one. Its line is a capture line for winlogon with
// new_thread yes; a refused move is its err.
fn new_thread_try() {
    let moved = win::open_input_desktop().and_then(|desktop| win::move_to(&desktop).map(|()| desktop));
    let shot = match &moved {
        Err(hresult) => {
            let mut shot = Shot { new_thread: true, ..Shot::default() };
            shot.fail(err(*hresult));
            shot
        }
        Ok(_) => {
            let (mut kit, made) = make_kit();
            let mut shot = Shot { new_thread: true, ..made };
            if shot.opened {
                read_frame(&mut kit, &mut shot);
            }
            if shot.frame {
                encode_one(&mut kit, &mut shot);
            }
            drop(kit);
            shot
        }
    };
    write(lines::capture(ms(), Desk::Winlogon, &shot));
    drop(moved);
}

fn size(kit: &Kit) -> (u32, u32) {
    kit.gpu.as_ref().map_or((0, 0), |gpu| (gpu.width, gpu.height))
}

fn make_kit() -> (Kit, Shot) {
    let mut kit = Kit { gpu: None, capture: None, encoder: None };
    let mut shot = Shot::default();
    let gpu = match Gpu::for_main_monitor() {
        Ok(gpu) => gpu,
        Err(error) => {
            shot.fail(lines::gpu_number(&error));
            return (kit, shot);
        }
    };
    shot.w = gpu.width;
    shot.h = gpu.height;
    match Capture::new(&gpu) {
        Ok(mut capture) => {
            match capture.open(&gpu) {
                Ok(()) => shot.opened = true,
                Err(error) => shot.fail(lines::source_number(&error)),
            }
            let settings = EncoderSettings { width: gpu.width, height: gpu.height, fps: FPS, bitrate: BITRATE, profile: Profile::High };
            match Encoder::new(&gpu, capture.texture(), &settings) {
                Ok(encoder) => {
                    shot.encoder = true;
                    kit.encoder = Some(encoder);
                }
                Err(error) => shot.fail(lines::encoder_number(&error)),
            }
            kit.capture = Some(capture);
        }
        Err(text) => shot.fail(lines::number_in(&text)),
    }
    kit.gpu = Some(gpu);
    (kit, shot)
}

// Opens the capture again, one try every 100 ms for up to 3 s. The last refusal's number is kept.
fn reopen(kit: &mut Kit, shot: &mut Shot) {
    let (Some(gpu), Some(capture)) = (kit.gpu.as_ref(), kit.capture.as_mut()) else {
        shot.fail(lines::LOST);
        return;
    };
    let until = Instant::now() + REOPEN_MOST;
    loop {
        let last = match capture.open(gpu) {
            Ok(()) => {
                shot.opened = true;
                return;
            }
            Err(error) => lines::source_number(&error),
        };
        if Instant::now() >= until {
            shot.fail(last);
            return;
        }
        thread::sleep(REOPEN_EVERY);
    }
}

// Reads one fresh frame, waiting up to 2 s. Only whether one came is kept: the picture stays on
// the graphics card, in the capture's own texture.
fn read_frame(kit: &mut Kit, shot: &mut Shot) {
    let Some(capture) = kit.capture.as_mut() else { return };
    let until = Instant::now() + FRAME_MOST;
    let mut index = 0u64;
    loop {
        match capture.frame(index) {
            Ok(captured) if captured.fresh => {
                shot.frame = true;
                return;
            }
            Ok(_) => {}
            Err(error) => {
                shot.fail(lines::source_number(&error));
                return;
            }
        }
        if Instant::now() >= until {
            shot.fail(lines::NO_FRESH_FRAME);
            return;
        }
        index += 1;
        thread::sleep(FRAME_EVERY);
    }
}

// Encodes one frame. Only whether it worked is kept: the encoded bytes are dropped here unread.
fn encode_one(kit: &mut Kit, shot: &mut Shot) {
    let Some(encoder) = kit.encoder.as_mut() else { return };
    let mut out = Vec::new();
    match encoder.encode(true, &mut out) {
        Ok(_) => shot.encoded = true,
        Err(error) => shot.fail(lines::encoder_number(&error)),
    }
    drop(out);
}

// ---- The stop threads ----

// What the watcher tells a stop thread to do, over that thread's own channel. The thread does it
// on itself, and says on its answer channel when it is done. No message goes to another thread.
#[derive(Clone, Copy)]
enum Order {
    GiveBack,
    TakeAgain,
}

// The watcher's end of one stop thread.
struct StopLink {
    orders: Sender<Order>,
    done: Receiver<()>,
    held: &'static AtomicU8,
}

impl StopLink {
    fn holds_all(&self) -> bool {
        usize::from(self.held.load(Ordering::SeqCst)) == FORMS.len()
    }

    // Tells the thread what to do and waits until it says it is done, 1 s at most.
    fn order(&self, order: Order) {
        if self.orders.send(order).is_ok() {
            let _ = self.done.recv_timeout(ORDER_MOST);
        }
    }
}

// The stop thread's own end of the same.
struct StopEnds {
    orders: Receiver<Order>,
    done: Sender<()>,
    held: &'static AtomicU8,
    started: Sender<()>,
}

// Starts one stop thread and waits until its first line is written, or it ended.
fn start_stop(name: &'static str, held: &'static AtomicU8, side: fn(StopEnds)) -> (StopLink, Option<JoinHandle<()>>) {
    let (orders_tx, orders_rx) = mpsc::channel::<Order>();
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let (started_tx, started_rx) = mpsc::channel::<()>();
    let ends = StopEnds { orders: orders_rx, done: done_tx, held, started: started_tx };
    let handle = named(name, move || side(ends));
    let _ = started_rx.recv();
    (StopLink { orders: orders_tx, done: done_rx, held }, handle)
}

// One stop thread's forms. `desk` is the desktop its hotkey lines name, `own` the one it is on.
struct Keys {
    desk: Desk,
    on_desktop: bool,
    own: Desk,
    taken: [bool; 4],
    held: &'static AtomicU8,
}

impl Keys {
    // Registers on the calling thread each form it does not hold yet, and writes its hotkey line:
    // which forms it holds now, with Windows' number for each it refused.
    fn take(&mut self, again: bool) {
        let mut errs = [0i64; 4];
        for (at, form) in FORMS.iter().enumerate() {
            if self.taken[at] {
                continue;
            }
            let result = win::register_form(form.id, form.modifiers, VK_BACKSPACE);
            self.taken[at] = result.is_ok();
            errs[at] = err_of(&result);
        }
        self.count();
        write(lines::hotkey(ms(), self.desk, self.on_desktop, self.taken, errs, again));
    }

    // Gives back every form the calling thread holds.
    fn give_back(&mut self) {
        for (at, form) in FORMS.iter().enumerate() {
            if self.taken[at] && win::unregister_form(form.id).is_ok() {
                self.taken[at] = false;
            }
        }
        self.count();
    }

    fn count(&self) {
        let held = self.taken.iter().filter(|taken| **taken).count();
        self.held.store(u8::try_from(held).unwrap_or(u8::MAX), Ordering::SeqCst);
    }

    // 6. Takes this thread's own stop key presses until the probe ends, and logs each with its
    // own desktop, the desktop that shows just then, and its form. It does nothing else with them.
    // Between, it does what the watcher tells it. Then it gives back the forms it holds.
    fn listen(&mut self, orders: &Receiver<Order>, done: &Sender<()>) {
        while !KEYS_DONE.load(Ordering::SeqCst) {
            while let Ok(order) = orders.try_recv() {
                match order {
                    Order::GiveBack => self.give_back(),
                    Order::TakeAgain => self.take(true),
                }
                let _ = done.send(());
            }
            while let Some(id) = win::next_press() {
                if let Some(form) = FORMS.iter().find(|form| usize::try_from(form.id).ok() == Some(id)) {
                    let showing = win::input_desktop_word();
                    write(lines::heard(ms(), self.own, showing, u32::try_from(form.id).unwrap_or(0)));
                }
            }
            thread::sleep(KEYS_EVERY);
        }
        self.give_back();
    }
}

// Stop thread A: stays on the normal desktop. It registers only after B's first line.
fn stop_thread_a(ends: StopEnds) {
    let mut keys = Keys { desk: Desk::Default, on_desktop: true, own: Desk::Default, taken: [false; 4], held: ends.held };
    keys.take(false);
    let _ = ends.started.send(());
    keys.listen(&ends.orders, &ends.done);
}

// Stop thread B: opens the secure desktop by name and moves there as its first act, before any
// other call that could tie it to the desktop it starts on. It registers first of the two.
fn stop_thread_b(ends: StopEnds) {
    let opened = win::open_secure_desktop();
    let moved = match &opened {
        Ok(desktop) => win::move_to(desktop),
        Err(hresult) => Err(*hresult),
    };
    let on_desktop = moved.is_ok();
    if let Err(hresult) = moved {
        write(lines::stop_move(ms(), opened.is_ok(), err(hresult)));
    }
    let own = if on_desktop { Desk::Winlogon } else { Desk::Default };
    let mut keys = Keys { desk: Desk::Winlogon, on_desktop, own, taken: [false; 4], held: ends.held };
    keys.take(false);
    let _ = ends.started.send(());
    keys.listen(&ends.orders, &ends.done);
    drop(opened);
}
