//! Stage 2's input: the phone's `inp` packets, its keys, and its places on Windows' scale.
//! Design: docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md, "The input channel",
//! "Coordinates" and "Injection in the helper". Each part here is pure: no Windows call, no
//! window, no socket. Two exceptions: the reading of real windows in `target.rs`, which only
//! reads: the input desktop's name and the level of the window in front; and the real sink in
//! `inject.rs`, which only the installed build holds.
pub mod caps;
pub mod gate;
// The real sink: the installed build only. No test program and no build Claude runs holds it.
#[cfg(feature = "inject")]
pub mod inject;
pub mod keys;
// The model sink, drawn on the test pattern: the development build only.
#[cfg(feature = "dev")]
pub mod model;
// What the real sink sends, as plain numbers: every build, so the tests cover it.
pub mod records;
// The replay harness and the fuzz: unit tests only.
#[cfg(test)]
mod replay;
// The shared vectors' runs, played into the gate: unit tests only.
#[cfg(test)]
mod runs;
pub mod scale;
pub mod sink;
pub mod target;
pub mod thread;
pub mod wire;
