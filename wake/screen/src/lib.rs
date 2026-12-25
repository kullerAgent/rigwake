//! The RigWake screen helper's units. `main.rs` wires them together.
//! Design: docs/superpowers/specs/2026-12-08-rigwake-screen-stage1-design.md
//! Each task that writes a unit adds its module here.

// The development build draws input on the test pattern; the real sink (the inject
// feature) sends it to Windows. One build is never both.
#[cfg(all(feature = "dev", feature = "inject"))]
compile_error!("the dev and inject features can't be built together");

// A test program never holds the real sink. Features are independent, so
// `cargo test --features inject` is a valid command without dev: this stops it compiling.
#[cfg(all(test, feature = "inject"))]
compile_error!("no test program is built with the inject feature");

// Nor does a doc example. rustdoc builds one against the library as it is built normally, without
// cfg(test), so the guard above can't stop it; rustdoc sets cfg(doctest) while it gathers them.
// `cargo test --doc --features inject` stops here.
#[cfg(all(doctest, feature = "inject"))]
compile_error!("no doc example is built with the inject feature");

/// The build can do control: the development build, which draws input on the test pattern, or
/// the build with the real sink. Only such a build says `"ctl":1` in `hello` and acts on the
/// page's control messages.
pub const CONTROL: bool = cfg!(any(feature = "dev", feature = "inject"));

pub mod video;
pub mod signal;
pub mod link;
pub mod base64;
pub mod json;
pub mod crypto;
pub mod envelope;
pub mod pairing;
pub mod store;
// The installed build's three folders judged from what was read of them, and the account that
// installed it: pure, in every build, so their tests run.
pub mod folder;
pub mod account;
pub mod cursor;
pub mod channel;
pub mod log;
pub mod awake;
pub mod tray;
pub mod parts;
pub mod session;
pub mod app;
pub mod input;
pub mod control;
pub mod bond;
// Stage 3: the rules of away from home, the away code, its limits, the pass and the chain of away
// sessions. Pure, in every build, so its tests run; the core does the files and the clock.
pub mod away;
// The Timer: the times to sleep and to wake, kept by the core, and when each comes due. Pure, in
// every build, so its tests run; the core does the files, the clock and the two Windows calls.
pub mod timer;
pub mod stopkey;
// The ask window as plain data, both builds that have a core: the installed build's window
// (local/askwin.rs) shows it, and the tests read it.
#[cfg(any(feature = "dev", feature = "inject"))]
pub mod codeview;
// The installed program's one word: which of its modes it runs.
pub mod mode;
// The service's decisions: its checks, the core it keeps at the PC's screen, its restarts and its
// log lines. Pure, in every build, so its tests run; Windows' calls are under local/.
pub mod service;
// The only program starts: Explorer for the log folder, and a part of this program.
pub mod start;
// The pairing program's QR code, made from the standard's rules: pure, in every build, so its
// tests run. The pairing window (local/qrwin.rs) draws it.
pub mod qr;
// The split build, both builds that have a core: the pipes to a part, the face program and the ask
// program. The ask's stand-in with no window is the development build's only; its window is the
// installed build's (Part J).
#[cfg(any(feature = "dev", feature = "inject"))]
pub mod pipe;
#[cfg(any(feature = "dev", feature = "inject"))]
pub mod face;
#[cfg(any(feature = "dev", feature = "inject"))]
pub mod ask;
// The pairing program's flow, `--pair` and `--unpair` (Part K): both builds that have a core, so its
// tests run; only the installed program runs it, its window under local/.
#[cfg(any(feature = "dev", feature = "inject"))]
pub mod pairmode;
// The rules for a change of desktop, as a table, and which desktop it is: pure, in every build, as
// the video thread names the desktop it captures. The development build's test commands are its
// watcher, and the model's pretend screens what it sees. The installed build's watcher and its
// Windows calls are under local/; without a watcher nothing moves.
pub mod desk;
// What acts at the PC itself, the stop hotkey's thread and the lock call: the installed build only.
#[cfg(feature = "inject")]
pub mod local;
