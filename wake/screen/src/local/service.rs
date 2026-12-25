#![cfg(feature = "inject")]
// The service as Windows runs it: the program hands its main thread to Windows' dispatcher, which
// calls the service's main on a thread of its own; the handler takes Windows' stop, the PC's
// shutdown and the session changes and passes them on; the status tells Windows how the service
// is. Then the real Host: each of its methods one call to Windows here or in token.rs, job.rs,
// startas.rs, place.rs and folder.rs. Design: "The service" and "Antivirus" in
// docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md; its build step 2 plan,
// Part G.
//
// Built only with the inject feature. It holds no test and no doc comment: no test program may
// hold it. It decides nothing: service.rs at the crate's top decides every step and every line,
// with its tests. The service runs only when Windows starts it: the dispatcher refuses a program
// any other way started, which then ends with the refused word's code.

use core::ffi::c_void;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE,
    SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
};
use windows::core::{PCWSTR, PWSTR, w};

use crate::account;
use crate::folder::{self, Checked};
use crate::local::folder::{Folders, Kept};
use crate::local::job::{self, Job};
use crate::local::startas::{self, Plan, Started};
use crate::local::token::{self, Token};
use crate::local::place;
use crate::log::{Log, LogLine};
use crate::mode::REFUSED;
use crate::service::{self, Control, END_WAIT, Host, State};
use crate::store::Store;

// The service's name for Windows. A service of its own process may give any name; this is the one
// RigWake Setup makes it with.
const NAME: PCWSTR = w!("RigWakeScreen");

// Windows' controls, from the handler's thread to the service's.
static CONTROLS: OnceLock<Sender<Control>> = OnceLock::new();

// How the service's first act went (harden.rs), from the program's main thread to the service's:
// Windows calls the service's main, so it can't be handed over as an argument.
static NARROWED: OnceLock<Result<(), u32>> = OnceLock::new();

// Runs the service when Windows starts it, and gives the program's exit code.
pub fn run(narrowed: Result<(), u32>) -> i32 {
    let _ = NARROWED.set(narrowed);
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(NAME.0.cast_mut()), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR::null(), lpServiceProc: None },
    ];
    // SAFETY: the table ends with an empty entry and lives through the call, which returns when
    // the service has stopped; the name is only read.
    match unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } {
        Ok(()) => 0,
        Err(_) => REFUSED,
    }
}

// The service's main, on the dispatcher's thread for it.
unsafe extern "system" fn service_main(_count: u32, _words: *mut PWSTR) {
    let (send, take) = mpsc::channel();
    if CONTROLS.set(send).is_err() {
        return;
    }
    // SAFETY: the name is only read; no context is passed. The handle needs no closing.
    let Ok(status) = (unsafe { RegisterServiceCtrlHandlerExW(NAME, Some(on_control), None) }) else {
        return;
    };
    report(status, State::Running);
    // Set before the dispatcher runs, so it is always there; a missing one would count as failed.
    let narrowed = NARROWED.get().copied().unwrap_or(Err(u32::MAX));
    let mut host = Real { narrowed, take, log: None, began: Instant::now(), status };
    let end = service::serve(&mut host);
    // Every line is written before Windows hears the service stopped.
    host.close_log();
    report(status, State::Stopped(end));
}

// Windows' control, passed on to the service's thread. Its event data is not read.
unsafe extern "system" fn on_control(code: u32, kind: u32, _data: *mut c_void, _context: *mut c_void) -> u32 {
    if let (Some(control), Some(send)) = (service::control(code, kind), CONTROLS.get()) {
        let _ = send.send(control);
    }
    service::answer(code)
}

// Tells Windows how the service is.
fn report(status: SERVICE_STATUS_HANDLE, state: State) {
    let numbers = service::status(state);
    let told = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: SERVICE_STATUS_CURRENT_STATE(numbers.state),
        dwControlsAccepted: numbers.accepts,
        dwWin32ExitCode: numbers.exit,
        dwServiceSpecificExitCode: numbers.specific,
        dwCheckPoint: numbers.checkpoint,
        dwWaitHint: numbers.wait_ms,
    };
    // SAFETY: the handle came from the handler's registration; `told` lives through the call,
    // which only reads it.
    let _ = unsafe { SetServiceStatus(status, &raw const told) };
}

// A started core and the job it runs in. Dropping it closes the job, which ends the core and
// anything it started.
struct Core {
    job: Job,
    started: Started,
}

// The real Host.
struct Real {
    narrowed: Result<(), u32>,
    take: Receiver<Control>,
    log: Option<(Log, JoinHandle<()>)>,
    began: Instant,
    status: SERVICE_STATUS_HANDLE,
}

impl Real {
    fn close_log(&mut self) {
        if let Some((log, writer)) = self.log.take() {
            drop(log);
            let _ = writer.join();
        }
    }
}

impl Host for Real {
    type Kept = Kept;
    type Token = Token;
    type Job = Job;
    type Core = Core;

    fn narrowed(&mut self) -> Result<(), u32> {
        self.narrowed
    }

    fn program_data(&mut self) -> Option<PathBuf> {
        place::program_data().ok()
    }

    fn check(&mut self, program_data: &Path) -> Checked<Kept> {
        folder::check(&mut Folders, program_data)
    }

    fn open_log(&mut self, file: &Path) -> bool {
        match Log::start(file.to_path_buf(), false) {
            Ok(log) => {
                self.log = Some(log);
                true
            }
            Err(_) => false,
        }
    }

    fn log(&mut self, line: LogLine) {
        if let Some((log, _)) = &self.log {
            log.line(&line);
        }
    }

    fn session(&mut self) -> Option<u32> {
        token::session_of(&token::own().ok()?)
    }

    fn system(&mut self) -> bool {
        account::is_system(token::own_to_read().ok().and_then(|own| token::account_text(&own)).as_deref())
    }

    fn own_path(&mut self) -> Option<PathBuf> {
        std::env::current_exe().ok()
    }

    fn program_files(&mut self) -> Option<PathBuf> {
        place::program_files().ok()
    }

    fn system32(&mut self) -> Option<PathBuf> {
        place::system32().ok()
    }

    fn console(&mut self) -> u32 {
        token::console()
    }

    fn copy_token(&mut self) -> Result<Token, u32> {
        token::copy_primary(&token::own()?)
    }

    fn set_session(&mut self, token: &Token, session: u32) -> Result<(), u32> {
        token::set_session(token, session)
    }

    fn make_job(&mut self) -> Result<Job, u32> {
        job::make()
    }

    fn launch(&mut self, token: &Token, job: Job, program: &Path, line: &OsStr, folder: &Path) -> Result<Core, u32> {
        let started = startas::start(Plan { token, program, line, folder, job: Some(&job), ends: None, user_environment: false })?;
        Ok(Core { job, started })
    }

    fn ended(&mut self, core: &Core) -> Option<Option<u32>> {
        startas::wait(&core.started, 0).then(|| startas::exit_code(&core.started))
    }

    fn end(&mut self, core: Core) -> Option<u32> {
        let Core { job, started } = core;
        drop(job);
        let ms = u32::try_from(END_WAIT.as_millis()).unwrap_or(u32::MAX);
        startas::wait(&started, ms);
        startas::exit_code(&started)
    }

    fn next(&mut self, wait: Duration) -> Option<Control> {
        self.take.recv_timeout(wait).ok()
    }

    fn now(&mut self) -> u64 {
        u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn stopping(&mut self) {
        report(self.status, State::Stopping);
    }

    fn owed(&mut self, store: &Store) -> Option<bool> {
        store.read_owed()
    }

    // Stage 3, step 2, Part F: the user's own token, so the lock is theirs; in no job, so it outlives
    // nothing of the service's, and not waited on. Its handle closes when `Started` goes.
    fn lock_start(&mut self, session: u32, program: &Path, line: &OsStr, folder: &Path) -> Result<(), u32> {
        let token = token::user_at(session)?;
        startas::start(Plan { token: &token, program, line, folder, job: None, ends: None, user_environment: false }).map(|_| ())
    }
}
