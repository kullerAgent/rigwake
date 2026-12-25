//! The pairing program: `--pair` and `--unpair`, which RigWake Setup starts as administrator (full
//! access, build step 2, Part K). The system's core reads the pairing file; this program, never the
//! core, writes it. Its plan's reading 21 gives the flow, and build step 3's Part H the order of
//! the first three checks:
//!
//! - `--pair`: libraries from System32 only and the extension points off, the administrator check,
//!   the program's place (the one under Program Files as Windows names it, as the core checks its
//!   own), the data folder's check, the window hidden from capture before anything is made, then as
//!   Setup did: the bond file deleted, a new pairing written protected for the machine, and its QR
//!   code shown for 120 s.
//! - `--unpair`: the same checks, then the bond file and the pairing file deleted.
//!
//! The exit codes: 0 done, 1 could not harden, 2 not an administrator, 3 the folder failed, 4 could
//! not hide (nothing changed), 5 a write failed, 6 not the program under Program Files. Setup starts
//! that program alone, so it has no sentence of its own for 6.
//!
//! The key and the code's text are never in a log line: this program keeps no log. The window
//! shows the squares and no text that holds the key (local/qrwin.rs, installed build only).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::ask::is_high;
use crate::crypto::{self, CryptoError};
use crate::folder::Checked;
use crate::pairing::{self, Pairing};
use crate::qr;
use crate::service::{Place, place};
use crate::store::{Store, write_replacing};

/// How long the code is shown: as long as Setup showed it.
pub const SHOWN_FOR: Duration = Duration::from_secs(120);

/// Each end's exit code.
pub const DONE: i32 = 0;
pub const NOT_HARDENED: i32 = 1;
pub const NOT_ADMINISTRATOR: i32 = 2;
pub const FOLDER_FAILED: i32 = 3;
pub const NOT_HIDDEN: i32 = 4;
pub const WRITE_FAILED: i32 = 5;
pub const WRONG_PLACE: i32 = 6;

/// What the pairing program does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Does {
    Pair,
    Unpair,
}

/// What the pairing program asks of Windows. The real one is the installed build's (`RealHost`);
/// the tests give made-up answers.
pub trait Host {
    /// What keeps the three folders open while the files are written.
    type Kept;
    /// The pairing window, made and hidden from capture, not shown yet.
    type Window;

    /// Libraries from System32 only and the extension points off. False when either failed.
    fn harden(&mut self) -> bool;
    /// The program's own level; None when it couldn't be read.
    fn level(&mut self) -> Option<u32>;
    /// The program's own path, and Program Files and System32 as Windows names them.
    fn own_path(&mut self) -> Option<PathBuf>;
    fn program_files(&mut self) -> Option<PathBuf>;
    fn system32(&mut self) -> Option<PathBuf>;
    /// ProgramData, as Windows names it.
    fn program_data(&mut self) -> Option<PathBuf>;
    /// The three folders under it checked on kept handles.
    fn check(&mut self, program_data: &Path) -> Checked<Self::Kept>;
    /// The window made, hidden from capture, and sized and placed for a code of `size` squares a
    /// side. None when any of that failed: then it is never shown.
    fn hide(&mut self, size: usize) -> Option<Self::Window>;
    /// A new pairing.
    fn fresh(&mut self) -> Result<Pairing, CryptoError>;
    /// The code shown in the window until it is closed or `shown_for` ends. The code goes with the
    /// window, and is wiped with it.
    fn show(&mut self, window: Self::Window, code: qr::Code, shown_for: Duration);
}

/// Every pairing code is 179 characters, so its QR code is version 9: the window is made for it
/// before the pairing is.
pub const CODE_VERSION: u8 = 9;

/// How often the window looks at the time left.
pub const LOOK_EVERY: Duration = Duration::from_millis(250);

/// Runs `--pair` or `--unpair` and gives the exit code.
pub fn run<H: Host>(host: &mut H, does: Does) -> i32 {
    if !host.harden() {
        return NOT_HARDENED;
    }
    if !host.level().is_some_and(is_high) {
        return NOT_ADMINISTRATOR;
    }
    let own = host.own_path();
    let program_files = host.program_files();
    let system32 = host.system32();
    if place(own.as_deref(), program_files.as_deref(), system32.as_deref()) != Place::Ok {
        return WRONG_PLACE;
    }
    let Some(program_data) = host.program_data() else { return FOLDER_FAILED };
    let Some(_kept) = host.check(&program_data).into_kept() else { return FOLDER_FAILED };
    let Ok(store) = Store::installed_under(&program_data) else { return FOLDER_FAILED };
    match does {
        Does::Unpair => {
            let deleted = delete_bond(&store).and_then(|()| delete_pairing(&store));
            if deleted.is_ok() { DONE } else { WRITE_FAILED }
        }
        Does::Pair => {
            let Some(window) = host.hide(qr::side(CODE_VERSION)) else { return NOT_HIDDEN };
            let Some(code) = write_new(host, &store) else { return WRITE_FAILED };
            host.show(window, code, SHOWN_FOR);
            DONE
        }
    }
}

/// The bond file deleted, then a new pairing written protected for the machine. Gives its QR code;
/// None when a step failed, the bond deleted or not.
fn write_new<H: Host>(host: &mut H, store: &Store) -> Option<qr::Code> {
    delete_bond(store).ok()?;
    // A fresh file: one a stopped write left is deleted first, so the new one takes the folder's list.
    remove(&temporary(&store.pairing_file())).ok()?;
    let pairing = host.fresh().ok()?;
    let text = pairing::code_text(&pairing);
    let code = qr::make(text.as_bytes())?;
    let mut blob = crypto::protect_for_machine(text.as_bytes(), pairing::ENTROPY).ok()?;
    let written = write_replacing(&store.pairing_file(), &blob);
    crypto::wipe(&mut blob);
    written.ok()?;
    Some(code)
}

/// The bond file deleted, and its temporary file if a write stopped before its rename. A file that
/// is not there is no failure.
fn delete_bond(store: &Store) -> io::Result<()> {
    remove(&temporary(&store.bond_file()))?;
    remove(&store.bond_file())
}

/// The pairing file deleted, and its temporary file.
fn delete_pairing(store: &Store) -> io::Result<()> {
    remove(&temporary(&store.pairing_file()))?;
    remove(&store.pairing_file())
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn temporary(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

/// The window's title and its words above the code: Setup's, which they replace.
pub const TITLE: &str = "Pair phone";
pub const WORDS: &str = "Scan this with RigWake's Screen page.\nDon't photograph or share it: a phone that finishes pairing with it can see and control this PC.";

/// The line below the code: the time left, in minutes and seconds, as Setup said it.
pub fn closes_in(left_s: u64) -> String {
    format!("Closes in {}:{:02}", left_s / 60, left_s % 60)
}

/// The seconds left, counted up: 120 at the start, 1 in the last second, 0 at the end.
pub fn left_s(left: Duration) -> u64 {
    left.as_millis().div_ceil(1000) as u64
}

/// A square's side at 96 dots per inch, as Setup drew it.
const SQUARE_AT_96: i32 = 6;
/// The margin round the window's parts, the words' width and their font, at 96 dots per inch.
const MARGIN_AT_96: i32 = 16;
const WORDS_WIDTH_AT_96: i32 = 420;
const FONT_PT: i32 = 10;
/// The lines the words take at most, and the countdown's.
const WORDS_LINES: i32 = 4;
const LINE_SPACING_PERCENT: i32 = 140;

/// Where the window's parts sit, in pixels of its inside, at a dpi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub dpi: u32,
    pub width: i32,
    pub height: i32,
    /// The text's height in pixels.
    pub font_px: i32,
    pub words: crate::codeview::Rect,
    /// The code with its light border: `picture` squares a side, `square` pixels each.
    pub code: crate::codeview::Rect,
    pub square: i32,
    pub countdown: crate::codeview::Rect,
}

fn scaled(value: i32, dpi: u32) -> i32 {
    (i64::from(value) * i64::from(dpi.max(1)) / 96) as i32
}

/// The frame for a code of `size` squares a side (its border not counted) at `dpi`: the words on
/// top, the code under them in the middle, the countdown under it.
pub fn frame(size: usize, dpi: u32) -> Frame {
    let square = scaled(SQUARE_AT_96, dpi).max(1);
    let picture = (size as i32 + 2 * qr::QUIET as i32) * square;
    let margin = scaled(MARGIN_AT_96, dpi);
    let font_px = scaled(FONT_PT * 96 / 72, dpi).max(1);
    let line = font_px * LINE_SPACING_PERCENT / 100;
    let inner = picture.max(scaled(WORDS_WIDTH_AT_96, dpi));
    let width = inner + 2 * margin;
    let rect = |left, top, right, bottom| crate::codeview::Rect { left, top, right, bottom };
    let words = rect(margin, margin, margin + inner, margin + WORDS_LINES * line);
    let code_left = (width - picture) / 2;
    let code = rect(code_left, words.bottom + margin, code_left + picture, words.bottom + margin + picture);
    let countdown = rect(margin, code.bottom + margin, margin + inner, code.bottom + margin + line);
    Frame { dpi, width, height: countdown.bottom + margin, font_px, words, code, square, countdown }
}

/// The code's picture: its squares and the light border, `square` pixels a square, as rows from
/// the top of 4 bytes a pixel (blue, green, red and one unused), black or white. Wiped when dropped.
pub struct Pixels {
    pub side: usize,
    pub bytes: Vec<u8>,
}

impl Drop for Pixels {
    fn drop(&mut self) {
        crypto::wipe(&mut self.bytes);
    }
}

/// The picture of `code` at `square` pixels a square.
pub fn pixels(code: &qr::Code, square: usize) -> Pixels {
    let squares = code.size() + 2 * qr::QUIET;
    let side = squares * square.max(1);
    let mut bytes = vec![0xffu8; side * side * 4];
    for y in 0..side {
        for x in 0..side {
            let (column, row) = (x / square.max(1), y / square.max(1));
            if code.dark(column.wrapping_sub(qr::QUIET), row.wrapping_sub(qr::QUIET)) {
                let at = (y * side + x) * 4;
                bytes[at..at + 4].fill(0);
            }
        }
    }
    Pixels { side, bytes }
}

/// The installed build's host: Windows' own answers.
#[cfg(feature = "inject")]
pub struct RealHost;

#[cfg(feature = "inject")]
impl Host for RealHost {
    type Kept = crate::local::folder::Kept;
    type Window = crate::local::qrwin::Window;

    fn harden(&mut self) -> bool {
        crate::local::harden::system32_only().is_ok() && crate::local::harden::no_extension_points().is_ok()
    }

    fn level(&mut self) -> Option<u32> {
        crate::input::target::read_own().level
    }

    fn own_path(&mut self) -> Option<PathBuf> {
        std::env::current_exe().ok()
    }

    fn program_files(&mut self) -> Option<PathBuf> {
        crate::local::place::program_files().ok()
    }

    fn system32(&mut self) -> Option<PathBuf> {
        crate::local::place::system32().ok()
    }

    fn program_data(&mut self) -> Option<PathBuf> {
        crate::local::place::program_data().ok()
    }

    fn check(&mut self, program_data: &Path) -> Checked<Self::Kept> {
        crate::folder::check(&mut crate::local::folder::Folders, program_data)
    }

    fn hide(&mut self, size: usize) -> Option<Self::Window> {
        crate::video::source::make_dpi_aware();
        crate::local::qrwin::make(size)
    }

    fn fresh(&mut self) -> Result<Pairing, CryptoError> {
        pairing::fresh()
    }

    fn show(&mut self, window: Self::Window, code: qr::Code, shown_for: Duration) {
        crate::local::qrwin::show(window, code, shown_for);
    }
}

/// `--pair` or `--unpair` in the installed build.
#[cfg(feature = "inject")]
pub fn run_installed(does: Does) -> i32 {
    run(&mut RealHost, does)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::{Kind, Look, Reader, Which};
    use crate::input::target::ADMIN_LEVEL;
    use crate::store::TempFolder;
    use serde_json::Value;

    /// The plan's lists in exact form, as Windows writes them with the owner and the group.
    const CLOSED_TEXT: &str = "O:BAG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
    const LOG_TEXT: &str = "O:BAG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
    /// A list the user may write to.
    const OPEN_TEXT: &str = "O:BAG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;BU)";

    /// The three folders, made under a temporary folder, read with a made-up list: the right one, or
    /// an open one for `bad`.
    struct Folders {
        program_data: PathBuf,
        bad: Option<Which>,
    }

    impl Reader for Folders {
        type Kept = ();

        fn read(&mut self, path: &Path) -> (Look, Option<()>) {
            let which = Which::ALL.into_iter().find(|which| which.path(&self.program_data) == path).expect("one of the three");
            let text = match which {
                _ if Some(which) == self.bad => OPEN_TEXT,
                Which::Log => LOG_TEXT,
                Which::RigWake | Which::Screen => CLOSED_TEXT,
            };
            (Look { kind: Kind::Folder, text: Some(text.into()) }, Some(()))
        }
    }

    /// A made-up window: its number.
    #[derive(Debug, PartialEq)]
    struct Window(u32);

    /// A made-up Windows. Its pairing is the vectors' first, a made-up key.
    struct Fake {
        program_data: TempFolder,
        level: Option<u32>,
        hardens: bool,
        own: Option<PathBuf>,
        program_files: Option<PathBuf>,
        system32: Option<PathBuf>,
        bad: Option<Which>,
        hides: bool,
        fresh_fails: bool,
        calls: Vec<&'static str>,
        /// What was shown: the code's version and side, and for how long.
        shown: Vec<(u8, usize, Duration)>,
    }

    impl Fake {
        fn new() -> Fake {
            let program_data = TempFolder::new();
            for which in Which::ALL {
                fs::create_dir_all(which.path(program_data.path())).unwrap();
            }
            Fake {
                program_data,
                level: Some(ADMIN_LEVEL),
                hardens: true,
                own: Some(crate::service::program_path(Path::new(r"C:\Program Files"))),
                program_files: Some(r"C:\Program Files".into()),
                system32: Some(r"C:\Windows\System32".into()),
                bad: None,
                hides: true,
                fresh_fails: false,
                calls: Vec::new(),
                shown: Vec::new(),
            }
        }

        fn store(&self) -> Store {
            Store::installed_under(self.program_data.path()).unwrap()
        }

        /// The data folder's file names, sorted.
        fn files(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(self.store().folder())
                .unwrap()
                .map(|entry| entry.unwrap())
                .filter(|entry| entry.file_type().unwrap().is_file())
                .map(|entry| entry.file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }

        /// The data folder with an old pairing, an old bond and a temporary file of each.
        fn with_old_files(self) -> Fake {
            let store = self.store();
            for path in [store.pairing_file(), store.bond_file(), temporary(&store.pairing_file()), temporary(&store.bond_file())] {
                fs::write(path, b"old").unwrap();
            }
            self
        }
    }

    impl Host for Fake {
        type Kept = ();
        type Window = Window;

        fn level(&mut self) -> Option<u32> {
            self.calls.push("level");
            self.level
        }

        fn harden(&mut self) -> bool {
            self.calls.push("harden");
            self.hardens
        }

        fn own_path(&mut self) -> Option<PathBuf> {
            self.calls.push("own_path");
            self.own.clone()
        }

        fn program_files(&mut self) -> Option<PathBuf> {
            self.calls.push("program_files");
            self.program_files.clone()
        }

        fn system32(&mut self) -> Option<PathBuf> {
            self.calls.push("system32");
            self.system32.clone()
        }

        fn program_data(&mut self) -> Option<PathBuf> {
            self.calls.push("program_data");
            Some(self.program_data.path().to_path_buf())
        }

        fn check(&mut self, program_data: &Path) -> Checked<()> {
            self.calls.push("folders");
            crate::folder::check(&mut Folders { program_data: program_data.to_path_buf(), bad: self.bad }, program_data)
        }

        fn hide(&mut self, size: usize) -> Option<Window> {
            assert_eq!(size, 53, "the window is made for version 9");
            self.calls.push("hide");
            self.hides.then_some(Window(1))
        }

        fn fresh(&mut self) -> Result<Pairing, CryptoError> {
            self.calls.push("fresh");
            if self.fresh_fails {
                return Err(CryptoError("made-up failure".into()));
            }
            Ok(pairing::parse_code(first_vector()["code"].as_str().unwrap()).unwrap())
        }

        fn show(&mut self, window: Window, code: qr::Code, shown_for: Duration) {
            assert_eq!(window, Window(1));
            self.calls.push("show");
            self.shown.push((code.version(), code.size(), shown_for));
        }
    }

    fn first_vector() -> Value {
        let vectors: Value = serde_json::from_str(include_str!("../../screen-vectors.json")).unwrap();
        vectors["pairing"][0].clone()
    }

    /// Reads the pairing file as the core does: protected for the machine with the pairing's entropy.
    fn read_pairing(store: &Store) -> Vec<u8> {
        crypto::unprotect(&fs::read(store.pairing_file()).unwrap(), pairing::ENTROPY).unwrap()
    }

    /// What the pairing program asks before it looks at any folder, in this order.
    const CHECKS: [&str; 5] = ["harden", "level", "own_path", "program_files", "system32"];

    /// Step 3, Part H: the hardening is the first act, so a failed one ends the program before it
    /// asks for its level. Then its place: the program under Program Files as Windows names it, the
    /// check the core makes. Any other place, or one that can't be read, ends it with nothing changed.
    #[test]
    fn pair_hardens_before_its_administrator_check_and_ends_outside_program_files() {
        for does in [Does::Pair, Does::Unpair] {
            // Both would fail: the hardening is the one that ends it, and nothing more is asked.
            let mut fake = Fake::new().with_old_files();
            fake.hardens = false;
            fake.level = None;
            assert_eq!(run(&mut fake, does), NOT_HARDENED, "{does:?}");
            assert_eq!(fake.calls, ["harden"]);
            assert_eq!(fake.files().len(), 4);

            let elsewhere = |fake: &mut Fake| fake.own = Some(r"C:\Users\Public\rigwake-screen.exe".into());
            let same_name_below = |fake: &mut Fake| fake.own = Some(r"C:\Program Files\RigWake\rigwake-screen.exe".into());
            let own_unread = |fake: &mut Fake| fake.own = None;
            let files_unread = |fake: &mut Fake| fake.program_files = None;
            let system_unread = |fake: &mut Fake| fake.system32 = None;
            let wrong: [&dyn Fn(&mut Fake); 5] = [&elsewhere, &same_name_below, &own_unread, &files_unread, &system_unread];
            for (number, change) in wrong.iter().enumerate() {
                let mut fake = Fake::new().with_old_files();
                change(&mut fake);
                assert_eq!(run(&mut fake, does), WRONG_PLACE, "{does:?} {number}");
                assert_eq!(fake.calls, CHECKS, "{does:?} {number}");
                assert_eq!(fake.files().len(), 4, "{does:?} {number}");
                assert_eq!(fs::read(fake.store().bond_file()).unwrap(), b"old");
            }

            // Windows' file names do not tell the case of letters apart.
            let mut fake = Fake::new();
            fake.own = fake.own.map(|own| own.to_str().unwrap().to_uppercase().into());
            assert_eq!(run(&mut fake, does), DONE, "{does:?}");
        }
    }

    #[test]
    fn pair_deletes_the_bond_then_writes_the_pairing_for_the_machine() {
        let mut fake = Fake::new().with_old_files();
        assert_eq!(run(&mut fake, Does::Pair), DONE);
        assert_eq!(fake.calls, [&CHECKS[..], &["program_data", "folders", "hide", "fresh", "show"]].concat());
        // The bond and both temporary files are gone; a new pairing file is there.
        assert_eq!(fake.files(), ["screen-pairing.bin"]);
        let store = fake.store();
        let blob = fs::read(store.pairing_file()).unwrap();
        // Protected for the machine: the flag sits in the blob's head after 40 bytes.
        let flags = u32::from_le_bytes(blob[40..44].try_into().unwrap());
        assert_ne!(flags & 0x4, 0, "not protected for the machine");
        // It holds exactly the code's text, which reads back as the pairing.
        let text = read_pairing(&store);
        assert!(text == first_vector()["code"].as_str().unwrap().as_bytes(), "the file holds another text");
        // The window shows that code: 179 characters, version 9, for 120 s.
        assert_eq!(fake.shown, [(9, 53, Duration::from_secs(120))]);
    }

    #[test]
    fn pair_writes_into_an_empty_folder_too() {
        let mut fake = Fake::new();
        assert_eq!(run(&mut fake, Does::Pair), DONE);
        assert_eq!(fake.files(), ["screen-pairing.bin"]);
    }

    #[test]
    fn unpair_deletes_both() {
        let mut fake = Fake::new().with_old_files();
        assert_eq!(run(&mut fake, Does::Unpair), DONE);
        assert_eq!(fake.calls, [&CHECKS[..], &["program_data", "folders"]].concat());
        assert!(fake.files().is_empty(), "{:?}", fake.files());
        // Nothing to delete is done too.
        let mut fake = Fake::new();
        assert_eq!(run(&mut fake, Does::Unpair), DONE);
    }

    /// Step 3, Part C, reading 7: the mark that the stop keys were heard on the secure desktop
    /// belongs to the PC, not to a pairing.
    #[test]
    fn pair_and_unpair_keep_the_stop_keys_mark() {
        for does in [Does::Pair, Does::Unpair] {
            let mut fake = Fake::new().with_old_files();
            fs::write(fake.store().folder().join("screen-state.json"), r#"{"newest_t":5,"stop_heard":true}"#).unwrap();
            assert_eq!(run(&mut fake, does), DONE);
            assert!(fake.store().read_state().stop_heard);
        }
    }

    #[test]
    fn nothing_is_written_when_the_folder_fails_or_the_window_cant_hide() {
        for which in Which::ALL {
            for does in [Does::Pair, Does::Unpair] {
                let mut fake = Fake::new().with_old_files();
                fake.bad = Some(which);
                let before = fake.files();
                assert_eq!(run(&mut fake, does), FOLDER_FAILED, "{which:?} {does:?}");
                assert!(!fake.calls.contains(&"hide") && !fake.calls.contains(&"fresh"), "{:?}", fake.calls);
                assert_eq!(fake.files(), before);
                assert_eq!(fs::read(fake.store().bond_file()).unwrap(), b"old");
            }
        }
        let mut fake = Fake::new().with_old_files();
        fake.hides = false;
        let before = fake.files();
        assert_eq!(run(&mut fake, Does::Pair), NOT_HIDDEN);
        assert_eq!(fake.calls, [&CHECKS[..], &["program_data", "folders", "hide"]].concat());
        assert_eq!(fake.files(), before);
        assert_eq!(fs::read(fake.store().pairing_file()).unwrap(), b"old");
        assert!(fake.shown.is_empty());
    }

    /// The window: Setup's words and title, the countdown as Setup said it, and the parts at a dpi.
    #[test]
    fn the_window_shows_the_code_its_words_and_the_time_left() {
        assert_eq!(TITLE, "Pair phone");
        assert!(WORDS.starts_with("Scan this with RigWake's Screen page.\n"));
        assert_eq!(closes_in(120), "Closes in 2:00");
        assert_eq!(closes_in(61), "Closes in 1:01");
        assert_eq!(closes_in(9), "Closes in 0:09");
        assert_eq!(left_s(SHOWN_FOR), 120);
        assert_eq!(left_s(Duration::from_millis(119_001)), 120);
        assert_eq!(left_s(Duration::from_millis(1)), 1);
        assert_eq!(left_s(Duration::ZERO), 0);
        // Version 9: 53 squares and a border of 4 each side, 6 pixels a square at 96 dpi.
        let at_96 = frame(53, 96);
        assert_eq!((at_96.square, at_96.code.right - at_96.code.left, at_96.code.bottom - at_96.code.top), (6, 366, 366));
        assert_eq!(at_96.width, 420 + 32);
        assert!(at_96.words.bottom <= at_96.code.top && at_96.code.bottom <= at_96.countdown.top && at_96.countdown.bottom < at_96.height);
        assert_eq!(at_96.code.left + at_96.code.right, at_96.width, "the code is in the middle");
        let at_192 = frame(53, 192);
        assert_eq!((at_192.square, at_192.width, at_192.height), (12, 2 * at_96.width, 2 * at_96.height));
        // The picture: black squares, white border and light squares.
        let code = qr::make(first_vector()["code"].as_str().unwrap().as_bytes()).unwrap();
        let picture = pixels(&code, 6);
        assert_eq!(picture.side, 366);
        assert_eq!(picture.bytes.len(), 366 * 366 * 4);
        let pixel = |x: usize, y: usize| &picture.bytes[(y * 366 + x) * 4..(y * 366 + x) * 4 + 4];
        assert_eq!(pixel(0, 0), [0xff; 4]);
        assert_eq!(pixel(23, 23), [0xff; 4]);
        // The finder's corner, the code's square (0, 0), is dark: pixels 24 to 29.
        assert_eq!(pixel(24, 24), [0; 4]);
        assert_eq!(pixel(29, 29), [0; 4]);
        for y in 0..53 {
            for x in 0..53 {
                let dark = pixel((x + 4) * 6 + 3, (y + 4) * 6 + 3) == [0; 4];
                assert_eq!(dark, code.dark(x, y), "{x},{y}");
            }
        }
    }

    #[test]
    fn each_end_has_its_exit_code() {
        assert_eq!(
            (DONE, NOT_HARDENED, NOT_ADMINISTRATOR, FOLDER_FAILED, NOT_HIDDEN, WRITE_FAILED, WRONG_PLACE),
            (0, 1, 2, 3, 4, 5, 6)
        );
        // Not an administrator: below high, the system's level, or unread. Nothing more is asked.
        for level in [None, Some(0x2000), Some(0x2100), Some(0x4000)] {
            for does in [Does::Pair, Does::Unpair] {
                let mut fake = Fake::new().with_old_files();
                fake.level = level;
                assert_eq!(run(&mut fake, does), NOT_ADMINISTRATOR, "{level:?}");
                assert_eq!(fake.calls, ["harden", "level"]);
                assert_eq!(fake.files().len(), 4);
            }
        }
        // A write failed: the pairing couldn't be made. The bond is gone (as Setup did, the bond
        // first), no pairing file is written, and nothing is shown.
        let mut fake = Fake::new().with_old_files();
        fake.fresh_fails = true;
        assert_eq!(run(&mut fake, Does::Pair), WRITE_FAILED);
        assert!(fake.shown.is_empty());
        assert_eq!(fake.files(), ["screen-pairing.bin"]);
        assert_eq!(fs::read(fake.store().pairing_file()).unwrap(), b"old");
        // A file that can't be deleted: a folder stands in the bond's place.
        for does in [Does::Pair, Does::Unpair] {
            let mut fake = Fake::new();
            fs::create_dir(fake.store().bond_file()).unwrap();
            assert_eq!(run(&mut fake, does), WRITE_FAILED, "{does:?}");
            assert!(!fake.calls.contains(&"fresh"));
            assert!(fake.shown.is_empty());
        }
        // A pairing file that can't be replaced: a folder stands in its place.
        let mut fake = Fake::new();
        fs::create_dir(fake.store().pairing_file()).unwrap();
        assert_eq!(run(&mut fake, Does::Pair), WRITE_FAILED);
        assert!(fake.shown.is_empty());
        assert_eq!(fake.files(), Vec::<String>::new());
    }
}
