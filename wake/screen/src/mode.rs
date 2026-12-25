//! The installed program's mode: the one word it is started with. Full access, build step 2,
//! Part E. Design: docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md,
//! "Architecture" ("One program file, four modes"); its plan's reading 1 makes it seven words, and
//! stage 3, build step 2, Part F (reading 14) adds the eighth, `--lock`.
//!
//! The installed program takes exactly one argument, one of the eight words as written here. No
//! argument, a second one, or any other word ends it with code 2 before it does anything else.
//! Parts G to K built the modes (Part G: `--service`, Part K: `--pair` and `--unpair`). The
//! development build reads its own words (`dev.rs`, in the program) and never comes here.

use std::ffi::OsString;

/// The installed program's modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Started by Windows' service manager.
    Service,
    /// Started by the service, as the system, in the session at the PC's screen.
    Core,
    /// Started by the core with the user's token: the tray.
    Face,
    /// Started by the core with the administrator half of the user's token: the ask window.
    Ask,
    /// Started from the Start menu, as the user: it sets the wake event and ends.
    Wake,
    /// Started by RigWake Setup as administrator: a new pairing.
    Pair,
    /// Started by RigWake Setup as administrator: the pairing and the bond deleted.
    Unpair,
    /// Started by the service with the token of the user at the PC's screen, when the core stays
    /// down with a lock owed: it locks the PC and ends.
    Lock,
}

/// Each mode's word.
pub const WORDS: [(&str, Mode); 8] = [
    ("--service", Mode::Service),
    ("--core", Mode::Core),
    ("--face", Mode::Face),
    ("--ask", Mode::Ask),
    ("--wake", Mode::Wake),
    ("--pair", Mode::Pair),
    ("--unpair", Mode::Unpair),
    ("--lock", Mode::Lock),
];

/// The exit code for no argument, a second one, another word, or a mode not built yet.
pub const REFUSED: i32 = 2;

impl Mode {
    /// The word that starts this mode.
    pub fn word(self) -> &'static str {
        WORDS.iter().find(|(_, mode)| *mode == self).map_or("", |(word, _)| word)
    }
}

/// The mode the arguments name, the program's own name left out: exactly one argument, one of the
/// eight words as written. None for anything else. An argument that is not text is another word.
pub fn parse<I: IntoIterator<Item = OsString>>(args: I) -> Option<Mode> {
    let mut args = args.into_iter();
    let (Some(word), None) = (args.next(), args.next()) else { return None };
    let word = word.to_str()?;
    WORDS.iter().find(|(known, _)| *known == word).map(|(_, mode)| *mode)
}

/// What the installed program runs: the modes built so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Built {
    /// Part G's service: Windows' service manager starts it, and it keeps one core at the PC's
    /// screen (service.rs).
    Service,
    /// Part D's core, split from the face and the ask. Part H adds its checks at its start: it runs
    /// as the system, from its place, alone, with its folders checked (app.rs, `core_start`).
    Core,
    /// Part H's wake: it sets the core's wake event and ends.
    Wake,
    /// Part I's face: the tray, started by the core with the user's token (face.rs).
    Face,
    /// Part J's ask: the ask window, started by the core with the administrator half of the
    /// owner's token (ask.rs).
    Ask,
    /// Part K's pairing program, started by RigWake Setup as administrator: a new pairing, its QR
    /// code shown (pairmode.rs).
    Pair,
    /// Part K's: the pairing and the bond deleted (pairmode.rs).
    Unpair,
    /// Stage 3, step 2, Part F's lock: started by the service when the core stays down with a lock
    /// owed, it locks the PC and ends (`lock_code`).
    Lock,
}

/// What the installed program runs for these arguments, or the exit code it ends with at once.
pub fn choose<I: IntoIterator<Item = OsString>>(args: I) -> Result<Built, i32> {
    match parse(args) {
        Some(Mode::Service) => Ok(Built::Service),
        Some(Mode::Core) => Ok(Built::Core),
        Some(Mode::Wake) => Ok(Built::Wake),
        Some(Mode::Face) => Ok(Built::Face),
        Some(Mode::Ask) => Ok(Built::Ask),
        Some(Mode::Pair) => Ok(Built::Pair),
        Some(Mode::Unpair) => Ok(Built::Unpair),
        Some(Mode::Lock) => Ok(Built::Lock),
        None => Err(REFUSED),
    }
}

/// The wake's exit code: 0 when the event was set, 1 when it couldn't be (no core made it).
pub fn wake_code(set: bool) -> i32 {
    if set { 0 } else { 1 }
}

/// `--lock`'s run and exit code: the narrowing has been tried, then the lock is called once,
/// whatever the narrowing gave, since a lock only takes access away. 0 when both went, else 1.
/// It reads nothing and writes nothing.
pub fn lock_code(narrowed: Result<(), u32>, lock: impl FnOnce() -> bool) -> i32 {
    let locked = lock();
    if narrowed.is_ok() && locked { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn each_mode_word_alone_is_its_mode() {
        let all = [Mode::Service, Mode::Core, Mode::Face, Mode::Ask, Mode::Wake, Mode::Pair, Mode::Unpair, Mode::Lock];
        assert_eq!(WORDS.map(|(_, mode)| mode), all);
        for (word, mode) in WORDS {
            assert_eq!(parse(args(&[word])), Some(mode), "{word}");
            assert_eq!(mode.word(), word);
        }
        assert_eq!(
            WORDS.map(|(word, _)| word),
            ["--service", "--core", "--face", "--ask", "--wake", "--pair", "--unpair", "--lock"]
        );
    }

    #[test]
    fn no_argument_a_second_argument_or_another_word_is_refused() {
        assert_eq!(parse(args(&[])), None);
        for (word, _) in WORDS {
            for other in ["--core", "--service", "x", ""] {
                assert_eq!(parse(args(&[word, other])), None, "{word} {other}");
                assert_eq!(parse(args(&[other, word])), None, "{other} {word}");
            }
            // As written only: no other case, no space, no single dash, no value after it.
            for near in [word.to_uppercase(), format!(" {word}"), format!("{word} "), word[1..].to_string(), format!("{word}=1")] {
                assert_eq!(parse(args(&[&near])), None, "{near:?}");
            }
            assert_eq!(choose(args(&[word, word])), Err(REFUSED), "{word} twice");
        }
        // The development build's words are not the installed program's.
        for other in ["", "--dev", "--self-check", "--record", "--capture-check", "--admin-check", "--noise", "core", "/core"] {
            assert_eq!(parse(args(&[other])), None, "{other:?}");
            assert_eq!(choose(args(&[other])), Err(REFUSED), "{other:?}");
        }
        assert_eq!(choose(args(&[])), Err(REFUSED));
        // An argument that is not text is another word.
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            let broken = OsString::from_wide(&[u16::from(b'-'), u16::from(b'-'), 0xD800]);
            assert_eq!(parse(vec![broken]), None);
        }
        assert_eq!(REFUSED, 2);
    }

    /// Step 3, Part H: the first thing the service and the core do is take libraries from System32
    /// only and switch the extension points off, and each hands on how that went. Read as text: what
    /// makes the calls is in the installed build alone, which no test program holds.
    #[test]
    fn the_service_and_the_core_narrow_before_anything_else() {
        let main = include_str!("main.rs").replace("\r\n", "\n");
        for (name, runs) in [("service", "local::service::run"), ("core", "app::run_core")] {
            let whole = format!(
                "\n#[cfg(all(not(feature = \"dev\"), feature = \"inject\"))]\nfn {name}() -> i32 {{\n    let narrowed = rigwake_screen::local::harden::narrow();\n    rigwake_screen::{runs}(narrowed)\n}}\n"
            );
            assert_eq!(main.matches(&whole).count(), 1, "{name}");
            // Before it, main only reads the one word.
            let arm = format!("Ok(rigwake_screen::mode::Built::{}) => {name}(),", if name == "core" { "Core" } else { "Service" });
            assert_eq!(main.matches(&arm).count(), 1, "{name}");
        }
        let start = &main[main.find("\nfn main() {").expect("main")..];
        let before = &start[..start.find("std::process::exit(match rigwake_screen::mode::choose(").expect("the choice")];
        for act in ["rigwake_screen::app", "rigwake_screen::local", "let "] {
            assert!(!before.contains(act), "{act}");
        }
    }

    /// Stage 3, build step 2, Part F (reading 14): `--lock`, the eighth word, alone and as written.
    /// Its program hardens first, then calls the lock once, and ends: it reads nothing. Read as
    /// text: what makes the call is in the installed build alone.
    #[test]
    fn lock_is_the_eighth_word_and_takes_no_second_argument() {
        assert_eq!(WORDS.len(), 8);
        assert_eq!(WORDS[7], ("--lock", Mode::Lock));
        assert_eq!(Mode::Lock.word(), "--lock");
        assert_eq!(parse(args(&["--lock"])), Some(Mode::Lock));
        assert_eq!(choose(args(&["--lock"])), Ok(Built::Lock));
        for other in ["--lock", "--core", "x", ""] {
            assert_eq!(choose(args(&["--lock", other])), Err(REFUSED), "{other:?}");
            assert_eq!(choose(args(&[other, "--lock"])), Err(REFUSED), "{other:?}");
        }
        for near in ["--LOCK", "-lock", "lock", "--lock=1", " --lock"] {
            assert_eq!(choose(args(&[near])), Err(REFUSED), "{near:?}");
        }
        // The lock is called once, after the narrowing, whatever it gave: a lock only takes access
        // away. The code says how both went.
        for (narrowed, took, code) in [(Ok(()), true, 0), (Ok(()), false, 1), (Err(5), true, 1), (Err(5), false, 1)] {
            let mut calls = 0;
            assert_eq!(
                lock_code(narrowed, || {
                    calls += 1;
                    took
                }),
                code
            );
            assert_eq!(calls, 1);
        }
        assert_ne!(lock_code(Ok(()), || false), REFUSED);
        let main = include_str!("main.rs").replace("\r\n", "\n");
        let whole = "\n#[cfg(all(not(feature = \"dev\"), feature = \"inject\"))]\nfn lock() -> i32 {\n    let narrowed = rigwake_screen::local::harden::narrow();\n    rigwake_screen::mode::lock_code(narrowed, rigwake_screen::local::lock::lock_pc)\n}\n";
        assert_eq!(main.matches(whole).count(), 1);
        assert_eq!(main.matches("Ok(rigwake_screen::mode::Built::Lock) => lock(),").count(), 1);
        let other = "\n#[cfg(all(not(feature = \"dev\"), not(feature = \"inject\")))]\nfn lock() -> i32 {\n    rigwake_screen::mode::REFUSED\n}\n";
        assert_eq!(main.matches(other).count(), 1);
    }

    /// Part K built the last two: every mode word now runs its mode.
    #[test]
    fn each_mode_word_runs_its_mode() {
        assert_eq!(choose(args(&["--service"])), Ok(Built::Service));
        assert_eq!(choose(args(&["--core"])), Ok(Built::Core));
        assert_eq!(choose(args(&["--wake"])), Ok(Built::Wake));
        assert_eq!(choose(args(&["--face"])), Ok(Built::Face));
        assert_eq!(choose(args(&["--ask"])), Ok(Built::Ask));
        assert_eq!(choose(args(&["--pair"])), Ok(Built::Pair));
        assert_eq!(choose(args(&["--unpair"])), Ok(Built::Unpair));
        assert_eq!(choose(args(&["--lock"])), Ok(Built::Lock));
        // The wake's code: none of the refused word's.
        assert_eq!((wake_code(true), wake_code(false)), (0, 1));
        assert_ne!(wake_code(false), REFUSED);
    }
}
