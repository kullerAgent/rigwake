//! The service: what `rigwake-screen.exe --service` decides, as pure code with its tests. Full
//! access, build step 2, Part G.
//!
//! Windows' service manager starts the service as the system, in session 0. It keeps one core
//! running in the session at the PC's screen: a copy of its own token with that session set in
//! it, started as `"<the program's path>" --core` on the PC's own desktop, with System32 as its
//! folder, no handle passed on, and in a job that Windows ends when the service's handle to it
//! closes. It has no way in for any other program, uses no network, takes no word from anyone,
//! reads no file but the folders' check and, when the core stays down, the away file's mark of a
//! lock owed, and writes no file but `service.log`. The one other token it opens is for that mark
//! (stage 3, step 2, Part F, reading 14): the token of the user at the PC's screen, to start the
//! program once as `"<the program's path>" --lock`, in no job, from System32.
//!
//! Every decision is here: the order of the checks, the session a core runs in, when a core is
//! ended, when one is started again and when none is, and every log line. Windows' own calls are
//! in the thin files under `src/local/` (`service.rs`, `token.rs`, `job.rs`, `startas.rs`), built
//! only with inject, and they decide nothing. They come in through [`Host`], which the tests make
//! up.
//!
//! The order at the start: libraries from System32 only and the extension points off, the
//! program's first act (main.rs; build step 3, Part H); the three folders are checked on kept
//! handles before any file is opened, then `service.log` is opened in the log folder and says first
//! how that act went, then the program's own path is compared with the one Windows names. A failed
//! act or check ends the service with nothing started.
//!
//! Restarts (the plan's reading 8): a core that ends by itself, or a start that fails, is a fall.
//! The first fall inside 10 minutes is started again after 2 s, the second after 10 s, the third
//! after 30 s. The fourth inside 10 minutes keeps the core down until Windows' next sign-in notice
//! or a restart of the service, and the log says `core_down`. A core the service ends itself (a
//! change of session, a stop) is no fall.
//!
//! Design: "The service", "Antivirus", "The fence" and the ladder's row "Use the service" in
//! docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md. Plan:
//! docs/superpowers/plans/2026-12-19-rigwake-screen-full-access-step2-system.md, readings 4, 8,
//! 9 and 10, Part G, and "What the skipped proof hands to install 1".

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::folder::Checked;
use crate::log::{LogLine, narrow_line};
use crate::mode::Mode;
use crate::store::Store;

// ---- Times and counts ----

/// A core that fell is started again after 2 s, 10 s, then 30 s.
pub const RESTARTS_MS: [u64; 3] = [2_000, 10_000, 30_000];
/// The falls that count together: those inside the last 10 minutes.
pub const FALLS_WITHIN_MS: u64 = 600_000;
/// The fall that keeps the core down: the fourth inside 10 minutes.
pub const FALLS_DOWN: usize = 4;
/// The most the service waits for Windows before it looks at the clock and the core again.
pub const SLICE: Duration = Duration::from_millis(250);
/// How long a core is waited for once its job is closed, for its exit code.
pub const END_WAIT: Duration = Duration::from_secs(5);

// ---- Windows' numbers ----
// This file is in every build, and the windows library's part for services is not, so Windows'
// numbers are written here with their names.

/// No session at the PC's screen just now (what Windows answers then).
pub const NO_SESSION: u32 = 0xFFFF_FFFF;
/// The kind of session change that is a sign-in (WTS_SESSION_LOGON).
pub const SIGN_IN: u32 = 5;

/// SERVICE_CONTROL_STOP, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN and
/// SERVICE_CONTROL_SESSIONCHANGE.
const CONTROL_STOP: u32 = 1;
const CONTROL_INTERROGATE: u32 = 4;
const CONTROL_SHUTDOWN: u32 = 5;
const CONTROL_SESSION_CHANGE: u32 = 14;
/// SERVICE_ACCEPT_STOP, SERVICE_ACCEPT_SHUTDOWN and SERVICE_ACCEPT_SESSIONCHANGE.
const ACCEPT_STOP: u32 = 1;
const ACCEPT_SHUTDOWN: u32 = 4;
const ACCEPT_SESSION_CHANGE: u32 = 128;
/// What the running service takes from Windows: a stop, the PC's shutdown and a session change.
pub const ACCEPTS: u32 = ACCEPT_STOP | ACCEPT_SHUTDOWN | ACCEPT_SESSION_CHANGE;
/// NO_ERROR, and ERROR_CALL_NOT_IMPLEMENTED for a control the service does not take.
const TAKEN: u32 = 0;
const NOT_TAKEN: u32 = 120;
/// SERVICE_STOPPED, SERVICE_STOP_PENDING and SERVICE_RUNNING.
const STATE_STOPPED: u32 = 1;
const STATE_STOP_PENDING: u32 = 3;
const STATE_RUNNING: u32 = 4;
/// ERROR_SERVICE_SPECIFIC_ERROR: the service's own exit code says why it ended.
const SERVICE_SPECIFIC_ERROR: u32 = 1066;
/// How long Windows is told a stop may take: more than END_WAIT.
const STOP_WAIT_MS: u32 = 10_000;

/// What Windows tells the service, as it takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Stop,
    /// The PC shuts down.
    Shutdown,
    /// A session changed, with Windows' kind of change.
    Session(u32),
}

/// Windows' control as the service takes it. None for one it does not take, or one it only
/// answers (the question whether it still runs).
pub fn control(code: u32, kind: u32) -> Option<Control> {
    match code {
        CONTROL_STOP => Some(Control::Stop),
        CONTROL_SHUTDOWN => Some(Control::Shutdown),
        CONTROL_SESSION_CHANGE => Some(Control::Session(kind)),
        _ => None,
    }
}

/// The service's answer to Windows' control: taken, or not taken.
pub fn answer(code: u32) -> u32 {
    match code {
        CONTROL_STOP | CONTROL_SHUTDOWN | CONTROL_SESSION_CHANGE | CONTROL_INTERROGATE => TAKEN,
        _ => NOT_TAKEN,
    }
}

/// Why the service ended, as its own exit code for Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// Stopped by Windows, or for the PC's shutdown.
    Stopped,
    /// ProgramData could not be read, or a folder failed its check: nothing was opened.
    Folder,
    /// The folders passed, but service.log could not be opened.
    Log,
    /// The program is not the one under Program Files as Windows names it.
    Place,
    /// Its first act failed: libraries from System32 only and the extension points off.
    Narrow,
}

impl End {
    /// The service's own exit code: 0 when stopped.
    pub fn code(self) -> u32 {
        match self {
            End::Stopped => 0,
            End::Folder => 3,
            End::Log => 4,
            End::Place => 5,
            End::Narrow => 6,
        }
    }
}

/// The state the service tells Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    Stopping,
    Stopped(End),
}

/// The numbers of the status the service tells Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub state: u32,
    pub accepts: u32,
    pub exit: u32,
    pub specific: u32,
    pub checkpoint: u32,
    pub wait_ms: u32,
}

/// The status for a state. Only the running service takes controls.
pub fn status(state: State) -> Status {
    let none = Status { state: STATE_RUNNING, accepts: 0, exit: 0, specific: 0, checkpoint: 0, wait_ms: 0 };
    match state {
        State::Running => Status { accepts: ACCEPTS, ..none },
        State::Stopping => Status { state: STATE_STOP_PENDING, checkpoint: 1, wait_ms: STOP_WAIT_MS, ..none },
        State::Stopped(end) => {
            let specific = end.code();
            let exit = if specific == 0 { 0 } else { SERVICE_SPECIFIC_ERROR };
            Status { state: STATE_STOPPED, exit, specific, ..none }
        }
    }
}

/// Windows' error number in an HRESULT, as the windows library gives a failed call: the number
/// for an error of Windows' own kind, the HRESULT's bits otherwise.
pub fn win32_number(hresult: i32) -> u32 {
    let bits = u32::from_ne_bytes(hresult.to_ne_bytes());
    if bits & 0xFFFF_0000 == 0x8007_0000 { bits & 0xFFFF } else { bits }
}

/// The session at the PC's screen, from Windows' answer. None when there is none. Session 0 is
/// the services' own, where nobody sits, so it is none too.
pub fn console_of(raw: u32) -> Option<u32> {
    (raw != NO_SESSION && raw != 0).then_some(raw)
}

// ---- The place ----

/// The program's path under Program Files as Windows names it.
pub fn program_path(program_files: &Path) -> PathBuf {
    program_files.join("RigWake").join("Screen").join("rigwake-screen.exe")
}

/// Whether the program runs from its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Ok,
    /// Its own path is not the program's path under Program Files.
    Other,
    /// Its own path, Program Files or System32 could not be read.
    Unread,
}

impl Place {
    pub fn word(self) -> &'static str {
        match self {
            Place::Ok => "ok",
            Place::Other => "other",
            Place::Unread => "unread",
        }
    }
}

/// Judges the program's place: its own path must be the program's path under Program Files, both
/// full paths, the same but for the case of letters, which Windows' file names do not tell apart.
/// System32, the core's folder, must be read too.
pub fn place(own: Option<&Path>, program_files: Option<&Path>, system32: Option<&Path>) -> Place {
    let (Some(own), Some(program_files), Some(system32)) = (own, program_files, system32) else {
        return Place::Unread;
    };
    if !own.is_absolute() || !program_files.is_absolute() || !system32.is_absolute() {
        return Place::Unread;
    }
    let expected = program_path(program_files);
    match (own.to_str(), expected.to_str()) {
        (Some(own), Some(expected)) if own.eq_ignore_ascii_case(expected) => Place::Ok,
        _ => Place::Other,
    }
}

/// The core's command line: the program's path in quotes, then its one word.
pub fn core_line(program: &Path) -> OsString {
    let mut line = OsString::from("\"");
    line.push(program.as_os_str());
    line.push("\" ");
    line.push(Mode::Core.word());
    line
}

/// Stage 3, step 2, Part F (reading 14): the line of the one start that locks the PC when the core
/// stays down with a lock owed: the program's own path in quotes, then `--lock`, and nothing else.
pub fn lock_line(program: &Path) -> OsString {
    let mut line = OsString::from("\"");
    line.push(program.as_os_str());
    line.push("\" ");
    line.push(Mode::Lock.word());
    line
}

// ---- The words of the log ----

/// The step of a core's start, in its order. `None` when it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    None,
    /// The service's own token copied.
    Token,
    /// The session set in the copy.
    Session,
    /// The job made.
    Job,
    /// The start itself.
    Start,
}

impl Step {
    pub fn word(self) -> &'static str {
        match self {
            Step::None => "none",
            Step::Token => "token",
            Step::Session => "session",
            Step::Job => "job",
            Step::Start => "start",
        }
    }
}

/// Who ended a core: itself, or the service for a change of session, a stop or the shutdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    Itself,
    Session,
    Stop,
    Shutdown,
}

impl By {
    pub fn word(self) -> &'static str {
        match self {
            By::Itself => "itself",
            By::Session => "session",
            By::Stop => "stop",
            By::Shutdown => "shutdown",
        }
    }
}

/// The word of `service_stop` when the place is wrong.
const STOP_PLACE: &str = "place";
/// And when the first act failed.
const STOP_NARROW: &str = "narrow";

fn line(event: &'static str, fields: Vec<(&'static str, Value)>) -> LogLine {
    LogLine { event, fields }
}

/// `service_start`: the helper's version, the service's own session (0 when Windows started it) or
/// null when it could not be read, and whether it runs as the system (Part H). Never the account.
pub fn service_start_line(session: Option<u32>, system: bool) -> LogLine {
    line(
        "service_start",
        vec![("version", env!("CARGO_PKG_VERSION").into()), ("session", session.into()), ("system", system.into())],
    )
}

/// `place`: whether the program runs from its place.
pub fn place_line(place: Place) -> LogLine {
    line("place", vec![("ok", (place == Place::Ok).into()), ("why", place.word().into())])
}

/// `console`: the session at the PC's screen as the service starts, or null.
pub fn console_line(console: Option<u32>) -> LogLine {
    line("console", vec![("session", console.into())])
}

/// `session_change`: Windows' kind of change, and the session at the PC's screen after it.
pub fn session_change_line(kind: u32, console: Option<u32>) -> LogLine {
    line("session_change", vec![("kind", kind.into()), ("console", console.into())])
}

/// `core_start`: the start's number in this run, its session, and how it went: the step that
/// failed and Windows' number, or `none` and 0.
pub fn core_start_line(n: u32, session: u32, result: Result<(), (Step, u32)>) -> LogLine {
    let (step, err) = match result {
        Ok(()) => (Step::None, 0),
        Err(failed) => failed,
    };
    line(
        "core_start",
        vec![
            ("n", n.into()),
            ("session", session.into()),
            ("ok", result.is_ok().into()),
            ("step", step.word().into()),
            ("err", err.into()),
        ],
    )
}

/// `core_end`: the core's exit code (null when it could not be read), how long it ran, and who
/// ended it.
pub fn core_end_line(code: Option<u32>, ran_s: u64, by: By) -> LogLine {
    line("core_end", vec![("code", code.into()), ("ran_s", ran_s.into()), ("by", by.word().into())])
}

/// `core_down`: the falls inside 10 minutes that keep the core down.
pub fn core_down_line(falls: usize) -> LogLine {
    line("core_down", vec![("falls", falls.into()), ("within_s", (FALLS_WITHIN_MS / 1000).into())])
}

/// `lock_start`: how the start of `--lock` went, with Windows' number when it failed (0 when not).
pub fn lock_start_line(result: Result<(), u32>) -> LogLine {
    line("lock_start", vec![("ok", result.is_ok().into()), ("err", result.err().unwrap_or(0).into())])
}

/// `service_stop`: why the service ends.
pub fn service_stop_line(by: &'static str) -> LogLine {
    line("service_stop", vec![("by", by.into())])
}

// ---- The machine ----

/// What happens, as the machine takes it. Times are in ms since the service started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The checks passed: the service begins, with the session at the PC's screen.
    Began { console: Option<u32>, now: u64 },
    /// Windows told of a session change; the session at the PC's screen after it.
    Session { kind: u32, console: Option<u32>, now: u64 },
    /// A start ordered was tried in `session`: it runs, or the step that failed and Windows' number.
    Started { session: u32, result: Result<(), (Step, u32)>, now: u64 },
    /// The core ended, by itself or because the service ended it; its exit code if read.
    Ended { code: Option<u32>, now: u64 },
    /// Nothing happened: the time.
    Tick { now: u64 },
    /// Windows stops the service, or the PC shuts down.
    Stop { by: By, now: u64 },
}

/// What the machine orders.
#[derive(Debug, Clone, PartialEq)]
pub enum Order {
    /// Start a core in this session.
    Start { session: u32 },
    /// End the core: close its job.
    End,
    /// Write this line in service.log.
    Log(LogLine),
    /// Stage 3, step 2, Part F: the core stays down. If the away file marks a lock owed (or can't be
    /// read), start `--lock` once in this session, with the token of the user at the PC's screen.
    Lock { session: u32 },
}

/// The core that runs: its session, and since when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Running {
    session: u32,
    since: u64,
}

/// The service's state: which core runs, the falls, and whether it is stopping.
#[derive(Debug, Default)]
pub struct Machine {
    /// The starts tried in this run.
    tries: u32,
    /// The session at the PC's screen, as last read.
    console: Option<u32>,
    /// A start is ordered and its answer not in.
    starting: bool,
    core: Option<Running>,
    /// The service ended the core, for this reason, and its end is not in.
    ending: Option<By>,
    /// When each fall inside the last 10 minutes came.
    falls: Vec<u64>,
    /// No start before this time.
    due: Option<u64>,
    /// Four falls inside 10 minutes: no start until a sign-in.
    down: bool,
    /// Windows stops the service.
    stop: Option<By>,
    /// The service is done: nothing more is ordered.
    done: bool,
}

impl Machine {
    /// A new run: no core, no falls.
    pub fn new() -> Machine {
        Machine::default()
    }

    /// The machine's orders for one event, in their order.
    pub fn on(&mut self, event: Event) -> Vec<Order> {
        let mut orders = Vec::new();
        if self.done {
            return orders;
        }
        match event {
            Event::Began { console, now } => {
                self.console = console;
                orders.push(Order::Log(console_line(console)));
                self.try_start(now, &mut orders);
            }
            Event::Session { kind, console, now } => {
                self.console = console;
                orders.push(Order::Log(session_change_line(kind, console)));
                // A sign-in lifts the stay down, and the falls count afresh.
                if kind == SIGN_IN {
                    self.falls.clear();
                    self.down = false;
                }
                if let Some(core) = self.core {
                    if self.ending.is_none() && console != Some(core.session) {
                        self.ending = Some(By::Session);
                        orders.push(Order::End);
                    }
                }
                self.try_start(now, &mut orders);
            }
            Event::Started { session, result, now } => {
                self.starting = false;
                orders.push(Order::Log(core_start_line(self.tries, session, result)));
                match result {
                    Ok(()) => self.core = Some(Running { session, since: now }),
                    // A start that failed is a fall: nothing is tried another way.
                    Err(_) => self.fall(now, &mut orders),
                }
            }
            Event::Ended { code, now } => {
                let Some(core) = self.core.take() else {
                    return orders;
                };
                let by = self.ending.take().unwrap_or(By::Itself);
                orders.push(Order::Log(core_end_line(code, now.saturating_sub(core.since) / 1000, by)));
                if by == By::Itself {
                    self.fall(now, &mut orders);
                }
                if let Some(stop) = self.stop {
                    self.finish(stop, &mut orders);
                } else {
                    self.try_start(now, &mut orders);
                }
            }
            Event::Tick { now } => self.try_start(now, &mut orders),
            Event::Stop { by, now: _ } => {
                if self.stop.is_some() {
                    return orders;
                }
                self.stop = Some(by);
                match (self.core, self.ending) {
                    (Some(_), None) => {
                        self.ending = Some(by);
                        orders.push(Order::End);
                    }
                    // The core's end is on its way: the stop is said after it.
                    (Some(_), Some(_)) => {}
                    (None, _) => self.finish(by, &mut orders),
                }
            }
        }
        orders
    }

    /// Orders a start when one may be: no core, none on its way, a session at the PC's screen,
    /// not down, not stopping, and the wait after a fall over.
    fn try_start(&mut self, now: u64, orders: &mut Vec<Order>) {
        if self.stop.is_some() || self.down || self.starting || self.core.is_some() || self.ending.is_some() {
            return;
        }
        let Some(session) = self.console else {
            return;
        };
        if self.due.is_some_and(|due| now < due) {
            return;
        }
        self.due = None;
        self.starting = true;
        self.tries += 1;
        orders.push(Order::Start { session });
    }

    /// A fall: the next start waits 2 s, 10 s or 30 s after it; the fourth inside 10 minutes
    /// keeps the core down.
    fn fall(&mut self, now: u64, orders: &mut Vec<Order>) {
        self.falls.retain(|&at| now.saturating_sub(at) < FALLS_WITHIN_MS);
        self.falls.push(now);
        let falls = self.falls.len();
        if falls >= FALLS_DOWN {
            self.down = true;
            self.due = None;
            orders.push(Order::Log(core_down_line(falls)));
            // Reading 14: a lock owed is paid now, since no core will pay it.
            if let Some(session) = self.console {
                orders.push(Order::Lock { session });
            }
        } else {
            self.due = Some(now + RESTARTS_MS[falls - 1]);
        }
    }

    /// The service ends: said once, and nothing is ordered after it.
    fn finish(&mut self, by: By, orders: &mut Vec<Order>) {
        orders.push(Order::Log(service_stop_line(by.word())));
        self.done = true;
    }

    /// How long the service may wait for Windows before it tells the machine the time again.
    pub fn wait(&self, now: u64) -> Duration {
        match self.due {
            Some(due) if due > now => SLICE.min(Duration::from_millis(due - now)),
            _ => SLICE,
        }
    }

    /// The service is done.
    pub fn done(&self) -> bool {
        self.done
    }
}

// ---- The service's run ----

/// Windows, as the service uses it. The installed build's is in `src/local/service.rs`: each
/// method one thin call. The tests make one up.
pub trait Host {
    /// What keeps the three folders open while the service runs.
    type Kept;
    /// A copy of the service's own token.
    type Token;
    /// The job a core runs in.
    type Job;
    /// A started core, with its job.
    type Core;

    /// How the service's first act went, done before this run. Err: Windows' number.
    fn narrowed(&mut self) -> Result<(), u32>;
    /// ProgramData as Windows names it.
    fn program_data(&mut self) -> Option<PathBuf>;
    /// The three folders under it checked on kept handles, each after the one it sits in.
    fn check(&mut self, program_data: &Path) -> Checked<Self::Kept>;
    /// Opens service.log to add to it. True when it is open.
    fn open_log(&mut self, file: &Path) -> bool;
    /// Writes one line in service.log.
    fn log(&mut self, line: LogLine);
    /// The service's own session.
    fn session(&mut self) -> Option<u32>;
    /// Whether the service runs as the system: its own token's account against the system's id.
    fn system(&mut self) -> bool;
    /// The program's own path.
    fn own_path(&mut self) -> Option<PathBuf>;
    /// Program Files and System32 as Windows names them.
    fn program_files(&mut self) -> Option<PathBuf>;
    fn system32(&mut self) -> Option<PathBuf>;
    /// Windows' answer for the session at the PC's screen.
    fn console(&mut self) -> u32;
    /// A copy of the service's own token. Err: Windows' number.
    fn copy_token(&mut self) -> Result<Self::Token, u32>;
    /// Sets the session in the copy.
    fn set_session(&mut self, token: &Self::Token, session: u32) -> Result<(), u32>;
    /// A new job, which ends everything in it when its handle closes.
    fn make_job(&mut self) -> Result<Self::Job, u32>;
    /// Starts the program with the copy, in the job, on the PC's own desktop, with no handle
    /// passed on.
    fn launch(&mut self, token: &Self::Token, job: Self::Job, program: &Path, line: &OsStr, folder: &Path) -> Result<Self::Core, u32>;
    /// The core's exit code if it has ended (None inside when it could not be read).
    fn ended(&mut self, core: &Self::Core) -> Option<Option<u32>>;
    /// Ends the core by closing its job, and waits a little for its exit code.
    fn end(&mut self, core: Self::Core) -> Option<u32>;
    /// Windows' next control, waiting at most `wait`.
    fn next(&mut self, wait: Duration) -> Option<Control>;
    /// The time, in ms since the service started.
    fn now(&mut self) -> u64;
    /// Tells Windows the service is stopping.
    fn stopping(&mut self);
    /// Part F: whether the away file in `store` marks a lock owed (`Store::read_owed`). It only reads.
    fn owed(&mut self, store: &Store) -> Option<bool>;
    /// Part F: starts `line` once in `session` with the token of the user signed in there, in no
    /// job, and does not wait for it.
    fn lock_start(&mut self, session: u32, program: &Path, line: &OsStr, folder: &Path) -> Result<(), u32>;
}

/// The service's whole run, from its checks to its end. The folders stay held until it returns.
pub fn serve<H: Host>(host: &mut H) -> End {
    // The folders first, on kept handles, before any file is opened.
    let Some(program_data) = host.program_data() else {
        return End::Folder;
    };
    let checked = host.check(&program_data);
    let folders = checked.lines();
    let Some(_kept) = checked.into_kept() else {
        return End::Folder;
    };
    let Ok(store) = Store::installed_under(&program_data) else {
        return End::Folder;
    };
    if !host.open_log(&store.service_log_file()) {
        return End::Log;
    }
    // The first act, from before this run: said first, now that there is a log. Failed, it ends the
    // service here.
    let narrowed = host.narrowed();
    host.log(narrow_line(Mode::Service, narrowed));
    if narrowed.is_err() {
        host.log(service_stop_line(STOP_NARROW));
        return End::Narrow;
    }
    let session = host.session();
    let system = host.system();
    host.log(service_start_line(session, system));
    for line in folders {
        host.log(line);
    }

    // The place: the program under Program Files as Windows names it, and System32 for the core.
    let own = host.own_path();
    let program_files = host.program_files();
    let system32 = host.system32();
    let judged = place(own.as_deref(), program_files.as_deref(), system32.as_deref());
    host.log(place_line(judged));
    let (Place::Ok, Some(program_files), Some(folder)) = (judged, program_files, system32) else {
        host.log(service_stop_line(STOP_PLACE));
        return End::Place;
    };
    let program = program_path(&program_files);
    let start = Launch { line: core_line(&program), lock_line: lock_line(&program), program, folder, store };

    let mut machine = Machine::new();
    let mut core = None;
    let console = console_of(host.console());
    let now = host.now();
    feed(host, &mut machine, &mut core, &start, Event::Began { console, now });
    while !machine.done() {
        if let Some(code) = core.as_ref().and_then(|running| host.ended(running)) {
            // Its job goes with it: nothing the core started stays.
            core = None;
            let now = host.now();
            feed(host, &mut machine, &mut core, &start, Event::Ended { code, now });
            continue;
        }
        let wait = machine.wait(host.now());
        let event = match host.next(wait) {
            Some(Control::Stop) => {
                host.stopping();
                Event::Stop { by: By::Stop, now: host.now() }
            }
            Some(Control::Shutdown) => {
                host.stopping();
                Event::Stop { by: By::Shutdown, now: host.now() }
            }
            Some(Control::Session(kind)) => Event::Session { kind, console: console_of(host.console()), now: host.now() },
            None => Event::Tick { now: host.now() },
        };
        feed(host, &mut machine, &mut core, &start, event);
    }
    End::Stopped
}

/// What every core is started with: the program, its line and its folder; and the line of the one
/// `--lock` start, and the installed folder whose away file says whether it is owed.
struct Launch {
    program: PathBuf,
    line: OsString,
    folder: PathBuf,
    lock_line: OsString,
    store: Store,
}

/// Gives the machine one event and carries out its orders, and those of the events they bring,
/// in their order.
fn feed<H: Host>(host: &mut H, machine: &mut Machine, core: &mut Option<H::Core>, start: &Launch, first: Event) {
    let mut events = vec![first];
    while !events.is_empty() {
        let event = events.remove(0);
        for order in machine.on(event) {
            match order {
                Order::Log(line) => host.log(line),
                Order::Start { session } => {
                    let result = match launch(host, session, start) {
                        Ok(started) => {
                            *core = Some(started);
                            Ok(())
                        }
                        Err(failed) => Err(failed),
                    };
                    events.push(Event::Started { session, result, now: host.now() });
                }
                Order::End => {
                    if let Some(running) = core.take() {
                        let code = host.end(running);
                        events.push(Event::Ended { code, now: host.now() });
                    }
                }
                // A file that can't be read counts as owed: a lock only takes access away.
                Order::Lock { session } => {
                    if host.owed(&start.store).unwrap_or(true) {
                        let result = host.lock_start(session, &start.program, &start.lock_line, &start.folder);
                        host.log(lock_start_line(result));
                    }
                }
            }
        }
    }
}

/// One start, each step once and in its order: the service's own token copied, the session set
/// in the copy, a job made, the start. The first step that fails ends it, and nothing is tried
/// another way.
fn launch<H: Host>(host: &mut H, session: u32, start: &Launch) -> Result<H::Core, (Step, u32)> {
    let token = host.copy_token().map_err(|err| (Step::Token, err))?;
    host.set_session(&token, session).map_err(|err| (Step::Session, err))?;
    let job = host.make_job().map_err(|err| (Step::Job, err))?;
    host.launch(&token, job, &start.program, &start.line, &start.folder).map_err(|err| (Step::Start, err))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::{self, Kind, Look, Reader, Which};
    use crate::store::TempFolder;
    use std::cell::Cell;
    use std::collections::VecDeque;

    /// The plan's lists in exact form, as Windows writes them with the owner and the group.
    const CLOSED_TEXT: &str = "O:BAG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
    const LOG_TEXT: &str = "O:BAG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
    /// The same with Users as the owner.
    const USERS_OWN: &str = "O:BUG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
    /// Made-up places.
    const PROGRAM_DATA: &str = r"C:\Example\ProgramData";
    const PROGRAM_FILES: &str = r"C:\Example\Program Files";
    const SYSTEM32: &str = r"C:\Example\Windows\System32";

    /// Made-up folders: all three pass, but `bad`.
    struct Folders {
        bad: Option<Which>,
    }

    impl Reader for Folders {
        type Kept = ();

        fn read(&mut self, path: &Path) -> (Look, Option<()>) {
            let which = Which::ALL.into_iter().find(|which| which.path(Path::new(PROGRAM_DATA)) == path).expect("one of the three");
            let text = match which {
                _ if Some(which) == self.bad => USERS_OWN,
                Which::Log => LOG_TEXT,
                Which::RigWake | Which::Screen => CLOSED_TEXT,
            };
            (Look { kind: Kind::Folder, text: Some(text.into()) }, Some(()))
        }
    }

    /// A made-up core: its number, its session, and when it ends by itself.
    struct Core {
        id: u32,
        ends_at: Option<u64>,
    }

    /// A made-up Windows: a clock, the session at the screen, the controls to come, and how
    /// each core does.
    struct Fake {
        narrowed: Result<(), u32>,
        now: u64,
        console: u32,
        /// At this time, this control, and the session at the screen from then on.
        script: VecDeque<(u64, Control, Option<u32>)>,
        /// For each core started in turn: how long it runs before it ends by itself (None: until
        /// it is ended).
        runs: VecDeque<Option<u64>>,
        /// Every start fails at this step, with this number.
        fails: Option<(Step, u32)>,
        bad_folder: Option<Which>,
        program_data: Option<PathBuf>,
        log_opens: bool,
        own: Option<PathBuf>,
        program_files: Option<PathBuf>,
        system32: Option<PathBuf>,
        log_file: Option<PathBuf>,
        lines: Vec<LogLine>,
        calls: Vec<String>,
        /// When each core was started, and in which session.
        starts: Vec<(u64, u32)>,
        /// What each start was given: the program, its line and its folder.
        given: Vec<(PathBuf, OsString, PathBuf)>,
        stopping: u32,
        cores: u32,
        /// Part F: what the away file says of the lock owed (None: it can't be read), unless `away`
        /// holds a real one to read; the away files the service asked about; and each `--lock`
        /// started: its session, program, line and folder, failing with this number if set.
        owed: Option<bool>,
        away: Option<Store>,
        owed_from: Vec<PathBuf>,
        locks: Vec<(u32, PathBuf, OsString, PathBuf)>,
        lock_fails: Option<u32>,
    }

    impl Fake {
        fn new(console: u32) -> Fake {
            Fake {
                narrowed: Ok(()),
                now: 0,
                console,
                script: VecDeque::new(),
                runs: VecDeque::new(),
                fails: None,
                bad_folder: None,
                program_data: Some(PROGRAM_DATA.into()),
                log_opens: true,
                own: Some(program_path(Path::new(PROGRAM_FILES))),
                program_files: Some(PROGRAM_FILES.into()),
                system32: Some(SYSTEM32.into()),
                log_file: None,
                lines: Vec::new(),
                calls: Vec::new(),
                starts: Vec::new(),
                given: Vec::new(),
                stopping: 0,
                cores: 0,
                owed: Some(false),
                away: None,
                owed_from: Vec::new(),
                locks: Vec::new(),
                lock_fails: None,
            }
        }

        /// At `at`, Windows sends `control`; with Some, the session at the screen is that from then on.
        fn at(mut self, at: u64, control: Control, console: Option<u32>) -> Fake {
            self.script.push_back((at, control, console));
            self
        }

        fn stop_at(self, at: u64) -> Fake {
            self.at(at, Control::Stop, None)
        }

        fn runs(mut self, runs: &[Option<u64>]) -> Fake {
            self.runs = runs.iter().copied().collect();
            self
        }

        fn events(&self) -> Vec<&'static str> {
            self.lines.iter().map(|line| line.event).collect()
        }

        fn lines_of(&self, event: &str) -> Vec<&LogLine> {
            self.lines.iter().filter(|line| line.event == event).collect()
        }

        fn fail_at(&self, step: Step) -> Result<(), u32> {
            match self.fails {
                Some((failing, err)) if failing == step => Err(err),
                _ => Ok(()),
            }
        }
    }

    impl Host for Fake {
        type Kept = ();
        type Token = Cell<u32>;
        type Job = ();
        type Core = Core;

        fn narrowed(&mut self) -> Result<(), u32> {
            self.narrowed
        }

        fn program_data(&mut self) -> Option<PathBuf> {
            self.program_data.clone()
        }

        fn check(&mut self, program_data: &Path) -> Checked<()> {
            folder::check(&mut Folders { bad: self.bad_folder }, program_data)
        }

        fn open_log(&mut self, file: &Path) -> bool {
            self.log_file = Some(file.to_path_buf());
            self.log_opens
        }

        fn log(&mut self, line: LogLine) {
            assert!(self.log_opens && self.log_file.is_some(), "a line before the log is open: {line:?}");
            self.lines.push(line);
        }

        fn session(&mut self) -> Option<u32> {
            Some(0)
        }

        fn system(&mut self) -> bool {
            true
        }

        fn own_path(&mut self) -> Option<PathBuf> {
            self.own.clone()
        }

        fn program_files(&mut self) -> Option<PathBuf> {
            self.program_files.clone()
        }

        fn system32(&mut self) -> Option<PathBuf> {
            self.system32.clone()
        }

        fn console(&mut self) -> u32 {
            self.console
        }

        fn copy_token(&mut self) -> Result<Cell<u32>, u32> {
            self.calls.push("token".into());
            self.fail_at(Step::Token).map(|()| Cell::new(0))
        }

        fn set_session(&mut self, token: &Cell<u32>, session: u32) -> Result<(), u32> {
            self.calls.push(format!("session {session}"));
            self.fail_at(Step::Session)?;
            token.set(session);
            Ok(())
        }

        fn make_job(&mut self) -> Result<(), u32> {
            self.calls.push("job".into());
            self.fail_at(Step::Job)
        }

        fn launch(&mut self, token: &Cell<u32>, _job: (), program: &Path, line: &OsStr, folder: &Path) -> Result<Core, u32> {
            self.calls.push("start".into());
            self.fail_at(Step::Start)?;
            self.cores += 1;
            self.starts.push((self.now, token.get()));
            self.given.push((program.to_path_buf(), line.to_os_string(), folder.to_path_buf()));
            let runs = self.runs.pop_front().flatten();
            Ok(Core { id: self.cores, ends_at: runs.map(|ms| self.now + ms) })
        }

        fn ended(&mut self, core: &Core) -> Option<Option<u32>> {
            core.ends_at.filter(|&at| self.now >= at).map(|_| Some(1))
        }

        fn end(&mut self, core: Core) -> Option<u32> {
            self.calls.push(format!("end {}", core.id));
            Some(1)
        }

        fn next(&mut self, wait: Duration) -> Option<Control> {
            let wait = u64::try_from(wait.as_millis()).unwrap();
            assert!(wait > 0 && wait <= 250, "{wait}");
            assert!(self.now < 100_000_000, "the run never ended");
            match self.script.front().copied() {
                Some((at, control, console)) if at <= self.now + wait => {
                    self.script.pop_front();
                    self.now = self.now.max(at);
                    if let Some(console) = console {
                        self.console = console;
                    }
                    Some(control)
                }
                _ => {
                    self.now += wait;
                    None
                }
            }
        }

        fn now(&mut self) -> u64 {
            self.now
        }

        fn stopping(&mut self) {
            self.stopping += 1;
        }

        fn owed(&mut self, store: &Store) -> Option<bool> {
            self.owed_from.push(store.away_file());
            match &self.away {
                Some(away) => away.read_owed(),
                None => self.owed,
            }
        }

        fn lock_start(&mut self, session: u32, program: &Path, line: &OsStr, folder: &Path) -> Result<(), u32> {
            self.locks.push((session, program.to_path_buf(), line.to_os_string(), folder.to_path_buf()));
            self.lock_fails.map_or(Ok(()), Err)
        }
    }

    /// Four falls inside 10 minutes from 0: the core stays down from 46 s.
    fn falling(console: u32) -> Fake {
        Fake::new(console).runs(&[Some(1_000), Some(1_000), Some(1_000), Some(1_000), None]).stop_at(120_000)
    }

    fn field(line: &LogLine, name: &str) -> Value {
        line.fields.iter().find(|(field, _)| *field == name).unwrap_or_else(|| panic!("{name} in {line:?}")).1.clone()
    }

    /// The calls of one start that went through.
    fn one_start(session: u32) -> Vec<String> {
        vec!["token".into(), format!("session {session}"), "job".into(), "start".into()]
    }

    #[test]
    fn at_its_start_with_a_session_at_the_screen_it_starts_one_core_there() {
        let mut fake = Fake::new(1).stop_at(5_000);
        assert_eq!(serve(&mut fake), End::Stopped);
        // The log is opened in the log folder, only after the folders passed.
        assert_eq!(fake.log_file, Some(PathBuf::from(r"C:\Example\ProgramData\RigWake\Screen\log\service.log")));
        assert_eq!(
            fake.events(),
            ["narrow", "service_start", "folder", "folder", "folder", "place", "console", "core_start", "core_end", "service_stop"]
        );
        assert_eq!(fake.lines[0].fields, [("mode", Value::from("service")), ("ok", Value::from(true)), ("err", Value::from(0))]);
        assert_eq!(field(fake.lines_of("console")[0], "session"), 1);
        let start = fake.lines_of("core_start")[0];
        assert_eq!((field(start, "n"), field(start, "session"), field(start, "ok")), (Value::from(1), Value::from(1), Value::from(true)));
        assert_eq!((field(start, "step"), field(start, "err")), (Value::from("none"), Value::from(0)));
        // One core, there, at once: its own token copied, the session set, a job, the start.
        assert_eq!(fake.starts, [(0, 1)]);
        let mut calls = one_start(1);
        calls.push("end 1".into());
        assert_eq!(fake.calls, calls);
        // The program under Program Files as Windows names it, in quotes, with its one word, and
        // System32 as its folder.
        let program = PathBuf::from(r"C:\Example\Program Files\RigWake\Screen\rigwake-screen.exe");
        assert_eq!(
            fake.given,
            [(program, OsString::from(r#""C:\Example\Program Files\RigWake\Screen\rigwake-screen.exe" --core"#), PathBuf::from(SYSTEM32))]
        );
    }

    #[test]
    fn with_no_session_at_the_screen_it_starts_none() {
        for none in [NO_SESSION, 0] {
            let mut fake = Fake::new(none).at(2_000, Control::Session(2), Some(NO_SESSION)).stop_at(5_000);
            assert_eq!(serve(&mut fake), End::Stopped);
            assert!(fake.calls.is_empty(), "{:?}", fake.calls);
            assert_eq!(field(fake.lines_of("console")[0], "session"), Value::Null);
            assert_eq!(field(fake.lines_of("session_change")[0], "console"), Value::Null);
            assert!(fake.lines_of("core_start").is_empty());
        }
        // A session at the screen later: a core there then.
        let mut fake = Fake::new(NO_SESSION).at(2_000, Control::Session(1), Some(3)).stop_at(5_000);
        serve(&mut fake);
        assert_eq!(fake.starts, [(2_000, 3)]);
    }

    #[test]
    fn a_change_to_another_session_ends_the_core_and_starts_one_there() {
        let mut fake = Fake::new(1).at(3_000, Control::Session(1), Some(2)).stop_at(6_000);
        serve(&mut fake);
        assert_eq!(fake.starts, [(0, 1), (3_000, 2)]);
        let mut calls = one_start(1);
        calls.push("end 1".into());
        calls.extend(one_start(2));
        calls.push("end 2".into());
        assert_eq!(fake.calls, calls);
        let ends = fake.lines_of("core_end");
        assert_eq!((field(ends[0], "by"), field(ends[0], "ran_s")), (Value::from("session"), Value::from(3)));
        assert_eq!(field(ends[1], "by"), "stop");
        let change = fake.lines_of("session_change")[0];
        assert_eq!((field(change, "kind"), field(change, "console")), (Value::from(1), Value::from(2)));
        assert_eq!(field(fake.lines_of("core_start")[1], "n"), 2);
        // To no session: the core is ended and none started until one is there.
        let mut fake = Fake::new(1).at(3_000, Control::Session(2), Some(NO_SESSION)).at(4_000, Control::Session(1), Some(1)).stop_at(6_000);
        serve(&mut fake);
        assert_eq!(fake.starts, [(0, 1), (4_000, 1)]);
        // An ended core is no fall: no wait before the next.
        assert!(fake.lines_of("core_down").is_empty());
    }

    #[test]
    fn a_change_that_keeps_the_session_starts_nothing() {
        // A lock, an unlock and a sign-in in the same session.
        let mut fake = Fake::new(1)
            .at(1_000, Control::Session(7), Some(1))
            .at(2_000, Control::Session(8), Some(1))
            .at(3_000, Control::Session(SIGN_IN), Some(1))
            .stop_at(5_000);
        serve(&mut fake);
        assert_eq!(fake.starts, [(0, 1)]);
        assert_eq!(fake.lines_of("session_change").len(), 3);
        let mut calls = one_start(1);
        calls.push("end 1".into());
        assert_eq!(fake.calls, calls);
    }

    #[test]
    fn a_fallen_core_is_started_after_2_10_and_30_s() {
        let mut fake = Fake::new(1).runs(&[Some(1_000), Some(1_000), Some(1_000), None]).stop_at(50_000);
        serve(&mut fake);
        // Falls at 1 s, 4 s and 15 s: started again 2 s, 10 s and 30 s after each.
        assert_eq!(fake.starts, [(0, 1), (3_000, 1), (14_000, 1), (45_000, 1)]);
        let ends = fake.lines_of("core_end");
        assert_eq!(ends.len(), 4);
        for end in &ends[..3] {
            assert_eq!((field(end, "by"), field(end, "ran_s"), field(end, "code")), (Value::from("itself"), Value::from(1), Value::from(1)));
        }
        assert_eq!(field(ends[3], "by"), "stop");
        assert!(fake.lines_of("core_down").is_empty());
        // Each fall ends the core's job: nothing it started stays. The made-up end is not called
        // for a core that ended by itself; its handle goes.
        assert_eq!(fake.calls.iter().filter(|call| call.starts_with("end")).count(), 1);

        // Falls older than 10 minutes don't count: after one 11 minutes later, 2 s again.
        let mut fake = Fake::new(1).runs(&[Some(1_000), Some(700_000), None]).stop_at(800_000);
        serve(&mut fake);
        assert_eq!(fake.starts, [(0, 1), (3_000, 1), (705_000, 1)]);
    }

    #[test]
    fn the_fourth_fall_in_ten_minutes_stays_down_until_a_sign_in() {
        let mut fake = Fake::new(1)
            .runs(&[Some(1_000), Some(1_000), Some(1_000), Some(1_000), None])
            .at(100_000, Control::Session(7), Some(1))
            .at(150_000, Control::Session(1), Some(2))
            .at(200_000, Control::Session(SIGN_IN), Some(2))
            .stop_at(210_000);
        serve(&mut fake);
        // The fourth fall at 46 s keeps it down: a lock and a change of session start nothing,
        // the next sign-in does.
        assert_eq!(fake.starts, [(0, 1), (3_000, 1), (14_000, 1), (45_000, 1), (200_000, 2)]);
        let down = fake.lines_of("core_down");
        assert_eq!(down.len(), 1);
        assert_eq!((field(down[0], "falls"), field(down[0], "within_s")), (Value::from(4), Value::from(600)));
        let events = fake.events();
        let at = events.iter().position(|event| *event == "core_down").unwrap();
        assert_eq!(&events[at - 1..at + 1], ["core_end", "core_down"]);
        // After the sign-in the falls start afresh.
        assert_eq!(field(fake.lines_of("core_start")[4], "n"), 5);

        // A restart of the service: a new run starts at once.
        let mut machine = Machine::new();
        assert_eq!(machine.on(Event::Began { console: Some(1), now: 0 }), [Order::Log(console_line(Some(1))), Order::Start { session: 1 }]);
    }

    // ---- Stage 3, build step 2, Part F: the lock if the core stays down (reading 14) ----

    /// At `core_down` the service reads the mark and, with it, starts the program once with
    /// `--lock` and the token of the user at the PC's screen, in no job, from System32.
    #[test]
    fn core_down_with_a_mark_orders_one_lock_start() {
        let mut fake = falling(1);
        fake.owed = Some(true);
        serve(&mut fake);
        let program = program_path(Path::new(PROGRAM_FILES));
        assert_eq!(fake.locks, [(1, program.clone(), OsString::from(format!("\"{}\" --lock", program.display())), PathBuf::from(SYSTEM32))]);
        assert_eq!(lock_line(&program), OsString::from(format!("\"{}\" --lock", program.display())));
        // Read once, from the away file in the installed folder.
        assert_eq!(fake.owed_from, [PathBuf::from(r"C:\Example\ProgramData\RigWake\Screen\screen-away.json")]);
        // Its line follows `core_down`, and the core's own starts are as before.
        let events = fake.events();
        let at = events.iter().position(|event| *event == "core_down").unwrap();
        assert_eq!(&events[at..at + 2], ["core_down", "lock_start"]);
        let line = fake.lines_of("lock_start")[0];
        assert_eq!(line.fields, [("ok", Value::from(true)), ("err", Value::from(0))]);
        assert_eq!(fake.starts.len(), 4);
        assert_eq!(fake.calls, (0..4).flat_map(|_| one_start(1)).collect::<Vec<_>>());
        // A start that fails is said with Windows' number, and not tried again.
        let mut fake = falling(1);
        fake.owed = Some(true);
        fake.lock_fails = Some(1008);
        serve(&mut fake);
        assert_eq!(fake.locks.len(), 1);
        assert_eq!(fake.lines_of("lock_start")[0].fields, [("ok", Value::from(false)), ("err", Value::from(1008))]);
        // Down again after a sign-in: once more.
        let mut fake = Fake::new(1)
            .runs(&[Some(1_000), Some(1_000), Some(1_000), Some(1_000), Some(1_000), Some(1_000), Some(1_000), Some(1_000)])
            .at(100_000, Control::Session(SIGN_IN), Some(1))
            .stop_at(300_000);
        fake.owed = Some(true);
        serve(&mut fake);
        assert_eq!(fake.locks.len(), 2);
        // The order, in the machine: one, after `core_down`, for the session at the screen.
        let mut machine = Machine::new();
        machine.on(Event::Began { console: Some(3), now: 0 });
        let mut orders = Vec::new();
        for (n, at) in [0u64, 3_000, 14_000, 45_000].into_iter().enumerate() {
            machine.on(Event::Started { session: 3, result: Ok(()), now: at });
            orders = machine.on(Event::Ended { code: Some(1), now: at + 1_000 });
            if n < 3 {
                assert!(!orders.iter().any(|order| matches!(order, Order::Lock { .. })), "{orders:?}");
            }
        }
        assert_eq!(orders[1..], [Order::Log(core_down_line(4)), Order::Lock { session: 3 }]);
        assert!(!machine.on(Event::Tick { now: 60_000 }).iter().any(|order| matches!(order, Order::Lock { .. })));
    }

    #[test]
    fn with_no_mark_none() {
        let mut fake = falling(1);
        serve(&mut fake);
        assert_eq!(fake.lines_of("core_down").len(), 1);
        assert_eq!(fake.owed_from.len(), 1);
        assert!(fake.locks.is_empty());
        assert!(fake.lines_of("lock_start").is_empty());
        // And no read at all while the core is not down.
        let mut fake = Fake::new(1).runs(&[Some(1_000), None]).stop_at(20_000);
        fake.owed = Some(true);
        serve(&mut fake);
        assert!(fake.owed_from.is_empty() && fake.locks.is_empty());
    }

    #[test]
    fn an_unreadable_file_counts_as_owed() {
        let mut fake = falling(1);
        fake.owed = None;
        serve(&mut fake);
        assert_eq!(fake.locks.len(), 1);
        // As the store reads it: missing owes nothing, a file of any pairing says its mark, and one
        // that can't be understood is None.
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        assert_eq!(store.read_owed(), Some(false));
        let record = |owed| crate::away::Record { on: true, owed, ..crate::away::Record::default() };
        store.write_away("made-up-pairing", &record(true)).unwrap();
        assert_eq!(store.read_owed(), Some(true));
        store.write_away("another-made-up-pairing", &record(false)).unwrap();
        assert_eq!(store.read_owed(), Some(false));
        std::fs::write(store.away_file(), b"{\"v\":1,\"owed\":true}").unwrap();
        assert_eq!(store.read_owed(), None);
        std::fs::write(store.away_file(), b"not the away file").unwrap();
        assert_eq!(store.read_owed(), None);
    }

    /// The service writes nothing: the mark stays for the core's next start to clear.
    #[test]
    fn the_service_writes_nothing() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        store.write_away("made-up-pairing", &crate::away::Record { on: true, owed: true, ..crate::away::Record::default() }).unwrap();
        let before = std::fs::read(store.away_file()).unwrap();
        let mut fake = falling(1);
        fake.away = Some(Store::at(temp.path().to_path_buf()));
        serve(&mut fake);
        assert_eq!(fake.locks.len(), 1);
        assert_eq!(std::fs::read(store.away_file()).unwrap(), before);
        let names: Vec<_> = std::fs::read_dir(temp.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(names, [OsString::from("screen-away.json")]);
    }

    #[test]
    fn a_stop_ends_the_core_and_starts_nothing_after() {
        for (control, word) in [(Control::Stop, "stop"), (Control::Shutdown, "shutdown")] {
            let mut fake = Fake::new(1).at(3_000, control, None).at(4_000, Control::Session(1), Some(2));
            assert_eq!(serve(&mut fake), End::Stopped);
            let mut calls = one_start(1);
            calls.push("end 1".into());
            assert_eq!(fake.calls, calls);
            assert_eq!(fake.stopping, 1);
            assert_eq!(field(fake.lines_of("core_end")[0], "by"), word);
            assert_eq!(fake.events().last(), Some(&"service_stop"));
            assert_eq!(field(fake.lines_of("service_stop")[0], "by"), word);
            // The run ended at the stop: the change after it was never read.
            assert_eq!(fake.script.len(), 1);
        }
        // A stop while a fallen core waits for its start again: none is started.
        let mut fake = Fake::new(1).runs(&[Some(1_000)]).stop_at(2_000);
        serve(&mut fake);
        assert_eq!(fake.starts, [(0, 1)]);
        assert_eq!(fake.events().last(), Some(&"service_stop"));
        // A stop while down, and while no session is at the screen.
        let mut fake = Fake::new(1).runs(&[Some(250), Some(250), Some(250), Some(250)]).stop_at(100_000);
        serve(&mut fake);
        assert_eq!(fake.starts.len(), 4);
        assert_eq!(fake.events().last(), Some(&"service_stop"));
        let mut fake = Fake::new(NO_SESSION).stop_at(1_000);
        serve(&mut fake);
        assert_eq!(fake.events().last(), Some(&"service_stop"));
        assert!(fake.calls.is_empty());
    }

    #[test]
    fn a_copy_whose_session_cant_be_set_starts_nothing() {
        let mut fake = Fake::new(1).stop_at(100_000);
        fake.fails = Some((Step::Session, 1314));
        serve(&mut fake);
        // No job is made and nothing is started, at any try. A failed try is a fall: tried again
        // after 2 s, 10 s and 30 s, then down.
        assert!(fake.starts.is_empty());
        assert_eq!(fake.calls, ["token", "session 1"].repeat(4));
        let starts = fake.lines_of("core_start");
        assert_eq!(starts.len(), 4);
        for (n, start) in starts.iter().enumerate() {
            assert_eq!(field(start, "n"), n + 1);
            assert_eq!((field(start, "ok"), field(start, "step"), field(start, "err")), (Value::from(false), Value::from("session"), Value::from(1314)));
        }
        assert_eq!(fake.lines_of("core_down").len(), 1);
        // A failed copy: nothing after it.
        let mut fake = Fake::new(1).stop_at(1_000);
        fake.fails = Some((Step::Token, 5));
        serve(&mut fake);
        assert_eq!(fake.calls, ["token"]);
        assert_eq!(field(fake.lines_of("core_start")[0], "step"), "token");
        // A failed job: no start.
        let mut fake = Fake::new(1).stop_at(1_000);
        fake.fails = Some((Step::Job, 8));
        serve(&mut fake);
        assert_eq!(fake.calls, ["token", "session 1", "job"]);
        assert_eq!(field(fake.lines_of("core_start")[0], "step"), "job");
    }

    #[test]
    fn windows_1314_at_the_start_is_logged_and_nothing_is_tried_another_way() {
        let mut fake = Fake::new(1).stop_at(100_000);
        fake.fails = Some((Step::Start, 1314));
        serve(&mut fake);
        // Each try is the same four steps, once each: no other way, no second start in a try.
        assert_eq!(fake.calls, (0..4).flat_map(|_| one_start(1)).collect::<Vec<_>>());
        for start in fake.lines_of("core_start") {
            assert_eq!((field(start, "step"), field(start, "err")), (Value::from("start"), Value::from(1314)));
        }
        assert_eq!(fake.lines_of("core_down").len(), 1);
    }

    #[test]
    fn a_failed_folder_check_or_a_wrong_place_starts_nothing() {
        // A folder that fails: nothing is opened, no line is written, nothing is started.
        for bad in Which::ALL {
            let mut fake = Fake::new(1).stop_at(1_000);
            fake.bad_folder = Some(bad);
            assert_eq!(serve(&mut fake), End::Folder);
            assert_eq!((fake.log_file.clone(), fake.lines.len(), fake.calls.len()), (None, 0, 0));
        }
        // ProgramData unread: the same.
        let mut fake = Fake::new(1).stop_at(1_000);
        fake.program_data = None;
        assert_eq!(serve(&mut fake), End::Folder);
        assert_eq!((fake.log_file.clone(), fake.calls.len()), (None, 0));
        // The log that can't be opened: nothing started.
        let mut fake = Fake::new(1).stop_at(1_000);
        fake.log_opens = false;
        assert_eq!(serve(&mut fake), End::Log);
        assert!(fake.calls.is_empty());
        // The wrong place, or one that can't be read: said, and the service ends.
        let wrong = |fake: &mut Fake| fake.own = Some(PathBuf::from(r"C:\Example\Elsewhere\rigwake-screen.exe"));
        let unread_own = |fake: &mut Fake| fake.own = None;
        let unread_files = |fake: &mut Fake| fake.program_files = None;
        let unread_system = |fake: &mut Fake| fake.system32 = None;
        let cases: [(&dyn Fn(&mut Fake), &str); 4] = [(&wrong, "other"), (&unread_own, "unread"), (&unread_files, "unread"), (&unread_system, "unread")];
        for (change, why) in cases {
            let mut fake = Fake::new(1).stop_at(1_000);
            change(&mut fake);
            assert_eq!(serve(&mut fake), End::Place);
            assert!(fake.calls.is_empty(), "{why}");
            assert_eq!(fake.events(), ["narrow", "service_start", "folder", "folder", "folder", "place", "service_stop"]);
            let place = fake.lines_of("place")[0];
            assert_eq!((field(place, "ok"), field(place, "why")), (Value::from(false), Value::from(why)));
            assert_eq!(field(fake.lines_of("service_stop")[0], "by"), "place");
        }
        // The same path but for the case of its letters is its place.
        let mut fake = Fake::new(1).stop_at(1_000);
        fake.own = Some(PathBuf::from(r"c:\example\program files\rigwake\screen\RIGWAKE-SCREEN.EXE"));
        assert_eq!(serve(&mut fake), End::Stopped);
        assert_eq!(fake.starts, [(0, 1)]);
        // The judge itself.
        let files = Path::new(PROGRAM_FILES);
        let system = Path::new(SYSTEM32);
        let own = program_path(files);
        assert_eq!(place(Some(&own), Some(files), Some(system)), Place::Ok);
        for other in [r"C:\Example\Program Files\RigWake\Screen\rigwake-screen.exe.old", r"C:\Example\Program Files\RigWake\rigwake-screen.exe", r"D:\Example\Program Files\RigWake\Screen\rigwake-screen.exe"] {
            assert_eq!(place(Some(Path::new(other)), Some(files), Some(system)), Place::Other, "{other}");
        }
        assert_eq!(place(Some(Path::new(r"RigWake\Screen\rigwake-screen.exe")), Some(Path::new("")), Some(system)), Place::Unread);
        assert_eq!(place(Some(&own), Some(files), Some(Path::new("System32"))), Place::Unread);
    }

    /// Step 3, Part H: the service's first act failed. It goes on only to its log, says so there
    /// first, and ends: no place judged, no core. Windows hears it stopped, with a code of its own.
    #[test]
    fn a_failed_narrowing_is_logged_and_ends_the_mode() {
        let mut fake = Fake::new(1).stop_at(1_000);
        fake.narrowed = Err(5);
        assert_eq!(serve(&mut fake), End::Narrow);
        assert_eq!(fake.events(), ["narrow", "service_stop"]);
        assert_eq!(fake.lines[0].fields, [("mode", Value::from("service")), ("ok", Value::from(false)), ("err", Value::from(5))]);
        assert_eq!(field(&fake.lines[1], "by"), "narrow");
        assert_eq!((fake.calls.len(), fake.starts.len(), fake.now), (0, 0, 0));
        let told = status(State::Stopped(End::Narrow));
        assert_eq!((told.state, told.exit, told.specific), (1, 1066, 6));
        for other in [End::Stopped, End::Folder, End::Log, End::Place] {
            assert_ne!(other.code(), End::Narrow.code(), "{other:?}");
        }
        // With no log to say it in, the folder or the log is what ended it, as before.
        let mut fake = Fake::new(1).stop_at(1_000);
        fake.narrowed = Err(5);
        fake.bad_folder = Some(Which::Log);
        assert_eq!((serve(&mut fake), fake.lines.len()), (End::Folder, 0));
        let mut fake = Fake::new(1).stop_at(1_000);
        fake.narrowed = Err(5);
        fake.log_opens = false;
        assert_eq!((serve(&mut fake), fake.lines.len()), (End::Log, 0));
    }

    /// Every value in a line is a number, yes or no, null, or one of these fixed words.
    const WORDS: [&str; 22] = [
        env!("CARGO_PKG_VERSION"),
        "rigwake", "screen", "log",
        "ok", "missing", "link", "owner", "list", "unread", "other",
        "none", "token", "session", "job", "start",
        "itself", "stop", "shutdown", "place",
        "service", "narrow",
    ];

    #[test]
    fn every_line_is_fixed_words_and_numbers_only() {
        let mut lines = Vec::new();
        let mut runs = vec![
            Fake::new(1).runs(&[Some(1_000), Some(1_000), Some(1_000), Some(1_000)]).at(100_000, Control::Session(SIGN_IN), Some(2)).stop_at(110_000),
            Fake::new(NO_SESSION).at(1_000, Control::Session(1), Some(4)).at(2_000, Control::Shutdown, None),
            Fake::new(1).at(1_000, Control::Session(2), Some(NO_SESSION)).stop_at(2_000),
        ];
        let mut failing = Fake::new(1).stop_at(50_000);
        failing.fails = Some((Step::Start, 1314));
        runs.push(failing);
        let mut wrong = Fake::new(1).stop_at(1_000);
        wrong.own = None;
        runs.push(wrong);
        let mut wide = Fake::new(1).stop_at(1_000);
        wide.narrowed = Err(u32::MAX);
        runs.push(wide);
        for mut fake in runs {
            serve(&mut fake);
            lines.extend(fake.lines);
        }
        // And each line maker with each of its words.
        for place in [Place::Ok, Place::Other, Place::Unread] {
            lines.push(place_line(place));
        }
        for step in [Step::Token, Step::Session, Step::Job, Step::Start] {
            lines.push(core_start_line(1, 1, Err((step, u32::MAX))));
        }
        for by in [By::Itself, By::Session, By::Stop, By::Shutdown] {
            lines.push(core_end_line(None, 0, by));
            lines.push(service_stop_line(by.word()));
        }
        lines.push(service_start_line(None, false));
        lines.push(service_start_line(Some(0), true));
        // Part F: the start of `--lock`, as it went.
        lines.push(lock_start_line(Ok(())));
        lines.push(lock_start_line(Err(u32::MAX)));
        // It says whether it runs as the system, yes or no, and never the account.
        let start = &lines.iter().find(|line| line.event == "service_start").expect("service_start").fields;
        assert_eq!(start.iter().find(|(name, _)| *name == "system").map(|(_, value)| value.clone()), Some(Value::from(true)));
        let events =
            ["narrow", "service_start", "place", "folder", "console", "session_change", "core_start", "core_end", "core_down", "lock_start", "service_stop"];
        let names = ["mode", "version", "session", "system", "ok", "why", "which", "kind", "console", "n", "step", "err", "code", "ran_s", "by", "falls", "within_s"];
        let mut seen = std::collections::BTreeSet::new();
        for line in &lines {
            assert!(events.contains(&line.event), "{line:?}");
            seen.insert(line.event);
            for (name, value) in &line.fields {
                assert!(names.contains(name), "{name} in {line:?}");
                match value {
                    Value::Number(_) | Value::Bool(_) | Value::Null => {}
                    Value::String(word) => assert!(WORDS.contains(&word.as_str()), "{word:?} in {line:?}"),
                    other => panic!("{other:?} in {line:?}"),
                }
            }
        }
        assert_eq!(seen.len(), events.len(), "{seen:?}");
    }

    #[test]
    fn windows_numbers_for_its_controls_and_states() {
        assert_eq!(control(1, 0), Some(Control::Stop));
        assert_eq!(control(5, 0), Some(Control::Shutdown));
        assert_eq!(control(14, 5), Some(Control::Session(5)));
        for other in [0, 2, 3, 4, 6, 15, 16, 32, 128] {
            assert_eq!(control(other, 0), None, "{other}");
        }
        for taken in [1, 4, 5, 14] {
            assert_eq!(answer(taken), 0, "{taken}");
        }
        for other in [0, 2, 3, 6, 15, 16, 32] {
            assert_eq!(answer(other), 120, "{other}");
        }
        assert_eq!(ACCEPTS, 1 | 4 | 128);
        assert_eq!(status(State::Running), Status { state: 4, accepts: ACCEPTS, exit: 0, specific: 0, checkpoint: 0, wait_ms: 0 });
        assert_eq!(status(State::Stopping), Status { state: 3, accepts: 0, exit: 0, specific: 0, checkpoint: 1, wait_ms: 10_000 });
        assert_eq!(status(State::Stopped(End::Stopped)), Status { state: 1, accepts: 0, exit: 0, specific: 0, checkpoint: 0, wait_ms: 0 });
        for (end, code) in [(End::Folder, 3), (End::Log, 4), (End::Place, 5), (End::Narrow, 6)] {
            assert_eq!(status(State::Stopped(end)), Status { state: 1, accepts: 0, exit: 1066, specific: code, checkpoint: 0, wait_ms: 0 });
        }
        assert!(u128::from(STOP_WAIT_MS) > END_WAIT.as_millis());
        // Windows' numbers out of an HRESULT.
        assert_eq!(win32_number(i32::from_ne_bytes(0x8007_0522_u32.to_ne_bytes())), 1314);
        assert_eq!(win32_number(i32::from_ne_bytes(0x8007_0005_u32.to_ne_bytes())), 5);
        assert_eq!(win32_number(i32::from_ne_bytes(0x8000_4005_u32.to_ne_bytes())), 0x8000_4005);
        assert_eq!(win32_number(0), 0);
        // The session at the screen.
        assert_eq!(console_of(NO_SESSION), None);
        assert_eq!(console_of(0), None);
        assert_eq!(console_of(1), Some(1));
        // The wait before the next look: at most a slice, less when a start is due sooner.
        let mut machine = Machine::new();
        assert_eq!(machine.wait(0), SLICE);
        machine.on(Event::Began { console: Some(1), now: 0 });
        machine.on(Event::Started { session: 1, result: Err((Step::Start, 2)), now: 0 });
        assert_eq!(machine.wait(1_900), Duration::from_millis(100));
        assert_eq!(machine.wait(2_000), SLICE);
    }
}
