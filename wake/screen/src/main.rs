//! rigwake-screen: sends this PC's screen to the paired phone.
//! The installed build has no console window. The development build
//! (`--features dev`) is a console program, so its numbers can be read and saved.
#![cfg_attr(not(feature = "dev"), windows_subsystem = "windows")]

// The program's test target is a crate of its own, built from this file, and cfg(test) is
// set only for the crate being built as a test. With the guard in lib.rs alone,
// `cargo test --features inject --bin rigwake-screen` would build the library normally,
// real sink and all, into the program's test harness.
#[cfg(all(test, feature = "inject"))]
compile_error!("no test program is built with the inject feature");

#[cfg(feature = "dev")]
mod dev;

fn main() {
    #[cfg(feature = "dev")]
    std::process::exit(dev::run(std::env::args().skip(1).collect()));
    // The installed build reads exactly one of its eight words (mode.rs) and ends with code 2 on
    // anything else; a build without the inject feature refuses each mode the same way. The development build reads its own words in
    // dev.rs and never this. A folder that can't be made leaves nowhere to write why: the exit
    // code says it.
    #[cfg(not(feature = "dev"))]
    std::process::exit(match rigwake_screen::mode::choose(std::env::args_os().skip(1)) {
        Ok(rigwake_screen::mode::Built::Service) => service(),
        Ok(rigwake_screen::mode::Built::Core) => core(),
        Ok(rigwake_screen::mode::Built::Wake) => wake(),
        Ok(rigwake_screen::mode::Built::Face) => face(),
        Ok(rigwake_screen::mode::Built::Ask) => ask(),
        Ok(rigwake_screen::mode::Built::Pair) => pair(),
        Ok(rigwake_screen::mode::Built::Unpair) => unpair(),
        Ok(rigwake_screen::mode::Built::Lock) => lock(),
        Err(code) => code,
    });
}

// The lock (stage 3, step 2, Part F, reading 14), which the service starts once with the token of
// the user at the PC's screen when the core stays down with a lock owed: it narrows, as every mode
// does first, calls Windows' lock once, and ends. It reads nothing and writes nothing.
#[cfg(all(not(feature = "dev"), feature = "inject"))]
fn lock() -> i32 {
    let narrowed = rigwake_screen::local::harden::narrow();
    rigwake_screen::mode::lock_code(narrowed, rigwake_screen::local::lock::lock_pc)
}

#[cfg(all(not(feature = "dev"), not(feature = "inject")))]
fn lock() -> i32 {
    rigwake_screen::mode::REFUSED
}

// The pairing program, which RigWake Setup starts as administrator (src/pairmode.rs): `--pair` writes
// a new pairing for the machine and shows its QR code in a window hidden from capture, `--unpair`
// deletes the pairing and the bond. The first act of each is to take libraries from System32 only and
// switch the extension points off; it ends unless it runs at high from its place in Program Files.
#[cfg(all(not(feature = "dev"), feature = "inject"))]
fn pair() -> i32 {
    rigwake_screen::pairmode::run_installed(rigwake_screen::pairmode::Does::Pair)
}

#[cfg(all(not(feature = "dev"), feature = "inject"))]
fn unpair() -> i32 {
    rigwake_screen::pairmode::run_installed(rigwake_screen::pairmode::Does::Unpair)
}

#[cfg(all(not(feature = "dev"), not(feature = "inject")))]
fn pair() -> i32 {
    rigwake_screen::mode::REFUSED
}

#[cfg(all(not(feature = "dev"), not(feature = "inject")))]
fn unpair() -> i32 {
    rigwake_screen::mode::REFUSED
}

// The ask, which the core starts with the administrator half of the owner's token: one question in
// one window (src/ask.rs). Its first act is to take libraries from System32 only and switch the
// extension points off; it ends unless it runs at high with no terminal for its input.
#[cfg(all(not(feature = "dev"), feature = "inject"))]
fn ask() -> i32 {
    rigwake_screen::ask::run_window()
}

#[cfg(all(not(feature = "dev"), not(feature = "inject")))]
fn ask() -> i32 {
    rigwake_screen::mode::REFUSED
}

// The face, which the core starts with the user's token: the tray (src/face.rs). It ends at once
// if it runs as the system.
#[cfg(all(not(feature = "dev"), feature = "inject"))]
fn face() -> i32 {
    rigwake_screen::face::run()
}

#[cfg(all(not(feature = "dev"), not(feature = "inject")))]
fn face() -> i32 {
    rigwake_screen::mode::REFUSED
}

// The service, which runs only when Windows starts it (src/local/service.rs), the core, which the
// service starts as the system, and the wake, which the Start menu runs as the user. Their Windows
// calls are in the inject build alone, which the installed build always has; a build without them
// refuses each word as a mode not built. The first act of the service and of the core is to take
// libraries from System32 only and switch the extension points off. Their logs are not open yet, so
// each takes how that went with it, says it as its log's first line, and ends there if it failed.
#[cfg(all(not(feature = "dev"), feature = "inject"))]
fn service() -> i32 {
    let narrowed = rigwake_screen::local::harden::narrow();
    rigwake_screen::local::service::run(narrowed)
}

#[cfg(all(not(feature = "dev"), feature = "inject"))]
fn core() -> i32 {
    let narrowed = rigwake_screen::local::harden::narrow();
    rigwake_screen::app::run_core(narrowed)
}

#[cfg(all(not(feature = "dev"), feature = "inject"))]
fn wake() -> i32 {
    rigwake_screen::mode::wake_code(rigwake_screen::local::wake::set().is_ok())
}

#[cfg(all(not(feature = "dev"), not(feature = "inject")))]
fn service() -> i32 {
    rigwake_screen::mode::REFUSED
}

#[cfg(all(not(feature = "dev"), not(feature = "inject")))]
fn core() -> i32 {
    rigwake_screen::mode::REFUSED
}

#[cfg(all(not(feature = "dev"), not(feature = "inject")))]
fn wake() -> i32 {
    rigwake_screen::mode::REFUSED
}
