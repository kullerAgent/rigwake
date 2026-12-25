//! The split build's ask: the program the core starts with `--ask` for one question. Design:
//! docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md, "The ask window".
//!
//! It reads the core's messages (`parts::ToAsk`) on its standard input and writes its own
//! (`parts::FromAsk`) on its standard output, one line each, through `pipe`. It takes one question,
//! says `shown`, and answers once, or ends at the question's time with `closed`. It reads no file
//! and nothing of the registry, and holds nothing of the core's but its two pipe ends. It ends at
//! once when the core's first line doesn't come in 2 s or is no question, or the core's pipe ends
//! or brings a bad line.
//!
//! Two of them:
//! - The development build's stand-in has no window (`run`): it takes the development build's
//!   pretend click (`dev_click`), judged as the window judges a real one (`parts::AskSide`), and it
//!   ends at once when its standard input is a terminal.
//! - The installed build's runs the real window (`run_window`, `local/askwin.rs`; Part J). Its first
//!   act is `local/harden.rs`: libraries from System32 only, and the extension points off. Then it
//!   checks who it is: it ends unless it runs at high and its standard input is no terminal
//!   (`may_run`). `codeview.rs` says when a click counts.

use std::io::{self, IsTerminal};
use std::sync::mpsc::{self, Receiver};
#[cfg(feature = "dev")]
use std::sync::mpsc::RecvTimeoutError;
use std::thread;
use std::time::Duration;
#[cfg(feature = "dev")]
use std::time::Instant;

use crate::input::target::ADMIN_LEVEL;
#[cfg(feature = "dev")]
use crate::parts::{AskDoes, AskSide, FromAsk};
use crate::parts::{Reader, ToAsk};
use crate::pipe;

/// How long the ask waits for the core's first line.
pub const FIRST_WAIT: Duration = Duration::from_secs(2);

/// The system's own level, just above high: an ask at it is not the one the core starts.
pub const SYSTEM_LEVEL: u32 = 0x4000;

/// The exit code of an ask that is not the one the core starts: not at high, or its input a terminal.
pub const NOT_STARTED_BY_THE_CORE: i32 = 2;

/// Whether a level is high: the administrator's, never below and never the system's.
pub fn is_high(level: u32) -> bool {
    (ADMIN_LEVEL..SYSTEM_LEVEL).contains(&level)
}

/// Whether the installed ask may run: its level read and high, and its standard input no terminal.
pub fn may_run(level: Option<u32>, input_is_terminal: bool) -> bool {
    !input_is_terminal && level.is_some_and(is_high)
}

/// What the core says, read on a thread of its own. A bad line ends the pipe: the thread stops, and
/// with its sender gone the ask hears the end. None when the thread couldn't start.
fn hear_the_core() -> Option<Receiver<ToAsk>> {
    let (heard, hear) = mpsc::channel::<ToAsk>();
    let spawned = thread::Builder::new().name("ask-in".into()).spawn(move || {
        let mut read = Reader::<ToAsk>::new();
        pipe::lines(io::stdin().lock(), |text| match read.read(text) {
            Ok(said) => heard.send(said).is_ok(),
            Err(_) => false,
        });
    });
    spawned.ok().map(|_| hear)
}

/// The installed build's ask: hardened first, then the check of who it is, then the core's question
/// and the window. Gives the process's exit code: 0 after an answer, its time or the core's end; 1
/// when it couldn't harden, couldn't start, or got no question in time; 2 when it is not the ask the
/// core starts.
#[cfg(feature = "inject")]
pub fn run_window() -> i32 {
    if crate::local::harden::system32_only().is_err() || crate::local::harden::no_extension_points().is_err() {
        return 1;
    }
    let level = crate::input::target::read_own().level;
    if !may_run(level, io::stdin().is_terminal()) {
        return NOT_STARTED_BY_THE_CORE;
    }
    let Some(hear) = hear_the_core() else { return 1 };
    let Ok(ToAsk::Ask(question)) = hear.recv_timeout(FIRST_WAIT) else { return 1 };
    crate::video::source::make_dpi_aware();
    let mut out = io::stdout().lock();
    let high = level.is_some_and(is_high);
    crate::local::askwin::run(question, high, &hear, &mut |said| pipe::write_line(&mut out, &crate::parts::line(&said)).is_ok())
}

/// Runs the development build's stand-in until its one answer, its time, or the core's end. Gives
/// the process's exit code: 0 after an answer, its time or the core's end; 1 when it couldn't start
/// or got no question in time; 2 when it wasn't started by the core.
#[cfg(feature = "dev")]
pub fn run() -> i32 {
    if io::stdin().is_terminal() {
        return NOT_STARTED_BY_THE_CORE;
    }
    let Some(hear) = hear_the_core() else { return 1 };
    let mut out = io::stdout().lock();
    serve(&hear, FIRST_WAIT, |said| pipe::write_line(&mut out, &crate::parts::line(&said)).is_ok())
}

/// The stand-in's life, for what `hear` brings: the first line within `first_wait`, then the
/// question until its answer, its time, or the end of `hear`. Each word it says goes to `say`, which
/// gives false when it couldn't be said. Gives the exit code as `run` does.
#[cfg(feature = "dev")]
pub fn serve(hear: &Receiver<ToAsk>, first_wait: Duration, mut say: impl FnMut(FromAsk) -> bool) -> i32 {
    let Ok(first) = hear.recv_timeout(first_wait) else { return 1 };
    let mut side = AskSide::default();
    let mut does = side.heard(first, Instant::now());
    loop {
        match does {
            AskDoes::Say(said) => {
                if !say(said) {
                    return 1;
                }
            }
            AskDoes::Last(said) => {
                return if say(said) { 0 } else { 1 };
            }
            AskDoes::End => return 0,
            AskDoes::Nothing => {}
        }
        let Some(until) = side.deadline() else { return 0 };
        does = match hear.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(said) => side.heard(said, Instant::now()),
            Err(RecvTimeoutError::Timeout) => side.tick(Instant::now()),
            // The core's pipe ended, or brought a bad line: the ask ends, saying nothing.
            Err(RecvTimeoutError::Disconnected) => return 0,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    use crate::parts::{Button, FromAsk, Question, STAND_IN_SHOWN, ToAsk};

    const SHORT: Duration = Duration::from_millis(20);

    /// What the ask said, and how it ended, for what the core sent it; `keep` keeps the core's end
    /// open until the ask is done.
    fn serve_with(sent: Vec<ToAsk>, keep: bool) -> (Vec<FromAsk>, i32) {
        let (core, hear) = mpsc::channel();
        for said in sent {
            core.send(said).expect("sent");
        }
        let kept = keep.then_some(core.clone());
        drop(core);
        let mut said = Vec::new();
        let code = serve(&hear, SHORT, |answer| {
            said.push(answer);
            true
        });
        drop(kept);
        (said, code)
    }

    /// The core's end while a question is up: the ask sees it and ends, having said only that it
    /// was up. No answer is made up for it.
    #[test]
    fn the_ask_ends_when_the_core_ends() {
        assert_eq!(serve_with(vec![ToAsk::Ask(Question::Allow)], false), (vec![STAND_IN_SHOWN], 0));
        // A click in the dead first second, then the end: still no answer.
        assert_eq!(serve_with(vec![ToAsk::Ask(Question::Allow), ToAsk::DevClick(Button::Yes)], false), (vec![STAND_IN_SHOWN], 0));
    }

    /// The core's first line must come in time, and must be a question.
    #[test]
    fn the_ask_ends_at_once_with_no_question() {
        // Nothing comes: it ends, saying nothing.
        let (core, hear) = mpsc::channel::<ToAsk>();
        let mut said = Vec::new();
        assert_eq!(serve(&hear, SHORT, |answer| {
            said.push(answer);
            true
        }), 1);
        assert!(said.is_empty());
        drop(core);
        // The core's end before any line.
        assert_eq!(serve_with(vec![], false), (vec![], 1));
        // A first line that is a click, not a question.
        assert_eq!(serve_with(vec![ToAsk::DevClick(Button::Yes)], true), (vec![], 0));
    }

    /// Doesn't match is never greyed: the click is the answer at once, and the ask ends.
    #[test]
    fn the_ask_answers_once_and_ends() {
        let code = Question::Code { digits: crate::parts::Digits::of(crate::bond::Code::of(&[0; 32])), again: false };
        let sent = vec![ToAsk::Ask(code), ToAsk::DevClick(Button::No), ToAsk::DevClick(Button::Yes)];
        assert_eq!(serve_with(sent, true), (vec![STAND_IN_SHOWN, FromAsk::No], 0));
        // An output that can't be written ends it.
        let (core, hear) = mpsc::channel();
        core.send(ToAsk::Ask(Question::Allow)).expect("sent");
        assert_eq!(serve(&hear, SHORT, |_| false), 1);
    }

    /// Reading 1: the installed ask ends unless it runs at high and its input is no terminal. The
    /// administrator's level, 0x3000, up to the system's, which is not high.
    #[test]
    fn the_installed_ask_runs_only_at_high_and_not_on_a_terminal() {
        assert_eq!((ADMIN_LEVEL, SYSTEM_LEVEL), (0x3000, 0x4000));
        for level in [0x3000, 0x3100] {
            assert!(may_run(Some(level), false), "{level:#x}");
            assert!(!may_run(Some(level), true), "{level:#x} on a terminal");
        }
        for level in [0, 0x1000, 0x2000, 0x2fff, 0x4000, 0x5000] {
            assert!(!may_run(Some(level), false), "{level:#x}");
        }
        assert!(!may_run(None, false));
        assert_eq!(NOT_STARTED_BY_THE_CORE, crate::mode::REFUSED);
    }
}
