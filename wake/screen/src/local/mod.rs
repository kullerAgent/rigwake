#![cfg(feature = "inject")]
// What acts at the PC itself, in the installed build only: the stop hotkey's own thread, the ask
// window, and Lock PC's call. Design: "New files in the helper", "The
// stop hotkey" and "The code window at the PC" in
// docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//
// Built only with the inject feature, which no build Claude runs has. No file here holds a test
// or a doc comment: no test program may hold them, and the owner's checklist is their only test.
// What they decide sits in files of every build, tested (stopkey.rs, codeview.rs, and app.rs's
// wait before the lock and its reading of the code window's notes).
//
// Full access, build step 2 adds the installed build's places, asked of Windows (place.rs), and
// its folders read from a kept handle (folder.rs), which folder.rs at the crate's top judges. Its
// Part G adds the service's Windows calls: the dispatcher, the handler and the status
// (service.rs), its own token copied with a session set (token.rs), the job (job.rs) and the one
// start with a token (startas.rs). service.rs at the crate's top decides for them. Its Part H adds
// the core's: the stop thread with no window (hotkey.rs), the reads of a token's account and of the
// user signed in at a session (token.rs), and the wake event (wake.rs). app.rs decides for them.
// Its Part I adds the face's start to startas.rs (the user's token and environment, and the part's
// two pipe ends as the only handles), which start.rs plans and app.rs decides; and the face's call
// of Lock PC (lock.rs), made as the user. Its Part J adds the ask process: its first act, libraries
// from System32 only and the extension points off (harden.rs), and its one window for both
// questions (askwin.rs, in place of the code window's thread), which codeview.rs decides; and the
// administrator half of the owner's token, read for the ask's start (token.rs). Its Part K adds the
// pairing program's one window, which shows the new pairing's QR code (qrwin.rs); pairmode.rs and
// qr.rs decide for it. That program's first act is the ask's (harden.rs).
//
// Full access, build step 3 adds the desktop that takes input (desk.rs): the watcher's look and the
// calls of a thread's move there. desk.rs at the crate's top decides for them. Its Part H makes the
// ask's first act (harden.rs) the service's and the core's too; main.rs calls it.
//
// The Timer adds its two calls (power.rs): the PC put to sleep, and the timer that wakes it. timer.rs
// at the crate's top decides for them.

pub mod askwin;
pub mod desk;
pub mod folder;
pub mod harden;
pub mod hotkey;
pub mod job;
pub mod lock;
pub mod place;
pub mod power;
pub mod qrwin;
pub mod service;
pub mod startas;
pub mod token;
pub mod wake;
