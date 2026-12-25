//! The split build's face: the tray as a program of its own, which the core starts with `--face`.
//! Both builds that have a core; the installed core starts it from full access, build step 2,
//! Part I. Design: docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md,
//! "Architecture" and "What the PC shows".
//!
//! It reads the core's messages (`parts::ToFace`) on its standard input and writes its own
//! (`parts::FromFace`) on its standard output, one line each, through `pipe`. It shows what the
//! core says, says each click and each of Windows' notices its window hears, and reports each icon
//! the tray took (`shown`). It holds no key, no pairing and no link: only the tray.
//!
//! It ends when the core's pipe ends or brings a bad line, when its own output can't be written,
//! and at once when its standard input is a terminal or the core's first line doesn't come in 2 s.
//! It never takes the one-instance lock.
//!
//! The installed face (full access, build step 2, Part I) is started by the system core with the
//! user's token. It ends at once if its own account is the system's (2.10), and it keeps no log
//! file. Its Lock PC is Windows' lock, called as the user (`tray.rs`). Open log folder opens the
//! log folder as Windows names it, and nothing else can be opened from here (`to_open`). Before
//! its window it keeps its two pipe ends to itself: they are made not inheritable, so nothing it
//! starts (Explorer) can be handed them.

use std::io::{self, IsTerminal};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation};

use crate::control::KillSwitch;
use crate::parts::{self, FromFace, Reader, ToFace};
use crate::pipe;
use crate::store::Store;
use crate::timer;
use crate::tray::{self, MenuChoice, Ui, UiEvent};

/// The exit code of a face whose own account is the system's, or can't be read.
pub const NOT_THE_USER: i32 = 3;

/// Whether a face may run under the account its token holds, read as Windows' text form: never as
/// the system (2.10), and not when the account can't be read.
pub fn may_run(account: Option<&str>) -> bool {
    account.and_then(crate::account::AccountId::parse).is_some() && !crate::account::is_system(account)
}

/// What Open log folder opens: the store's log folder, as Windows names it for the installed build.
/// Any other event opens nothing.
pub fn to_open(event: UiEvent, store: &Store) -> Option<&Path> {
    (event == UiEvent::Menu(MenuChoice::OpenLogFolder)).then(|| store.log_folder())
}

/// The face's own two pipe ends, its standard input and output, made not inheritable: a program the
/// face starts (Explorer, for Open log folder) can never be handed them. False when Windows refused.
fn keep_ends() -> bool {
    let ends = [HANDLE(io::stdin().as_raw_handle()), HANDLE(io::stdout().as_raw_handle())];
    ends.iter().all(|end| {
        // SAFETY: the handle is one of this process's own standard handles; only its inherit flag is
        // cleared.
        unsafe { SetHandleInformation(*end, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)) }.is_ok()
    })
}

/// The installed face's account, from its own token. The development build's face runs as Claude's
/// account, which is never the system's.
#[cfg(feature = "inject")]
fn own_account() -> Option<String> {
    crate::local::token::account_text(&crate::local::token::own_to_read().ok()?)
}

/// How long the face waits for the core's first line.
pub const FIRST_WAIT: Duration = Duration::from_secs(2);
/// How long the window has to close after the core's pipe ended, before the face ends anyway.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
/// How many signs of life `face flood` says at once: twice what the core reads in a second.
#[cfg(feature = "dev")]
const FLOOD: usize = 2 * parts::LINES_A_SECOND;

/// What the face says for one of the window's events. After `face late`, the next `shown` goes
/// first with an older view's number, then with its own.
fn window_says(said: FromFace, late: &AtomicBool) -> Vec<FromFace> {
    match said {
        FromFace::Shown(icon, n) if late.swap(false, Ordering::AcqRel) => vec![FromFace::Shown(icon, n.saturating_sub(1)), said],
        said => vec![said],
    }
}

/// Runs the face until the core's pipe ends. Gives the process's exit code: 0 after the core's end,
/// 1 when it couldn't start, 2 when it wasn't started by the core, `NOT_THE_USER` when it runs as
/// the system.
pub fn run() -> i32 {
    #[cfg(feature = "inject")]
    if !may_run(own_account().as_deref()) {
        return NOT_THE_USER;
    }
    if io::stdin().is_terminal() {
        return 2;
    }
    if !keep_ends() {
        return 1;
    }
    crate::video::source::make_dpi_aware();
    // What the core says, read on a thread of its own. A bad line ends the pipe: the thread stops,
    // and with its sender gone the face hears the end.
    let (heard, hear) = mpsc::channel::<ToFace>();
    let spawned = thread::Builder::new().name("face-in".into()).spawn(move || {
        let mut read = Reader::<ToFace>::new();
        pipe::lines(io::stdin().lock(), |text| match read.read(text) {
            Ok(said) => heard.send(said).is_ok(),
            Err(_) => false,
        });
    });
    if spawned.is_err() {
        return 1;
    }
    let Ok(first) = hear.recv_timeout(FIRST_WAIT) else {
        return 1;
    };
    // What the face says, written on a thread of its own, so the window never waits on the pipe.
    // A core that is gone ends the face.
    let (says, to_say) = mpsc::channel::<FromFace>();
    let spawned = thread::Builder::new().name("face-out".into()).spawn(move || {
        let mut out = io::stdout().lock();
        for said in to_say {
            if pipe::write_line(&mut out, &parts::line(&said)).is_err() {
                std::process::exit(0);
            }
        }
    });
    if spawned.is_err() {
        return 1;
    }
    // Open log folder opens the build's own log folder, here, as the user; with no store it opens
    // nothing. The face's own kill switch: the core raises its own mark when it reads a stop.
    #[cfg(feature = "dev")]
    let store = Store::development().ok();
    #[cfg(not(feature = "dev"))]
    let store = Store::installed().ok();
    let late = Arc::new(AtomicBool::new(false));
    let (window_out, window_late) = (says.clone(), Arc::clone(&late));
    let created = Ui::create(KillSwitch::default(), true, move |event| {
        if let Some(folder) = store.as_ref().and_then(|store| to_open(event, store)) {
            crate::start::open_folder(folder);
        }
        for said in tray::says(event).map(|said| window_says(said, &window_late)).unwrap_or_default() {
            let _ = window_out.send(said);
        }
    });
    let Ok((ui, handle)) = created else {
        return 1;
    };
    // The core's messages, done in order. A development press comes back as the click it stands
    // for. When the core's pipe ends the window closes, and the face ends in any case. The test
    // commands `face flood` and `face late` are the face's own; `face freeze` stops the window, and
    // `face close` asks it to close as something outside would.
    let spawned = thread::Builder::new().name("face-core".into()).spawn(move || {
        let hear_one = |said: ToFace| match said {
            #[cfg(feature = "dev")]
            ToFace::DevFlood => {
                for _ in 0..FLOOD {
                    let _ = says.send(FromFace::Alive);
                }
            }
            #[cfg(feature = "dev")]
            ToFace::DevLate => late.store(true, Ordering::Release),
            // The Timer's sleep. The call may come back only after the wake, and the core asks for a
            // sign of life meanwhile, so it is made on a thread of its own.
            ToFace::Suspend => {
                let says = says.clone();
                timer::sleep_aside(move |result| {
                    let _ = says.send(FromFace::Suspended(result.err().unwrap_or(0)));
                });
            }
            said => {
                if let Some(answer) = handle.hear(said) {
                    let _ = says.send(answer);
                }
            }
        };
        hear_one(first);
        for said in hear {
            hear_one(said);
        }
        handle.close();
        thread::sleep(CLOSE_WAIT);
        std::process::exit(0);
    });
    if spawned.is_err() {
        return 1;
    }
    ui.pump()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray::Icon;

    #[test]
    fn after_face_late_the_next_shown_comes_first_with_an_older_number() {
        let late = AtomicBool::new(false);
        let shown = FromFace::Shown(Icon::Controlled, 5);
        assert_eq!(window_says(shown, &late), [shown]);
        late.store(true, Ordering::Release);
        // Other messages go as they are, and the mark waits for the next shown.
        assert_eq!(window_says(FromFace::Alive, &late), [FromFace::Alive]);
        assert_eq!(window_says(shown, &late), [FromFace::Shown(Icon::Controlled, 4), shown]);
        // Once.
        assert_eq!(window_says(shown, &late), [shown]);
        assert!(FLOOD > parts::LINES_A_SECOND);
    }

    /// The text of this file before its tests, with Unix line ends whatever the checkout has.
    fn code() -> String {
        let text = include_str!("face.rs").replace("\r\n", "\n");
        text[..text.find("#[cfg(test)]\nmod tests").expect("the tests")].to_string()
    }

    #[test]
    fn the_face_ends_if_it_is_the_system() {
        // The system's own account, by its well-known id: never a face. Nor an account that can't
        // be read. Any other account may be.
        for account in [Some("S-1-5-18"), None, Some("not an id"), Some("")] {
            assert!(!may_run(account), "{account:?}");
        }
        for account in ["S-1-5-32-544", "S-1-5-32-545", "S-1-5-19"] {
            assert!(may_run(Some(account)), "{account}");
        }
        // The installed face asks before anything else it does, and ends with its own code.
        let code = code();
        let run = &code[code.find("pub fn run() -> i32 {").expect("run")..];
        let check = run.find("if !may_run(own_account().as_deref()) {").expect("the check");
        for later in ["is_terminal()", "keep_ends()", "make_dpi_aware()", "Store::", "Ui::create("] {
            assert!(run.find(later).is_some_and(|at| at > check), "{later} comes after the check");
        }
        assert!(![0, 1, 2, crate::mode::REFUSED, crate::log::PANIC_CODE].contains(&NOT_THE_USER));
        // It keeps no log file of its own.
        for word in ["Log::start", "log_file", "install_panic_hook"] {
            assert!(!code.contains(word), "the face names {word}");
        }
    }

    /// The Timer's sleep may come back only after the wake, so it never keeps the face from answering
    /// the core: it goes to a thread of its own, and the answer is said when it comes. The window's
    /// handle (`tray.rs`) does nothing for it.
    #[test]
    fn the_pc_is_put_to_sleep_on_a_thread_of_its_own() {
        let code = code();
        let arm = "ToFace::Suspend => {\n                let says = says.clone();\n                timer::sleep_aside(move |result| {\n                    let _ = says.send(FromFace::Suspended(result.err().unwrap_or(0)));\n                });\n            }";
        assert_eq!(code.matches(arm).count(), 1);
        assert_eq!(code.matches("sleep_aside(").count(), 1);
        assert!(!code.contains("sleep_pc("));
    }

    #[test]
    fn open_log_folder_opens_only_the_log_folder() {
        let data = Path::new(r"C:\Example\ProgramData");
        let store = Store::installed_under(data).expect("a store");
        let log = crate::folder::Which::Log.path(data);
        assert_eq!(to_open(UiEvent::Menu(MenuChoice::OpenLogFolder), &store), Some(log.as_path()));
        // Not the data folder, which normal programs can't list.
        assert_ne!(Some(store.folder()), to_open(UiEvent::Menu(MenuChoice::OpenLogFolder), &store));
        // No other event opens anything.
        let others = [
            UiEvent::Menu(MenuChoice::StopControl),
            UiEvent::Menu(MenuChoice::StopWatching),
            UiEvent::Menu(MenuChoice::AllowControl(true)),
            UiEvent::Menu(MenuChoice::AllowControl(false)),
            UiEvent::Menu(MenuChoice::AllowAway(true)),
            UiEvent::Menu(MenuChoice::AllowAway(false)),
            UiEvent::Menu(MenuChoice::EndLock(true)),
            UiEvent::Menu(MenuChoice::EndLock(false)),
            UiEvent::Menu(MenuChoice::TimerClear),
            UiEvent::Menu(MenuChoice::StopScreen),
            UiEvent::Locked(true),
            UiEvent::Locked(false),
            UiEvent::Resumed,
            UiEvent::EndSession,
            UiEvent::SessionAway,
            UiEvent::Shown(Icon::Controlled, 3),
            UiEvent::Alive,
        ];
        for event in others {
            assert_eq!(to_open(event, &store), None, "{event:?}");
        }
        // The one folder the face opens is the one `to_open` gives, and it opens it itself.
        let code = code();
        assert_eq!(code.matches("open_folder(").count(), 1);
        assert!(code.contains("if let Some(folder) = store.as_ref().and_then(|store| to_open(event, store)) {\n            crate::start::open_folder(folder);"));
        // The tray's window opens nothing: it names no folder and no start.
        let tray = include_str!("tray.rs");
        for word in ["open_folder", "log_folder", "crate::start"] {
            assert!(!tray.contains(word), "tray.rs names {word}");
        }
        // Explorer gets none of the face's standard handles.
        let start = include_str!("start.rs");
        assert!(start.contains(".arg(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()"));
    }
}
