//! The helper's folder, and the small files it writes there itself: screen-counts.json (the
//! messages sent today), screen-state.json (the newest accepted `t`, and the mark that the stop
//! keys were heard on the secure desktop), and the bond's two:
//! screen-bond.bin (the bond, protected with DPAPI for the account the helper runs as: the system
//! in the installed core) and
//! screen-control.json (the unbonded pairing's record and the Allow control tick). Each is
//! written to a temporary file that is then renamed over the old one, so nobody reads half a
//! file. The Timer's times, screen-timer.json, are written the same way. It reads one file the
//! install writes, screen-account.txt (the installer's account).
//!
//! The installed build's folder is the data folder, `%ProgramData%\RigWake\Screen` as Windows
//! names it, with its logs in `log` under it. The install makes both closed; the store never
//! makes either, and the service and the core check them first (folder.rs). The development
//! build keeps its own folder under `%LOCALAPPDATA%`, made if it is missing, its log in it.
//!
//! Spec: "Program", "Files" and "Kept apart"; stage 2's "What changes for a pairing"; full
//! access's "Files" (docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md).

#[cfg(feature = "dev")]
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::account::{self, AccountId};
use crate::away::{self, AwayCode};
use crate::bond::{self, BondSetup, Change, Holds, Keep, Made, Record, Removed, Secret};
use crate::link::policy::{INSTALLED_PORT_HIGHEST, INSTALLED_PORT_LOWEST};
use crate::folder::Which;
use crate::log::{SCREEN_LOG, SERVICE_LOG};
use crate::signal::budget::Counts;
use crate::{base64, crypto, json, pairing, timer};

/// The development build's folder, apart from the installed one's files.
#[cfg(feature = "dev")]
const DEVELOPMENT: &[&str] = &["RigWake", "Screen-dev"];

const PAIRING_FILE: &str = "screen-pairing.bin";
const ACCOUNT_FILE: &str = "screen-account.txt";
const COUNTS_FILE: &str = "screen-counts.json";
const STATE_FILE: &str = "screen-state.json";
const BOND_FILE: &str = "screen-bond.bin";
const CONTROL_FILE: &str = "screen-control.json";
// Stage 3 (the step 2 plan's readings 5, 8 and 9): the switch Allow away from home with its counts,
// the away code, and the forwarded port with the home address the router forwards to. The core
// writes the first two; the install writes the third, which the core only reads.
const AWAY_FILE: &str = "screen-away.json";
const AWAY_CODE_FILE: &str = "screen-awaycode.bin";
const PORT_FILE: &str = "screen-port.json";
// The Timer (docs/superpowers/specs/2026-12-23-rigwake-timer-design.md): the times to sleep and to
// wake. The core writes it.
const TIMER_FILE: &str = "screen-timer.json";

/// DPAPI's optional entropy for the bond file.
pub const BOND_ENTROPY: &[u8] = b"rigwake-screen bond v1";
/// DPAPI's entropy for the away code's file: a text of its own, never the bond's, so neither file
/// can stand in for the other.
pub const AWAY_CODE_ENTROPY: &[u8] = b"rigwake-screen away code v1";

/// The most the helper reads back from a file of its own; they hold a few dozen bytes.
const MOST_READ: u64 = 4_096;
/// The most the helper reads of the bond file: a DPAPI blob of a few hundred bytes.
const BOND_MOST_READ: u64 = 64 * 1024;

/// What one of the bond's files holds for the pairing asked about.
#[derive(Debug, PartialEq)]
pub enum Found<T> {
    /// There is no file.
    Missing,
    /// The pairing's own.
    Ours(T),
    /// A whole file of another pairing. It is deleted when the helper sees it.
    Stale,
    /// A file that can't be read, unprotected or understood. It is never used, and left as it is.
    Unusable,
}

/// What screen-state.json holds: `{"newest_t": n | null}`, and after it `"stop_heard": true` once the
/// stop keys were heard on the secure desktop. The session thread keeps it, read once at start, so
/// saving one of the two never loses the other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The newest accepted `t`. None after a pairing change.
    pub newest_t: Option<u64>,
    /// The mark of the first press: the stop keys were heard once while the secure desktop showed.
    /// It belongs to the PC, not to a pairing: no pairing change takes it.
    pub stop_heard: bool,
}

impl State {
    /// Anything but `true` in the mark's place counts as not set. The file is otherwise exact.
    fn parse(text: &str) -> Option<State> {
        let fields = json::exact(text, &["newest_t", "stop_heard"]).or_else(|| json::exact(text, &["newest_t"]))?;
        let newest_t = match fields.get("newest_t")? {
            Value::Null => None,
            value => Some(value.as_u64()?),
        };
        Some(State { newest_t, stop_heard: fields.get("stop_heard") == Some(&Value::Bool(true)) })
    }

    /// Without the mark the file is as it was before the mark existed.
    fn text(self) -> String {
        let mut fields = vec![("newest_t", self.newest_t.into())];
        if self.stop_heard {
            fields.push(("stop_heard", true.into()));
        }
        json::object(&fields)
    }

    /// Saves the newest accepted `t`, with the mark as it stands. It counts for the run even when the
    /// file can't be written.
    pub fn keep_newest_t(&mut self, store: &Store, newest_t: Option<u64>) -> io::Result<()> {
        self.newest_t = newest_t;
        store.write_state(*self)
    }

    /// Saves the mark, with the newest `t` as it stands. It counts only once the file is written:
    /// with a failed write the secure desktop stays without control, and the next press tries again.
    pub fn keep_heard(&mut self, store: &Store) -> io::Result<()> {
        let heard = State { stop_heard: true, ..*self };
        store.write_state(heard)?;
        *self = heard;
        Ok(())
    }
}

/// The helper's folder and the files in it.
pub struct Store {
    folder: PathBuf,
    /// Where the logs go: the log folder in the installed build, the folder itself otherwise.
    logs: PathBuf,
}

impl Store {
    /// The installed build's folder, `%ProgramData%\RigWake\Screen`, with ProgramData as Windows
    /// names it (never the environment). Nothing is made: the install makes the folders, and a
    /// missing one is an error at the first file. Only the installed build asks Windows; any other
    /// build has no installed store.
    pub fn installed() -> io::Result<Store> {
        Store::installed_under(&program_data()?)
    }

    /// The installed build's store under `program_data`, which must be a full path. Nothing is
    /// made or opened.
    pub fn installed_under(program_data: &Path) -> io::Result<Store> {
        if !program_data.is_absolute() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "ProgramData is not a full path"));
        }
        Ok(Store { folder: Which::Screen.path(program_data), logs: Which::Log.path(program_data) })
    }

    /// The development build's folder, `%LOCALAPPDATA%\RigWake\Screen-dev\`, made if it is missing.
    #[cfg(feature = "dev")]
    pub fn development() -> io::Result<Store> {
        Store::under(DEVELOPMENT)
    }

    /// A store in a folder of the test's choosing, its log in it.
    #[cfg(test)]
    pub fn at(folder: PathBuf) -> Store {
        Store { logs: folder.clone(), folder }
    }

    #[cfg(feature = "dev")]
    fn under(parts: &[&str]) -> io::Result<Store> {
        let folder = folder_in(std::env::var_os("LOCALAPPDATA"), parts)?;
        fs::create_dir_all(&folder)?;
        Ok(Store { logs: folder.clone(), folder })
    }

    /// The folder itself.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The folder the logs are in.
    pub fn log_folder(&self) -> &Path {
        &self.logs
    }

    /// screen-pairing.bin, which RigWake Setup writes. Only the installed build reads it.
    pub fn pairing_file(&self) -> PathBuf {
        self.folder.join(PAIRING_FILE)
    }

    /// screen.log.
    pub fn log_file(&self) -> PathBuf {
        self.logs.join(SCREEN_LOG)
    }

    /// service.log, the service's own log beside screen.log.
    pub fn service_log_file(&self) -> PathBuf {
        self.logs.join(SERVICE_LOG)
    }

    /// screen-account.txt, which the install writes: the installer's account.
    pub fn account_file(&self) -> PathBuf {
        self.folder.join(ACCOUNT_FILE)
    }

    /// The installer's account from screen-account.txt: one id, or nothing when the file is
    /// missing, can't be read or holds anything else.
    pub fn read_account(&self) -> Option<AccountId> {
        match read_bytes(&self.account_file(), account::MOST as u64) {
            Bytes::Read(bytes) => account::read(&bytes),
            Bytes::Missing | Bytes::Unreadable => None,
        }
    }

    /// The saved counts. A missing or broken file reads as nothing sent.
    pub fn read_counts(&self) -> Counts {
        read_text(&self.folder.join(COUNTS_FILE)).and_then(|text| Counts::parse(&text)).unwrap_or_default()
    }

    /// Saves the counts.
    pub fn write_counts(&self, counts: &Counts) -> io::Result<()> {
        write_replacing(&self.folder.join(COUNTS_FILE), counts.text().as_bytes())
    }

    /// What screen-state.json holds. A missing or broken file reads as nothing: no `t`, and the stop
    /// keys not heard.
    pub fn read_state(&self) -> State {
        read_text(&self.folder.join(STATE_FILE)).and_then(|text| State::parse(&text)).unwrap_or_default()
    }

    fn write_state(&self, state: State) -> io::Result<()> {
        write_replacing(&self.folder.join(STATE_FILE), state.text().as_bytes())
    }

    /// The pairing file's last-write time, in unix seconds. None when there is no file or its
    /// time can't be read.
    pub fn pairing_file_time(&self) -> Option<u64> {
        let modified = fs::metadata(self.pairing_file()).ok()?.modified().ok()?;
        Some(modified.duration_since(UNIX_EPOCH).ok()?.as_secs())
    }

    /// screen-bond.bin.
    pub fn bond_file(&self) -> PathBuf {
        self.folder.join(BOND_FILE)
    }

    /// screen-control.json.
    pub fn control_file(&self) -> PathBuf {
        self.folder.join(CONTROL_FILE)
    }

    /// The bond kept for pairing `id`. The file is DPAPI-protected for the account the helper runs
    /// as (the system, in the installed core; no machine flag) with
    /// the bond's own entropy, and holds exactly `{"v":1,"p":…,"k":…,"u":…,"d":…,"made":…}`:
    /// `p` the pairing id, `k` the secret as its 43 base64url characters, `u` and `d` two
    /// different channel names of the pairing's form, `made` in unix seconds.
    pub fn read_bond(&self, id: &str) -> Found<Made> {
        let blob = match read_bytes(&self.bond_file(), BOND_MOST_READ) {
            Bytes::Missing => return Found::Missing,
            Bytes::Unreadable => return Found::Unusable,
            Bytes::Read(blob) => blob,
        };
        let Ok(plain) = crypto::unprotect(&blob, BOND_ENTROPY) else {
            return Found::Unusable;
        };
        let plain = Wiped(plain);
        match std::str::from_utf8(&plain.0).ok().and_then(parse_bond) {
            Some((p, made)) if p == id => Found::Ours(made),
            Some(_) => Found::Stale,
            None => Found::Unusable,
        }
    }

    /// Keeps the bond for pairing `id`, written whole or not at all. The text with the secret
    /// in it is wiped once it is protected.
    pub fn write_bond(&self, id: &str, made: &Made) -> io::Result<()> {
        let quoted = |text: &str| Value::from(text).to_string();
        let k = Wiped(base64::encode_url(made.secret.bytes()).into_bytes());
        // Room for the whole text, so it is never moved and copied as it grows.
        let mut plain = Wiped(Vec::with_capacity(512));
        plain.0.extend_from_slice(format!(r#"{{"v":1,"p":{},"k":""#, quoted(id)).as_bytes());
        plain.0.extend_from_slice(&k.0);
        let tail = format!(r#"","u":{},"d":{},"made":{}}}"#, quoted(made.up.as_str()), quoted(made.down.as_str()), made.made);
        plain.0.extend_from_slice(tail.as_bytes());
        let blob = crypto::protect(&plain.0, BOND_ENTROPY).map_err(|error| io::Error::other(error.0))?;
        write_replacing(&self.bond_file(), &blob)
    }

    /// Deletes the bond file, and its temporary file if a write stopped before its rename. True
    /// when there was a bond file.
    pub fn delete_bond(&self) -> bool {
        let _ = fs::remove_file(self.folder.join(format!("{BOND_FILE}.tmp")));
        fs::remove_file(self.bond_file()).is_ok()
    }

    /// The record and the Allow control tick kept for pairing `id`, from
    /// `{"v":1,"p":…,"seen":…,"starts":…,"tries":…,"dead":…,"allow":…}`. A file with no `allow`
    /// reads as the tick off.
    pub fn read_control(&self, id: &str) -> Found<(Record, bool)> {
        let bytes = match read_bytes(&self.control_file(), MOST_READ) {
            Bytes::Missing => return Found::Missing,
            Bytes::Unreadable => return Found::Unusable,
            Bytes::Read(bytes) => bytes,
        };
        match std::str::from_utf8(&bytes).ok().and_then(parse_control) {
            Some((p, kept)) if p == id => Found::Ours(kept),
            Some(_) => Found::Stale,
            None => Found::Unusable,
        }
    }

    /// Keeps the record and the tick for pairing `id`. Nothing in it is secret.
    pub fn write_control(&self, id: &str, record: Record, allow: bool) -> io::Result<()> {
        let text = json::object(&[
            ("v", 1.into()),
            ("p", id.into()),
            ("seen", record.seen.into()),
            ("starts", record.starts.into()),
            ("tries", record.tries.into()),
            ("dead", record.dead.into()),
            ("allow", allow.into()),
        ]);
        write_replacing(&self.control_file(), text.as_bytes())
    }

    /// Deletes the control file. True when there was one.
    pub fn delete_control(&self) -> bool {
        fs::remove_file(self.control_file()).is_ok()
    }

    /// screen-away.json.
    pub fn away_file(&self) -> PathBuf {
        self.folder.join(AWAY_FILE)
    }

    /// screen-awaycode.bin.
    pub fn away_code_file(&self) -> PathBuf {
        self.folder.join(AWAY_CODE_FILE)
    }

    /// screen-port.json, which the install writes.
    pub fn port_file(&self) -> PathBuf {
        self.folder.join(PORT_FILE)
    }

    /// What the away file holds for pairing `id`, from exactly
    /// `{"v":1,"p":…,"on":…,"until":…,"row":…,"all":…,"owed":…,"last_at":…,"last_s":…,"last_ctl":…}`
    /// (plan reading 9): every field in its form, `row` never above `all`. With Lock the PC after away
    /// control unticked, and only then, `"nolock":true` follows as its last field. Nothing in it is
    /// secret.
    pub fn read_away(&self, id: &str) -> Found<away::Record> {
        let bytes = match read_bytes(&self.away_file(), MOST_READ) {
            Bytes::Missing => return Found::Missing,
            Bytes::Unreadable => return Found::Unusable,
            Bytes::Read(bytes) => bytes,
        };
        match std::str::from_utf8(&bytes).ok().and_then(parse_away) {
            Some((p, record)) if p == id => Found::Ours(record),
            Some(_) => Found::Stale,
            None => Found::Unusable,
        }
    }

    /// The away record for the pairing held, as the switch reads it: a missing or unreadable file is
    /// unticked, and is left as it is. A file of another pairing, or any file with no pairing held,
    /// is deleted with the away code's file, and reads as unticked.
    ///
    /// Review finding 3: a file that can't be read or understood may hide a lock owed. It reads as
    /// unticked with no counts and the lock owed, as the service reads it (`read_owed`), so the core
    /// pays it at its start, and a record written from it keeps the mark until it is paid.
    pub fn away_for(&self, id: Option<&str>) -> away::Record {
        let Some(id) = id else {
            self.delete_away();
            return away::Record::default();
        };
        match self.read_away(id) {
            Found::Ours(record) => record,
            Found::Stale => {
                self.delete_away();
                away::Record::default()
            }
            Found::Missing => away::Record::default(),
            Found::Unusable => away::Record { owed: true, ..away::Record::default() },
        }
    }

    /// Stage 3, step 2, Part F (reading 14): whether the away file marks a lock owed, as the service
    /// reads it when the core stays down: of any pairing, since the service knows none. A missing
    /// file owes nothing; one that can't be read or understood is None, which the service counts as
    /// owed. It only reads: the mark stays for the core's next start to clear.
    pub fn read_owed(&self) -> Option<bool> {
        let bytes = match read_bytes(&self.away_file(), MOST_READ) {
            Bytes::Missing => return Some(false),
            Bytes::Unreadable => return None,
            Bytes::Read(bytes) => bytes,
        };
        std::str::from_utf8(&bytes).ok().and_then(parse_away).map(|(_, record)| record.owed)
    }

    /// Keeps the away record for pairing `id`, written whole and flushed to the disk, or not at all.
    pub fn write_away(&self, id: &str, record: &away::Record) -> io::Result<()> {
        write_replacing(&self.away_file(), away_text(id, record).as_bytes())
    }

    /// Deletes the away file and the away code's file, and their temporary files if a write stopped
    /// before its rename. True when there was an away file.
    pub fn delete_away(&self) -> bool {
        let _ = fs::remove_file(self.folder.join(format!("{AWAY_FILE}.tmp")));
        self.delete_away_code();
        fs::remove_file(self.away_file()).is_ok()
    }

    /// screen-timer.json, the times to sleep and to wake.
    pub fn timer_file(&self) -> PathBuf {
        self.folder.join(TIMER_FILE)
    }

    /// The times kept for the pairing held. They belong to it: a file of another pairing, or any file
    /// with no pairing held, is deleted and reads as missing. One that can't be read or understood is
    /// never used, and is left as it is until the next write.
    pub fn timer_for(&self, id: Option<&str>) -> Found<timer::Kept> {
        let read = match (id, read_bytes(&self.timer_file(), MOST_READ)) {
            (None, _) => Found::Stale,
            (Some(_), Bytes::Missing) => Found::Missing,
            (Some(_), Bytes::Unreadable) => Found::Unusable,
            (Some(id), Bytes::Read(bytes)) => match std::str::from_utf8(&bytes).ok().and_then(timer::Kept::parse) {
                Some((p, kept)) if p == id => Found::Ours(kept),
                Some(_) => Found::Stale,
                None => Found::Unusable,
            },
        };
        if read == Found::Stale {
            let _ = fs::remove_file(self.folder.join(format!("{TIMER_FILE}.tmp")));
            let _ = fs::remove_file(self.timer_file());
            return Found::Missing;
        }
        read
    }

    /// Keeps the times for pairing `id`, written whole and flushed to the disk, or not at all.
    pub fn write_timer(&self, id: &str, kept: &timer::Kept) -> io::Result<()> {
        write_replacing(&self.timer_file(), kept.text(id).as_bytes())
    }

    /// The away code, read at each try (plan reading 8): DPAPI-protected for the account the helper
    /// runs as with the code's own entropy, and exactly six digits inside. None when it is missing or
    /// can't be read: every code is then wrong. The plain text is wiped once read.
    pub fn read_away_code(&self) -> Option<AwayCode> {
        let Bytes::Read(blob) = read_bytes(&self.away_code_file(), BOND_MOST_READ) else {
            return None;
        };
        let plain = Wiped(crypto::unprotect(&blob, AWAY_CODE_ENTROPY).ok()?);
        AwayCode::read(&plain.0)
    }

    /// Keeps the away code, written whole and flushed to the disk, or not at all.
    pub fn write_away_code(&self, code: &AwayCode) -> io::Result<()> {
        let blob = crypto::protect(code.digits(), AWAY_CODE_ENTROPY).map_err(|_| io::Error::other("the away code couldn't be protected"))?;
        write_replacing(&self.away_code_file(), &blob)
    }

    /// Deletes the away code's file, and its temporary file. True when there was one.
    pub fn delete_away_code(&self) -> bool {
        let _ = fs::remove_file(self.folder.join(format!("{AWAY_CODE_FILE}.tmp")));
        fs::remove_file(self.away_code_file()).is_ok()
    }

    /// The forwarded port and the home address, from the port file exactly as the install writes it
    /// (plan reading 5): `{"v":1,"port":N,"home":"a.b.c.d"}`, byte for byte, with no byte order mark
    /// and no line end, N from 20000 to 49151 and one private IPv4 address. None for anything else.
    /// The core never writes it.
    pub fn read_port(&self) -> Option<PortFile> {
        let Bytes::Read(bytes) = read_bytes(&self.port_file(), MOST_READ) else {
            return None;
        };
        parse_port(std::str::from_utf8(&bytes).ok()?)
    }
}

/// The port file's two values. Its Debug shows neither: no log holds the port or the address.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PortFile {
    /// The forwarded port, 20000 to 49151.
    pub port: u16,
    /// The PC's home address the router forwards it to: one private IPv4 address.
    pub home: Ipv4Addr,
}

impl std::fmt::Debug for PortFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PortFile(..)")
    }
}

/// The port file's text read strictly: its three fields, and then the same text made again from the
/// values, which must be the file's to the byte.
fn parse_port(text: &str) -> Option<PortFile> {
    let fields = json::exact(text, &["v", "port", "home"])?;
    if fields.get("v")?.as_u64() != Some(1) {
        return None;
    }
    let port = u16::try_from(fields.get("port")?.as_u64()?).ok()?;
    if !(INSTALLED_PORT_LOWEST..=INSTALLED_PORT_HIGHEST).contains(&port) {
        return None;
    }
    let home: Ipv4Addr = fields.get("home")?.as_str()?.parse().ok()?;
    if !home.is_private() {
        return None;
    }
    let again = format!(r#"{{"v":1,"port":{port},"home":"{home}"}}"#);
    (again == text).then_some(PortFile { port, home })
}

/// The away file's text: its ten fields, in their order, with no space, and `nolock` last while Lock
/// the PC after away control is unticked. Ticked, the file is as helper 0.5.0 wrote it.
fn away_text(id: &str, record: &away::Record) -> String {
    let mut fields = vec![
        ("v", 1.into()),
        ("p", id.into()),
        ("on", record.on.into()),
        ("until", record.until.into()),
        ("row", record.row.into()),
        ("all", record.all.into()),
        ("owed", record.owed.into()),
        ("last_at", record.last.at.into()),
        ("last_s", record.last.s.into()),
        ("last_ctl", record.last.ctl.into()),
    ];
    if record.no_lock {
        fields.push(("nolock", true.into()));
    }
    json::object(&fields)
}

/// The pairing id and the record in the away file's text, if it holds exactly its ten fields in
/// their forms, or those and `"nolock":true`, no more wrong in a row than in all, and is to the byte
/// the text the core writes for them (so no field given twice, no space, no other order, and no
/// `nolock` that says anything but true).
fn parse_away(text: &str) -> Option<(String, away::Record)> {
    const FIELDS: [&str; 11] = ["v", "p", "on", "until", "row", "all", "owed", "last_at", "last_s", "last_ctl", "nolock"];
    let (fields, no_lock) = match json::exact(text, &FIELDS[..10]) {
        Some(fields) => (fields, false),
        None => (json::exact(text, &FIELDS)?, true),
    };
    if fields.get("v")?.as_u64() != Some(1) {
        return None;
    }
    let p = fields.get("p")?.as_str()?.to_owned();
    let count = |name: &str| fields.get(name)?.as_u64().and_then(|count| u32::try_from(count).ok());
    let number = |name: &str| fields.get(name)?.as_u64();
    let flag = |name: &str| fields.get(name)?.as_bool();
    let record = away::Record {
        on: flag("on")?,
        until: number("until")?,
        row: count("row")?,
        all: count("all")?,
        owed: flag("owed")?,
        last: away::Last { at: number("last_at")?, s: number("last_s")?, ctl: flag("last_ctl")? },
        no_lock,
    };
    (record.row <= record.all && away_text(&p, &record) == text).then_some((p, record))
}

/// What is kept of the bond in the folder's two files, for the pairing the pairing file holds: the
/// bond in screen-bond.bin, the unbonded pairing's record and the Allow control tick in
/// screen-control.json. A build with the bond that reads the pairing file uses it.
///
/// - A whole file of another pairing is deleted when seen, and so are both files when there is no
///   pairing. A file that can't be read or understood is never used, and left as it is. A
///   damaged control file with a bond leaves the tick off. A damaged bond file, or a damaged
///   control file with no bond, fails the pairing closed: it starts dead (`unreadable`), and
///   nothing of it is written until a new pairing takes its files away.
/// - The tick is never on without a bond.
/// - A pairing file that can't be used holds nothing: nothing is used, written or deleted until
///   it can be read again.
pub struct FileKeep {
    store: Store,
    /// The id of the pairing held. None: no pairing, or one that can't be used.
    held: Option<String>,
    /// The pairing file's time, for the pairing's 10 minutes.
    file_time: Option<u64>,
    made: Option<Made>,
    record: Option<Record>,
    allow: bool,
    /// A file of the pairing held can't be read, and no bond is kept: nothing is written.
    unreadable: bool,
    /// The pairing file can't be used: its files are left as they are.
    unusable: bool,
}

impl FileKeep {
    /// What is kept as the helper starts, for what the pairing file holds. A bond file that goes
    /// with another pairing's files, or with no pairing, is `stale_file`.
    pub fn open(store: &Store, holds: Holds) -> (FileKeep, Option<Removed>) {
        let mut keep = FileKeep {
            store: Store { folder: store.folder.clone(), logs: store.logs.clone() },
            held: None,
            file_time: None,
            made: None,
            record: None,
            allow: false,
            unreadable: false,
            unusable: false,
        };
        let removed = match holds {
            Holds::Pairing(id) => keep.take_up(id),
            Holds::Nothing => keep.delete_files().then_some(Removed::StaleFile),
            Holds::Unusable => {
                keep.unusable = true;
                None
            }
        };
        (keep, removed)
    }

    /// Reads the files for pairing `id`, from now on the one held. A whole file of another
    /// pairing is deleted: `stale_file` when it was the bond file. A bond file that can't be
    /// read, or a control file that can't be read with no bond, makes the pairing `unreadable`.
    fn take_up(&mut self, id: String) -> Option<Removed> {
        let mut stale = false;
        let mut unreadable = false;
        match self.store.read_bond(&id) {
            Found::Ours(made) => self.made = Some(made),
            Found::Stale => stale = self.store.delete_bond(),
            Found::Unusable => unreadable = true,
            Found::Missing => {}
        }
        match self.store.read_control(&id) {
            Found::Ours((record, allow)) => {
                self.record = Some(record);
                self.allow = allow;
            }
            Found::Stale => {
                self.store.delete_control();
            }
            Found::Unusable => unreadable |= self.made.is_none(),
            Found::Missing => {}
        }
        self.unreadable = unreadable;
        self.file_time = self.store.pairing_file_time();
        self.held = Some(id);
        stale.then_some(Removed::StaleFile)
    }

    /// Deletes both files. True when there was a bond file.
    fn delete_files(&self) -> bool {
        let bond = self.store.delete_bond();
        self.store.delete_control();
        bond
    }

    /// Writes the control file for the pairing held: its record, or for a bond with no record
    /// kept, one dated at the bond; and the tick. With no pairing, or nothing of it to keep yet,
    /// nothing is written: a missing file reads as the tick off. True then. False, with nothing
    /// written, while the files are left as they are: the pairing file can't be used, or the
    /// pairing is `unreadable`.
    fn write_control(&self) -> io::Result<bool> {
        if self.unreadable || self.unusable {
            return Ok(false);
        }
        let record = self.record.or_else(|| self.made.as_ref().map(|made| Record { seen: made.made, starts: 0, tries: 0, dead: false }));
        match (&self.held, record) {
            (Some(id), Some(record)) => self.store.write_control(id, record, self.allow).map(|()| true),
            _ => Ok(true),
        }
    }
}

impl Keep for FileKeep {
    fn bond(&self) -> Option<Made> {
        self.made.clone()
    }

    fn setup(&self) -> BondSetup {
        BondSetup { saved: self.record, bonded: self.made.is_some(), file_time: self.file_time, unreadable: self.unreadable }
    }

    fn allow(&self) -> bool {
        self.allow && self.made.is_some()
    }

    fn save_record(&mut self, record: Record) -> io::Result<()> {
        self.record = Some(record);
        self.write_control().map(|_| ())
    }

    fn write_bond(&mut self, made: &Made) -> io::Result<()> {
        let Some(id) = self.held.as_ref().filter(|_| !self.unreadable) else {
            return Err(io::Error::other("no usable pairing is held for the bond"));
        };
        self.store.write_bond(id, made)?;
        self.made = Some(made.clone());
        Ok(())
    }

    /// The tick stands for the run as soon as it is set, so an untick whose write fails, or isn't
    /// made, still holds.
    fn save_allow(&mut self, on: bool) -> io::Result<bool> {
        self.allow = on;
        self.write_control()
    }

    fn pairing(&mut self, holds: Holds) -> Change {
        if let (Holds::Pairing(id), Some(held)) = (&holds, &self.held)
            && id == held
        {
            return Change { same: true, removed: None };
        }
        let had_bond = self.made.is_some();
        let held_before = self.held.take().is_some();
        self.file_time = None;
        self.made = None;
        self.record = None;
        self.allow = false;
        self.unreadable = false;
        self.unusable = false;
        let removed = match holds {
            Holds::Pairing(id) => {
                // The old pairing's files go, then the new one's are read.
                let went = (held_before && self.delete_files()) || had_bond;
                let stale = self.take_up(id);
                if went { Some(Removed::Paired) } else { stale }
            }
            Holds::Nothing => (self.delete_files() || had_bond).then_some(Removed::Unpaired),
            Holds::Unusable => {
                self.unusable = true;
                None
            }
        };
        Change { same: false, removed }
    }
}

/// The pairing id and the bond in the bond file's text, if it holds exactly its six fields in
/// their forms.
fn parse_bond(text: &str) -> Option<(String, Made)> {
    let mut fields = json::exact(text, &["v", "p", "k", "u", "d", "made"])?;
    // Taken out first, so the secret's text is wiped whichever check fails.
    let k = match fields.remove("k") {
        Some(Value::String(k)) => Some(Wiped(k.into_bytes())),
        _ => None,
    };
    if fields.get("v")?.as_u64() != Some(1) {
        return None;
    }
    let p = fields.get("p")?.as_str()?.to_owned();
    let up = pairing::channel(&fields, "u").ok()?;
    let down = pairing::channel(&fields, "d").ok()?;
    if up == down {
        return None;
    }
    let made = fields.get("made")?.as_u64()?;
    let secret = bond::read32(std::str::from_utf8(&k?.0).ok()?)?;
    Some((p, Made { secret: Secret(secret), up, down, made }))
}

/// The pairing id, the record and the tick in the control file's text, if it holds exactly its
/// seven fields in their forms, or the six without `allow`.
fn parse_control(text: &str) -> Option<(String, (Record, bool))> {
    const FIELDS: [&str; 7] = ["v", "p", "seen", "starts", "tries", "dead", "allow"];
    let fields = json::exact(text, &FIELDS).or_else(|| json::exact(text, &FIELDS[..6]))?;
    if fields.get("v")?.as_u64() != Some(1) {
        return None;
    }
    let p = fields.get("p")?.as_str()?.to_owned();
    let count = |name: &str| fields.get(name)?.as_u64().and_then(|count| u32::try_from(count).ok());
    let record = Record {
        seen: fields.get("seen")?.as_u64()?,
        starts: count("starts")?,
        tries: count("tries")?,
        dead: fields.get("dead")?.as_bool()?,
    };
    let allow = match fields.get("allow") {
        Some(value) => value.as_bool()?,
        None => false,
    };
    Some((p, (record, allow)))
}

/// A file's bytes.
enum Bytes {
    Missing,
    Read(Vec<u8>),
    /// It can't be read, or it is longer than allowed.
    Unreadable,
}

/// The file's bytes, at most `most` of them.
fn read_bytes(path: &Path, most: u64) -> Bytes {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Bytes::Missing,
        Err(_) => return Bytes::Unreadable,
    };
    let mut bytes = Vec::new();
    match file.take(most + 1).read_to_end(&mut bytes) {
        Ok(_) if bytes.len() as u64 <= most => Bytes::Read(bytes),
        _ => Bytes::Unreadable,
    }
}

/// Bytes that are wiped when dropped: the bond file's text and its secret while they are read
/// or written.
struct Wiped(Vec<u8>);

impl Drop for Wiped {
    fn drop(&mut self) {
        crypto::wipe(&mut self.0);
    }
}

/// Where ProgramData is, as Windows names it: asked of Windows in the installed build
/// (local/place.rs), and nowhere in any other.
#[cfg(feature = "inject")]
fn program_data() -> io::Result<PathBuf> {
    crate::local::place::program_data()
}

#[cfg(not(feature = "inject"))]
fn program_data() -> io::Result<PathBuf> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "only the installed build asks Windows where ProgramData is"))
}

/// The folder `parts` names under `local_app_data`, which must be a full path.
#[cfg(feature = "dev")]
fn folder_in(local_app_data: Option<OsString>, parts: &[&str]) -> io::Result<PathBuf> {
    let base = PathBuf::from(local_app_data.unwrap_or_default());
    if !base.is_absolute() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not a full path"));
    }
    Ok(parts.iter().fold(base, |path, part| path.join(part)))
}

/// A small file's text, or None if it is missing, unreadable, too long or not UTF-8.
fn read_text(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    File::open(path).ok()?.take(MOST_READ + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MOST_READ {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Writes `bytes` to `<name>.tmp` beside `path`, flushes it to the disk, and renames it over
/// `path` (on Windows the rename replaces an existing file). If anything fails, the
/// temporary file is removed and `path` is left as it was.
pub fn write_replacing(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let Some(name) = path.file_name() else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the path has no file name"));
    };
    let mut temporary = name.to_os_string();
    temporary.push(".tmp");
    let temporary = path.with_file_name(temporary);
    let written = write_synced(&temporary, bytes).and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Writes a whole file and waits until it is on the disk. The file is closed on return, so
/// it can be renamed.
fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// A folder of its own under the system's temporary folder, removed with everything in it
/// when dropped. Tests only: no test opens the real RigWake folder.
#[cfg(test)]
pub(crate) struct TempFolder(PathBuf);

#[cfg(test)]
impl TempFolder {
    pub(crate) fn new() -> TempFolder {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("rigwake-screen-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TempFolder(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bond::{self, BondSetup, Change, Holds, Keep, Made, Record, Removed, Secret};
    use crate::{base64, crypto, pairing};
    use serde_json::Value;

    /// The names in a folder, sorted.
    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_development_folder_is_under_local_app_data() {
        // A made-up folder; nothing is made or opened.
        let local = OsString::from(r"C:\Example\AppData\Local");
        assert_eq!(folder_in(Some(local), DEVELOPMENT).unwrap(), PathBuf::from(r"C:\Example\AppData\Local\RigWake\Screen-dev"));
        for bad in [None, Some(OsString::new()), Some(OsString::from(r"AppData\Local"))] {
            assert!(folder_in(bad.clone(), DEVELOPMENT).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_installed_store_is_under_programdata_as_windows_names_it() {
        // A made-up ProgramData; nothing is made or opened.
        let store = Store::installed_under(Path::new(r"C:\Example\ProgramData")).unwrap();
        let data = PathBuf::from(r"C:\Example\ProgramData\RigWake\Screen");
        assert_eq!(store.folder(), data);
        assert_eq!(store.log_folder(), data.join("log"));
        assert_eq!(store.log_file(), data.join(r"log\screen.log"));
        assert_eq!(store.service_log_file(), data.join(r"log\service.log"));
        assert_eq!(store.pairing_file(), data.join("screen-pairing.bin"));
        assert_eq!(store.bond_file(), data.join("screen-bond.bin"));
        assert_eq!(store.control_file(), data.join("screen-control.json"));
        assert_eq!(store.account_file(), data.join("screen-account.txt"));
        // The folders are the ones the check judges.
        assert_eq!(store.folder(), Which::Screen.path(Path::new(r"C:\Example\ProgramData")));
        assert_eq!(store.log_folder(), Which::Log.path(Path::new(r"C:\Example\ProgramData")));
        // ProgramData must be a full path.
        for bad in ["", r"Example\ProgramData", r"\ProgramData"] {
            assert!(Store::installed_under(Path::new(bad)).is_err(), "{bad}");
        }
        // The store makes nothing: under a real folder, nothing appears.
        let temp = TempFolder::new();
        let store = Store::installed_under(temp.path()).unwrap();
        assert_eq!(store.log_file(), temp.path().join(r"RigWake\Screen\log\screen.log"));
        assert!(names(temp.path()).is_empty());
        // Only the installed build asks Windows where ProgramData is: a test build has no
        // installed store, and never reads the environment for one.
        assert_eq!(Store::installed().err().map(|error| error.kind()), Some(io::ErrorKind::Unsupported));
        // The development build's store keeps its log beside its files.
        let at = Store::at(temp.path().to_path_buf());
        assert_eq!(at.log_folder(), temp.path());
        assert_eq!(at.service_log_file(), temp.path().join("service.log"));
    }

    #[test]
    fn the_account_file_is_read_as_one_id_or_nothing() {
        // Made-up ids of the well-known shapes only.
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        assert_eq!(store.read_account(), None);
        fs::write(store.account_file(), b"S-1-5-32-544\r\n").unwrap();
        assert_eq!(store.read_account(), account::AccountId::parse("S-1-5-32-544"));
        assert!(store.read_account().is_some());
        fs::write(store.account_file(), b"S-1-5-32-544\r\nS-1-5-32-545\r\n").unwrap();
        assert_eq!(store.read_account(), None);
        fs::write(store.account_file(), vec![b' '; account::MOST + 1]).unwrap();
        assert_eq!(store.read_account(), None);
        // A folder in the file's place reads as nothing.
        fs::remove_file(store.account_file()).unwrap();
        fs::create_dir(store.account_file()).unwrap();
        assert_eq!(store.read_account(), None);
    }

    #[test]
    fn write_replacing_leaves_no_temp_file() {
        let temp = TempFolder::new();
        let path = temp.path().join("screen-counts.json");
        write_replacing(&path, b"first").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first");
        write_replacing(&path, b"second, and longer").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second, and longer");
        write_replacing(&path, b"").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"");
        assert_eq!(names(temp.path()), ["screen-counts.json"]);
        // A write that fails (a folder stands where the file goes) leaves no temporary file either.
        let blocked = temp.path().join("screen-state.json");
        fs::create_dir(&blocked).unwrap();
        assert!(write_replacing(&blocked, b"{}").is_err());
        assert!(blocked.is_dir());
        assert_eq!(names(temp.path()), ["screen-counts.json", "screen-state.json"]);
        // A path without a file name is refused.
        assert_eq!(write_replacing(Path::new(""), b"x").unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn counts_and_newest_t_round_trip() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        assert_eq!(store.folder(), temp.path());
        assert_eq!(store.pairing_file(), temp.path().join("screen-pairing.bin"));
        assert_eq!(store.log_file(), temp.path().join("screen.log"));
        // Nothing saved yet.
        assert_eq!(store.read_counts(), Counts::default());
        assert_eq!(store.read_state().newest_t, None);

        let counts = Counts { day: 20_796, sent: 3, stopped_day: Some(20_796) };
        store.write_counts(&counts).unwrap();
        assert_eq!(store.read_counts(), counts);
        assert_eq!(fs::read_to_string(temp.path().join("screen-counts.json")).unwrap(), counts.text());
        let counts = Counts { day: 20_797, sent: 0, stopped_day: None };
        store.write_counts(&counts).unwrap();
        assert_eq!(store.read_counts(), counts);

        let mut state = store.read_state();
        assert_eq!(state, State::default());
        state.keep_newest_t(&store, Some(1_765_000_000)).unwrap();
        assert_eq!(store.read_state().newest_t, Some(1_765_000_000));
        assert_eq!(fs::read_to_string(temp.path().join("screen-state.json")).unwrap(), r#"{"newest_t":1765000000}"#);
        state.keep_newest_t(&store, Some(u64::MAX)).unwrap();
        assert_eq!(store.read_state().newest_t, Some(u64::MAX));
        state.keep_newest_t(&store, None).unwrap();
        assert_eq!(store.read_state().newest_t, None);
        assert_eq!(fs::read_to_string(temp.path().join("screen-state.json")).unwrap(), r#"{"newest_t":null}"#);

        // A restart reads what the last run wrote.
        state.keep_newest_t(&store, Some(1_765_000_100)).unwrap();
        let again = Store::at(temp.path().to_path_buf());
        assert_eq!(again.read_state(), State { newest_t: Some(1_765_000_100), stop_heard: false });
        assert_eq!(again.read_counts(), counts);
        assert_eq!(names(temp.path()), ["screen-counts.json", "screen-state.json"]);
    }

    /// Full access, build step 3, Part C: the mark that the stop keys were heard on the secure
    /// desktop lives beside the newest `t`. Saving one keeps the other, and a write that fails
    /// leaves the mark not set.
    #[test]
    fn the_stop_keys_mark_and_the_newest_t_each_keep_the_other() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let file = temp.path().join("screen-state.json");
        let mut state = store.read_state();
        state.keep_newest_t(&store, Some(1_765_000_000)).unwrap();
        state.keep_heard(&store).unwrap();
        assert_eq!(state, State { newest_t: Some(1_765_000_000), stop_heard: true });
        assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"newest_t":1765000000,"stop_heard":true}"#);
        // A new start, a pairing change, and a core that starts again.
        state.keep_newest_t(&store, Some(1_765_000_060)).unwrap();
        state.keep_newest_t(&store, None).unwrap();
        assert_eq!(store.read_state(), State { newest_t: None, stop_heard: true });
        // A write that fails: the mark is not set, here or in the file.
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        fs::create_dir(temp.path().join("screen-state.json.tmp")).unwrap();
        let mut state = store.read_state();
        assert!(state.keep_heard(&store).is_err());
        assert_eq!(state, State::default());
        assert_eq!(store.read_state(), State::default());
    }

    /// Anything but `true` in the mark's place counts as not set. It takes nothing from the newest
    /// `t`, which keeps an old start out.
    #[test]
    fn a_mark_that_cant_be_read_counts_as_not_set() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let file = temp.path().join("screen-state.json");
        assert!(!store.read_state().stop_heard, "no file");
        for mark in ["false", "null", "1", "\"true\"", "{}", "[true]"] {
            fs::write(&file, format!("{{\"newest_t\":5,\"stop_heard\":{mark}}}")).unwrap();
            assert_eq!(store.read_state(), State { newest_t: Some(5), stop_heard: false }, "{mark}");
        }
        for broken in ["", "{", "true", r#"{"stop_heard":true}"#, r#"{"newest_t":5,"stop_heard":true,"x":1}"#, r#"{"newest_t":"5","stop_heard":true}"#] {
            fs::write(&file, broken).unwrap();
            assert_eq!(store.read_state(), State::default(), "{broken:?}");
        }
        fs::write(&file, r#"{"newest_t":null,"stop_heard":true}"#).unwrap();
        assert_eq!(store.read_state(), State { newest_t: None, stop_heard: true });
        // A folder where the file should be.
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert_eq!(store.read_state(), State::default());
    }

    /// A made-up pairing id, and another.
    const ID: &str = "AAECAwQFBgcICQoLDA0ODw";
    const OTHER_ID: &str = "EBESExQVFhcYGRobHB0eHw";
    /// 2026-12-11 00:00 UTC, in unix seconds.
    const UNIX: u64 = 1_796_774_400;

    /// A made-up bond: b is 32 sevens.
    fn made(unix: u64) -> Made {
        Made { secret: Secret([7; 32]), up: bond::channel_name(&[1; 16]), down: bond::channel_name(&[2; 16]), made: unix }
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|part| part == needle)
    }

    /// The bond file's text with these fields, protected as the helper protects it.
    fn protected_bond(fields: &[(&str, Value)]) -> Vec<u8> {
        crypto::protect(json::object(fields).as_bytes(), b"rigwake-screen bond v1").unwrap()
    }

    /// The six fields of `made(UNIX)` for pairing `ID`, with `name` given `value` (or left out
    /// when `value` is None), and `extra` added.
    fn bond_fields(name: &str, value: Option<Value>, extra: bool) -> Vec<(&'static str, Value)> {
        let made = made(UNIX);
        let mut fields: Vec<(&'static str, Value)> = vec![
            ("v", 1.into()),
            ("p", ID.into()),
            ("k", base64::encode_url(made.secret.bytes()).into()),
            ("u", made.up.as_str().into()),
            ("d", made.down.as_str().into()),
            ("made", UNIX.into()),
        ];
        fields.retain(|(field, _)| *field != name);
        if let Some(value) = value {
            let at = ["v", "p", "k", "u", "d", "made"].iter().position(|field| *field == name).unwrap();
            let field = ["v", "p", "k", "u", "d", "made"][at];
            fields.insert(at, (field, value));
        }
        if extra {
            fields.push(("x", 1.into()));
        }
        fields
    }

    #[test]
    fn the_bond_file_is_protected_for_this_user_and_holds_its_six_fields() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        assert_eq!(store.bond_file(), temp.path().join("screen-bond.bin"));
        assert_eq!(store.read_bond(ID), Found::Missing);
        let made = made(UNIX);
        store.write_bond(ID, &made).unwrap();
        assert_eq!(store.read_bond(ID), Found::Ours(made.clone()));
        // Exactly these fields, in this order, protected with the bond's own entropy.
        let blob = fs::read(store.bond_file()).unwrap();
        let k = base64::encode_url(made.secret.bytes());
        let expected = format!(
            r#"{{"v":1,"p":"{ID}","k":"{k}","u":"{}","d":"{}","made":{UNIX}}}"#,
            made.up.as_str(),
            made.down.as_str()
        );
        assert_eq!(crypto::unprotect(&blob, b"rigwake-screen bond v1").unwrap(), expected.as_bytes());
        assert_eq!(BOND_ENTROPY, b"rigwake-screen bond v1");
        for other in [&b""[..], pairing::ENTROPY, &b"rigwake-screen bond v2"[..]] {
            assert!(crypto::unprotect(&blob, other).is_err());
        }
        // Nothing of it in clear.
        for clear in [k.as_str(), ID, made.up.as_str(), made.down.as_str(), "rigwake"] {
            assert!(!contains(&blob, clear.as_bytes()), "{clear}");
        }
        // Written again: replaced whole, with no temporary file left.
        let newer = Made { made: UNIX + 60, ..made.clone() };
        store.write_bond(ID, &newer).unwrap();
        assert_eq!(store.read_bond(ID), Found::Ours(newer));
        assert_eq!(names(temp.path()), ["screen-bond.bin"]);
    }

    /// Written whole or not at all: a write that fails leaves the file as it was.
    #[test]
    fn a_bond_file_that_cant_be_written_leaves_the_old_one() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        store.write_bond(ID, &made(UNIX)).unwrap();
        fs::create_dir(temp.path().join("screen-bond.bin.tmp")).unwrap();
        assert!(store.write_bond(ID, &made(UNIX + 60)).is_err());
        assert_eq!(store.read_bond(ID), Found::Ours(made(UNIX)));
        // With no file before, none after.
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        fs::create_dir(temp.path().join("screen-bond.bin.tmp")).unwrap();
        assert!(store.write_bond(ID, &made(UNIX)).is_err());
        assert_eq!(store.read_bond(ID), Found::Missing);
    }

    /// Fails closed: a bond file that can't be unprotected for this user with the bond's entropy,
    /// or doesn't hold exactly the six fields in their forms, is never used, and reading it
    /// changes nothing. A whole file of another pairing is stale.
    #[test]
    fn a_damaged_or_foreign_bond_file_is_never_used() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let good = json::object(&bond_fields("", None, false));
        let mut blobs = vec![
            crypto::protect(good.as_bytes(), b"").unwrap(),
            crypto::protect(good.as_bytes(), pairing::ENTROPY).unwrap(),
            crypto::protect(good.as_bytes(), b"rigwake-screen bond v2").unwrap(),
            good.as_bytes().to_vec(),
            b"not a protected blob".to_vec(),
            Vec::new(),
            vec![0; BOND_MOST_READ as usize + 1],
            crypto::protect(b"{\"v\":1,\xff}", BOND_ENTROPY).unwrap(),
            crypto::protect(format!("\u{feff}{good}").as_bytes(), BOND_ENTROPY).unwrap(),
            crypto::protect(b"[]", BOND_ENTROPY).unwrap(),
            crypto::protect(b"{", BOND_ENTROPY).unwrap(),
        ];
        // 32 zero bytes are 43 A's; a last B decodes to the same bytes but isn't their one form.
        let not_its_form = format!("{}B", "A".repeat(42));
        let made = made(UNIX);
        for (name, value) in [
            ("v", None),
            ("v", Some(Value::from(2))),
            ("v", Some(serde_json::json!(1.0))),
            ("v", Some(Value::from("1"))),
            ("p", None),
            ("p", Some(Value::from(5))),
            ("k", None),
            ("k", Some(Value::from(&base64::encode_url(made.secret.bytes())[..42]))),
            ("k", Some(Value::from(format!("{}=", base64::encode_url(made.secret.bytes()))))),
            ("k", Some(Value::from(base64::encode_std(&[0xfb; 32])))),
            ("k", Some(Value::from(not_its_form))),
            ("u", None),
            ("u", Some(Value::from("rws-short"))),
            ("u", Some(Value::from(made.down.as_str()))),
            ("d", Some(Value::from(format!("{}\n", made.down.as_str())))),
            ("made", None),
            ("made", Some(Value::from(-1))),
            ("made", Some(serde_json::json!(1.5))),
        ] {
            blobs.push(protected_bond(&bond_fields(name, value, false)));
        }
        blobs.push(protected_bond(&bond_fields("", None, true)));
        for (at, blob) in blobs.iter().enumerate() {
            fs::write(store.bond_file(), blob).unwrap();
            assert_eq!(store.read_bond(ID), Found::Unusable, "{at}");
            assert_eq!(fs::read(store.bond_file()).unwrap(), *blob, "{at}");
        }
        // The six fields well formed, for another pairing: stale.
        store.write_bond(OTHER_ID, &made).unwrap();
        assert_eq!(store.read_bond(ID), Found::Stale);
        assert_eq!(store.read_bond(OTHER_ID), Found::Ours(made));
        // A folder where the file should be.
        fs::remove_file(store.bond_file()).unwrap();
        fs::create_dir(store.bond_file()).unwrap();
        assert_eq!(store.read_bond(ID), Found::Unusable);
    }

    #[test]
    fn the_control_file_holds_the_record_and_the_tick() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        assert_eq!(store.control_file(), temp.path().join("screen-control.json"));
        assert_eq!(store.read_control(ID), Found::Missing);
        let record = Record { seen: UNIX, starts: 2, tries: 1, dead: false };
        store.write_control(ID, record, true).unwrap();
        assert_eq!(
            fs::read_to_string(store.control_file()).unwrap(),
            format!(r#"{{"v":1,"p":"{ID}","seen":{UNIX},"starts":2,"tries":1,"dead":false,"allow":true}}"#)
        );
        assert_eq!(store.read_control(ID), Found::Ours((record, true)));
        let dead = Record { seen: UNIX, starts: 4, tries: 3, dead: true };
        store.write_control(ID, dead, false).unwrap();
        assert_eq!(store.read_control(ID), Found::Ours((dead, false)));
        assert_eq!(names(temp.path()), ["screen-control.json"]);
        // A file with no `allow` reads as the tick off.
        fs::write(store.control_file(), format!(r#"{{"v":1,"p":"{ID}","seen":5,"starts":0,"tries":0,"dead":false}}"#)).unwrap();
        assert_eq!(store.read_control(ID), Found::Ours((Record { seen: 5, starts: 0, tries: 0, dead: false }, false)));
        // Another pairing's: stale.
        store.write_control(OTHER_ID, record, true).unwrap();
        assert_eq!(store.read_control(ID), Found::Stale);
    }

    /// A control file that can't be read, or doesn't hold its fields in their forms, is never
    /// used: the tick reads as off, and the pairing as never seen.
    #[test]
    fn a_damaged_control_file_is_never_used() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let good = |name: &str, value: &str| {
            let mut fields = vec![
                ("v", "1".to_string()),
                ("p", format!("\"{ID}\"")),
                ("seen", UNIX.to_string()),
                ("starts", "1".into()),
                ("tries", "0".into()),
                ("dead", "false".into()),
                ("allow", "true".into()),
            ];
            fields.retain(|(field, _)| *field != name);
            if !value.is_empty() {
                fields.push((if name.is_empty() { "x" } else { name }, value.into()));
            }
            let inner: Vec<String> = fields.iter().map(|(field, value)| format!("\"{field}\":{value}")).collect();
            format!("{{{}}}", inner.join(","))
        };
        let too_large = format!("{}{}", good("", ""), " ".repeat(MOST_READ as usize));
        let mut texts = vec![String::new(), "{".into(), "null".into(), "[]".into(), format!("\u{feff}{}", good("", "")), too_large];
        for (name, value) in [
            ("v", "2"),
            ("v", "1.0"),
            ("v", "\"1\""),
            ("v", ""),
            ("p", "5"),
            ("p", ""),
            ("seen", "-1"),
            ("seen", "1.5"),
            ("seen", ""),
            ("starts", "4294967296"),
            ("starts", "\"1\""),
            ("tries", "-1"),
            ("tries", ""),
            ("dead", "\"false\""),
            ("dead", "0"),
            ("allow", "1"),
            ("allow", "null"),
            ("", "1"),
        ] {
            texts.push(good(name, value));
        }
        for text in &texts {
            fs::write(store.control_file(), text).unwrap();
            assert_eq!(store.read_control(ID), Found::Unusable, "{text}");
        }
        fs::write(store.control_file(), b"{\"v\":1\xff}").unwrap();
        assert_eq!(store.read_control(ID), Found::Unusable);
        // The well-formed one still reads.
        fs::write(store.control_file(), good("", "")).unwrap();
        assert_eq!(store.read_control(ID), Found::Ours((Record { seen: UNIX, starts: 1, tries: 0, dead: false }, true)));
    }

    #[test]
    fn deleting_a_file_of_the_bonds_says_whether_there_was_one() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        assert!(!store.delete_bond());
        assert!(!store.delete_control());
        store.write_bond(ID, &made(UNIX)).unwrap();
        store.write_control(ID, Record { seen: UNIX, starts: 0, tries: 0, dead: false }, false).unwrap();
        fs::write(store.pairing_file(), b"made-up").unwrap();
        assert!(store.delete_bond());
        assert_eq!(names(temp.path()), ["screen-control.json", "screen-pairing.bin"]);
        assert!(store.delete_control());
        assert!(!store.delete_bond());
        // The pairing file is never touched.
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
        // A bond's temporary file, left by a write that stopped before its rename, goes with
        // the bond, file or none.
        fs::write(temp.path().join("screen-bond.bin.tmp"), b"made-up").unwrap();
        assert!(!store.delete_bond());
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
        store.write_bond(ID, &made(UNIX)).unwrap();
        fs::write(temp.path().join("screen-bond.bin.tmp"), b"made-up").unwrap();
        assert!(store.delete_bond());
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
    }

    #[test]
    fn the_pairing_files_time_is_in_unix_seconds() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        assert_eq!(store.pairing_file_time(), None);
        fs::write(store.pairing_file(), b"made-up").unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let time = store.pairing_file_time().expect("the file's time");
        assert!(time.abs_diff(now) < 120, "{time} {now}");
    }

    // ---- What is kept, in the files ----

    /// A folder with a made-up pairing file, so the pairing file has a time.
    fn paired_folder() -> (TempFolder, Store) {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        fs::write(store.pairing_file(), b"made-up").unwrap();
        (temp, store)
    }

    fn held(id: &str) -> Holds {
        Holds::Pairing(id.into())
    }

    /// A keep for pairing `ID` with a record, the bond and the tick, all written.
    fn bonded_and_ticked(store: &Store) -> FileKeep {
        let (mut keep, _) = FileKeep::open(store, held(ID));
        keep.save_record(Record { seen: UNIX, starts: 1, tries: 1, dead: false }).unwrap();
        keep.write_bond(&made(UNIX + 4)).unwrap();
        keep.save_allow(true).unwrap();
        keep
    }

    #[test]
    fn the_bond_the_record_and_the_tick_outlive_a_restart() {
        let (temp, store) = paired_folder();
        // A pairing never seen: nothing kept, and its 10 minutes from the pairing file's time.
        let (mut keep, removed) = FileKeep::open(&store, held(ID));
        assert_eq!(removed, None);
        let file_time = store.pairing_file_time();
        assert!(file_time.is_some());
        assert_eq!(keep.setup(), BondSetup { saved: None, bonded: false, file_time, unreadable: false });
        assert_eq!((keep.bond(), keep.allow()), (None, false));
        // Its record, then the bond: not ticked until the tick is saved.
        let record = Record { seen: UNIX, starts: 1, tries: 1, dead: false };
        keep.save_record(record).unwrap();
        assert_eq!(store.read_control(ID), Found::Ours((record, false)));
        keep.write_bond(&made(UNIX + 4)).unwrap();
        assert_eq!(keep.bond(), Some(made(UNIX + 4)));
        assert!(!keep.allow());
        keep.save_allow(true).unwrap();
        assert!(keep.allow());
        assert_eq!(store.read_control(ID), Found::Ours((record, true)));
        // A restart reads all three.
        let (keep, removed) = FileKeep::open(&store, held(ID));
        assert_eq!(removed, None);
        assert_eq!(keep.bond(), Some(made(UNIX + 4)));
        assert_eq!(keep.setup(), BondSetup { saved: Some(record), bonded: true, file_time, unreadable: false });
        assert!(keep.allow());
        assert_eq!(names(temp.path()), ["screen-bond.bin", "screen-control.json", "screen-pairing.bin"]);
    }

    /// Unticked at the PC, it stays unticked after a restart. With no record kept (its file
    /// damaged since), the bond's own time stands in for when the pairing was seen.
    #[test]
    fn an_untick_outlives_a_restart() {
        let (_temp, store) = paired_folder();
        let mut keep = bonded_and_ticked(&store);
        keep.save_allow(false).unwrap();
        assert!(!keep.allow());
        let (mut keep, _) = FileKeep::open(&store, held(ID));
        assert!(keep.bond().is_some() && !keep.allow());
        fs::write(store.control_file(), "{").unwrap();
        let (mut keep_again, _) = FileKeep::open(&store, held(ID));
        assert_eq!(keep_again.setup().saved, None);
        keep_again.save_allow(true).unwrap();
        assert_eq!(store.read_control(ID), Found::Ours((Record { seen: UNIX + 4, starts: 0, tries: 0, dead: false }, true)));
        keep.save_allow(false).unwrap();
        assert!(!FileKeep::open(&store, held(ID)).0.allow());
    }

    /// The tick is never on by default: a control file that is damaged, or says ticked with no
    /// bond, reads as off. A file that can't be read with no bond kept fails the pairing closed:
    /// it is `unreadable`, so it starts dead, and nothing of it is written or deleted.
    #[test]
    fn a_damaged_file_leaves_the_tick_off_or_the_pairing_dead() {
        let (temp, store) = paired_folder();
        bonded_and_ticked(&store);
        // The control file damaged: still bonded, the tick off, the pairing as never seen. The
        // owner's next tick writes a new one.
        fs::write(store.control_file(), "{\"v\":1").unwrap();
        let (keep, removed) = FileKeep::open(&store, held(ID));
        assert_eq!(removed, None);
        assert!(keep.bond().is_some() && !keep.allow());
        assert_eq!((keep.setup().saved, keep.setup().unreadable), (None, false));
        // Ticked in the file, but the bond file damaged: no bond, no tick, and unreadable.
        let kept = Record { seen: UNIX, starts: 1, tries: 1, dead: false };
        store.write_control(ID, kept, true).unwrap();
        fs::write(store.bond_file(), b"damaged").unwrap();
        let (mut keep, removed) = FileKeep::open(&store, held(ID));
        assert_eq!(removed, None);
        assert_eq!((keep.bond(), keep.allow()), (None, false));
        let file_time = store.pairing_file_time();
        assert_eq!(keep.setup(), BondSetup { saved: Some(kept), bonded: false, file_time, unreadable: true });
        // Nothing is written: not a record, not the tick, not a bond. Nothing is deleted.
        keep.save_record(Record { seen: UNIX, starts: 1, tries: 1, dead: true }).unwrap();
        assert!(!keep.save_allow(false).unwrap());
        assert!(keep.write_bond(&made(UNIX)).is_err());
        assert_eq!(fs::read(store.bond_file()).unwrap(), b"damaged");
        assert_eq!(store.read_control(ID), Found::Ours((kept, true)));
        assert_eq!(names(temp.path()), ["screen-bond.bin", "screen-control.json", "screen-pairing.bin"]);
        // Ticked in the file, with no bond file at all: no tick, and the record as kept.
        fs::remove_file(store.bond_file()).unwrap();
        let (keep, _) = FileKeep::open(&store, held(ID));
        assert!(!keep.allow());
        assert_eq!(keep.setup(), BondSetup { saved: Some(kept), bonded: false, file_time, unreadable: false });
        // The control file damaged with no bond file: unreadable, and the file left as it is.
        fs::write(store.control_file(), "{\"v\":1").unwrap();
        let (mut keep, _) = FileKeep::open(&store, held(ID));
        assert_eq!(keep.setup(), BondSetup { saved: None, bonded: false, file_time, unreadable: true });
        keep.save_record(Record { seen: UNIX, starts: 0, tries: 0, dead: true }).unwrap();
        assert_eq!(fs::read(store.control_file()).unwrap(), b"{\"v\":1");
        // A new pairing takes the files away as before, and its own start as never seen.
        assert_eq!(keep.pairing(held(OTHER_ID)), Change { same: false, removed: None });
        assert_eq!(keep.setup(), BondSetup { saved: None, bonded: false, file_time, unreadable: false });
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
    }

    /// A bond file or control file of another pairing is deleted when seen: `stale_file` when it
    /// was the bond file. With no pairing at all, both go; with a pairing file that can't be
    /// used, neither does, and nothing is used or written.
    #[test]
    fn at_start_another_pairings_files_are_deleted() {
        let (temp, store) = paired_folder();
        bonded_and_ticked(&store);
        let (keep, removed) = FileKeep::open(&store, held(OTHER_ID));
        assert_eq!(removed, Some(Removed::StaleFile));
        assert_eq!((keep.bond(), keep.allow(), keep.setup().saved), (None, false, None));
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
        // Only a control file of another pairing: deleted, with no bond said to have gone.
        store.write_control(ID, Record { seen: UNIX, starts: 0, tries: 0, dead: false }, false).unwrap();
        assert_eq!(FileKeep::open(&store, held(OTHER_ID)).1, None);
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
        // No pairing: both go, whatever they hold.
        bonded_and_ticked(&store);
        let (keep, removed) = FileKeep::open(&store, Holds::Nothing);
        assert_eq!(removed, Some(Removed::StaleFile));
        assert_eq!((keep.bond(), keep.allow()), (None, false));
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
        fs::write(store.control_file(), "{").unwrap();
        assert_eq!(FileKeep::open(&store, Holds::Nothing).1, None);
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
        // A pairing file that can't be used: nothing deleted, used or written.
        bonded_and_ticked(&store);
        let (mut keep, removed) = FileKeep::open(&store, Holds::Unusable);
        assert_eq!(removed, None);
        assert_eq!((keep.bond(), keep.allow(), keep.setup().saved), (None, false, None));
        assert!(keep.write_bond(&made(UNIX)).is_err());
        assert_eq!(keep.bond(), None);
        keep.save_record(Record { seen: UNIX, starts: 9, tries: 0, dead: false }).unwrap();
        assert!(!keep.save_allow(false).unwrap());
        assert_eq!(store.read_bond(ID), Found::Ours(made(UNIX + 4)));
        assert_eq!(store.read_control(ID), Found::Ours((Record { seen: UNIX, starts: 1, tries: 1, dead: false }, true)));
    }

    #[test]
    fn a_new_pairing_or_none_takes_the_bond_and_its_files() {
        let (temp, store) = paired_folder();
        let mut keep = bonded_and_ticked(&store);
        // The same pairing read again: nothing changes.
        assert_eq!(keep.pairing(held(ID)), Change { same: true, removed: None });
        assert!(keep.bond().is_some() && keep.allow());
        // A new pairing: the old one's bond, record and tick go, files and all.
        assert_eq!(keep.pairing(held(OTHER_ID)), Change { same: false, removed: Some(Removed::Paired) });
        assert_eq!((keep.bond(), keep.allow()), (None, false));
        assert_eq!(keep.setup(), BondSetup { saved: None, bonded: false, file_time: store.pairing_file_time(), unreadable: false });
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
        // From now on it keeps the new pairing's.
        let record = Record { seen: UNIX + 100, starts: 0, tries: 0, dead: false };
        keep.save_record(record).unwrap();
        assert_eq!(store.read_control(OTHER_ID), Found::Ours((record, false)));
        // No pairing: with no bond, nothing is said to have gone, but the record goes.
        assert_eq!(keep.pairing(Holds::Nothing), Change { same: false, removed: None });
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
        // With one: unpaired.
        let mut keep = bonded_and_ticked(&store);
        assert_eq!(keep.pairing(Holds::Nothing), Change { same: false, removed: Some(Removed::Unpaired) });
        assert_eq!((keep.bond(), keep.allow()), (None, false));
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
        // Setup deleted the bond file itself: the bond still goes with the pairing.
        let mut keep = bonded_and_ticked(&store);
        fs::remove_file(store.bond_file()).unwrap();
        assert_eq!(keep.pairing(held(OTHER_ID)), Change { same: false, removed: Some(Removed::Paired) });
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
    }

    /// A pairing file that can't be used for a while: what was kept is not used, and its files
    /// stay. The same pairing back gives the bond and the tick back, as a restart would.
    #[test]
    fn a_pairing_file_unusable_for_a_while_leaves_the_files() {
        let (temp, store) = paired_folder();
        let mut keep = bonded_and_ticked(&store);
        assert_eq!(keep.pairing(Holds::Unusable), Change { same: false, removed: None });
        assert_eq!((keep.bond(), keep.allow()), (None, false));
        // Unticked by the pairing's going: the files are left as they are, so it isn't saved.
        assert!(!keep.save_allow(false).unwrap());
        assert_eq!(names(temp.path()), ["screen-bond.bin", "screen-control.json", "screen-pairing.bin"]);
        assert_eq!(keep.pairing(held(ID)), Change { same: false, removed: None });
        assert_eq!(keep.bond(), Some(made(UNIX + 4)));
        assert!(keep.allow());
        // Another pairing back instead: the files are stale.
        assert_eq!(keep.pairing(Holds::Unusable), Change { same: false, removed: None });
        assert_eq!(keep.pairing(held(OTHER_ID)), Change { same: false, removed: Some(Removed::StaleFile) });
        assert_eq!(names(temp.path()), ["screen-pairing.bin"]);
    }

    /// If the write after an untick fails, the tick is still off for the run. A bond that can't
    /// be written isn't kept.
    #[test]
    fn a_write_that_fails_leaves_the_tick_off_and_no_bond() {
        let (temp, store) = paired_folder();
        let mut keep = bonded_and_ticked(&store);
        fs::create_dir(temp.path().join("screen-control.json.tmp")).unwrap();
        assert!(keep.save_allow(false).is_err());
        assert!(!keep.allow());
        // The file still says ticked: the next run reads that.
        assert_eq!(store.read_control(ID), Found::Ours((Record { seen: UNIX, starts: 1, tries: 1, dead: false }, true)));
        let (mut keep, _) = FileKeep::open(&store, held(OTHER_ID));
        fs::create_dir(temp.path().join("screen-bond.bin.tmp")).unwrap();
        assert!(keep.write_bond(&made(UNIX)).is_err());
        assert_eq!(keep.bond(), None);
        assert!(!keep.setup().bonded);
    }

    #[test]
    fn a_broken_file_reads_as_empty() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let state = temp.path().join("screen-state.json");
        let counts = temp.path().join("screen-counts.json");
        let too_large = format!("{{\"newest_t\":5}}{}", " ".repeat(MOST_READ as usize));
        for broken in [
            "",
            "{",
            "null",
            "[]",
            "5",
            r#"{"newest_t":-1}"#,
            r#"{"newest_t":1.5}"#,
            r#"{"newest_t":"5"}"#,
            r#"{"newest_t":5,"x":1}"#,
            r#"{"day":20796,"sent":2}"#,
            r#"{"day":20796,"sent":-2,"stopped":null}"#,
            r#"{"day":20796,"sent":2,"stopped":null,"x":1}"#,
            "\u{feff}{\"newest_t\":5}",
            too_large.as_str(),
        ] {
            fs::write(&state, broken).unwrap();
            fs::write(&counts, broken).unwrap();
            assert_eq!(store.read_state(), State::default(), "{broken:?}");
            assert_eq!(store.read_counts(), Counts::default(), "{broken:?}");
        }
        // Not UTF-8.
        fs::write(&state, b"{\"newest_t\":5\xff}").unwrap();
        assert_eq!(store.read_state().newest_t, None);
        // A folder where a file should be.
        fs::remove_file(&counts).unwrap();
        fs::create_dir(&counts).unwrap();
        assert_eq!(store.read_counts(), Counts::default());
        // The well-formed ones still read.
        fs::write(&state, " {\"newest_t\":5}\n").unwrap();
        assert_eq!(store.read_state().newest_t, Some(5));
    }

    // ---- Stage 3, build step 2, Part C: the away file, the away code's file, the port file ----

    use crate::away::{self, AwayCode, Last};

    /// A made-up pairing id, and another.
    const OURS: &str = "made-up-pairing-ours";
    const THEIRS: &str = "made-up-pairing-theirs";

    /// A ticked record with every field set, so each is seen to come back.
    fn ticked() -> away::Record {
        away::Record { on: true, until: 1_766_400_000, row: 3, all: 7, owed: true, last: Last { at: 1_766_300_000, s: 640, ctl: true }, no_lock: false }
    }

    /// The same with Lock the PC after away control unticked, and its file's text: the ten fields
    /// and one more, last.
    fn unticked_lock() -> away::Record {
        away::Record { no_lock: true, ..ticked() }
    }

    fn with_nolock(value: &str) -> String {
        let ten = away_text(OURS, &ticked());
        format!(r#"{},"nolock":{value}}}"#, &ten[..ten.len() - 1])
    }

    /// The away file's text with these ten fields, as the core writes it.
    fn away_text(p: &str, record: &away::Record) -> String {
        format!(
            r#"{{"v":1,"p":"{p}","on":{},"until":{},"row":{},"all":{},"owed":{},"last_at":{},"last_s":{},"last_ctl":{}}}"#,
            record.on, record.until, record.row, record.all, record.owed, record.last.at, record.last.s, record.last.ctl
        )
    }

    /// A made-up code from fixed digits.
    fn code(digits: &[u8; 6]) -> AwayCode {
        AwayCode::read(digits).expect("six digits")
    }

    #[test]
    fn the_away_file_keeps_its_ten_fields() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        assert_eq!(store.away_file(), temp.path().join("screen-away.json"));
        store.write_away(OURS, &ticked()).unwrap();
        // Exactly the ten fields, in their order, nothing more.
        assert_eq!(fs::read_to_string(store.away_file()).unwrap(), away_text(OURS, &ticked()));
        assert_eq!(store.read_away(OURS), Found::Ours(ticked()));
        assert_eq!(store.read_away(THEIRS), Found::Stale);
        // Written whole, by the one replacing write: no temporary file stays.
        assert_eq!(names(temp.path()), ["screen-away.json"]);
        assert_eq!(core_of_store().matches("write_replacing(&self.away_file(), ").count(), 1);
    }

    /// This file's code, its tests left out.
    fn core_of_store() -> &'static str {
        let code = include_str!("store.rs");
        &code[..code.find("mod tests {").expect("the tests")]
    }

    /// Review finding 3: what an away file that can't be read or understood reads as: unticked, no
    /// counts, and a lock owed, as the service reads it (`read_owed`).
    fn unusable() -> away::Record {
        away::Record { owed: true, ..away::Record::default() }
    }

    #[test]
    fn a_missing_or_unreadable_away_file_reads_as_unticked() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        // Missing: unticked, nothing owed.
        assert_eq!(store.read_away(OURS), Found::Missing);
        assert_eq!(store.away_for(Some(OURS)), away::Record::default());
        assert!(!away::Record::default().on);
        assert!(!unusable().on);
        // Unreadable, each way: never used, and left as it is (a new tick writes it whole). Unticked,
        // with a lock owed.
        let good = away_text(OURS, &ticked());
        let too_long = format!("{}{}", good, " ".repeat(5_000));
        let bad: Vec<String> = vec![
            String::new(),
            "null".into(),
            "{}".into(),
            good.replace(r#""v":1"#, r#""v":2"#),
            good.replace(r#""on":true"#, r#""on":1"#),
            good.replace(r#""on":true"#, r#""on":"true""#),
            good.replace(r#""until":1766400000"#, r#""until":-1"#),
            good.replace(r#""until":1766400000"#, r#""until":1.5"#),
            good.replace(r#""row":3"#, r#""row":4294967296"#),
            // More wrong in a row than in all can never have been written.
            good.replace(r#""row":3"#, r#""row":8"#),
            good.replace(r#""owed":true"#, r#""owed":null"#),
            good.replace(r#""last_ctl":true"#, r#""last_ctl":0"#),
            good.replace(r#""p":"made-up-pairing-ours""#, r#""p":5"#),
            good.replace(r#","last_s":640"#, ""),
            format!("\u{feff}{good}"),
            too_long,
        ];
        for text in &bad {
            fs::write(store.away_file(), text).unwrap();
            assert_eq!(store.read_away(OURS), Found::Unusable, "{text:?}");
            assert_eq!(store.away_for(Some(OURS)), unusable(), "{text:?}");
            assert_eq!(fs::read_to_string(store.away_file()).unwrap(), *text, "left as it is");
        }
        // Not UTF-8.
        fs::write(store.away_file(), b"{\"v\":1\xff}").unwrap();
        assert_eq!(store.read_away(OURS), Found::Unusable);
        // A folder where the file should be.
        fs::remove_file(store.away_file()).unwrap();
        fs::create_dir(store.away_file()).unwrap();
        assert_eq!(store.read_away(OURS), Found::Unusable);
        assert_eq!(store.away_for(Some(OURS)), unusable());
    }

    /// Review finding 3: an away file the core can't read keeps the lock it may owe. It reads as
    /// unticked with a lock owed, as the service reads it; a record written from it keeps the mark,
    /// so a new code or tick can't write it away; once the lock is paid the file is written whole
    /// with no mark, and is owed no more.
    #[test]
    fn an_unreadable_away_file_owes_a_lock_once() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        fs::write(store.away_file(), "not an away file").unwrap();
        assert_eq!(store.read_owed(), None, "the service counts it as owed");
        let read = store.away_for(Some(OURS));
        assert_eq!(read, unusable());
        // A record built from it keeps the mark.
        store.write_away(OURS, &away::Record { on: false, until: 0, row: 0, all: 0, ..read }).unwrap();
        assert_eq!(store.away_for(Some(OURS)), unusable());
        assert_eq!(store.read_owed(), Some(true));
        // Paid: the mark is gone, and reads gone.
        store.write_away(OURS, &away::Record { owed: false, ..store.away_for(Some(OURS)) }).unwrap();
        assert_eq!(store.away_for(Some(OURS)), away::Record::default());
        assert_eq!(store.read_owed(), Some(false));
    }

    #[test]
    fn an_away_file_with_an_eleventh_field_is_unreadable() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let good = away_text(OURS, &ticked());
        fs::write(store.away_file(), &good).unwrap();
        assert_eq!(store.read_away(OURS), Found::Ours(ticked()));
        for eleventh in [r#","x":1}"#, r#","code":"123456"}"#, r#","on":true}"#, r#","pass":"x"}"#] {
            let text = format!("{}{eleventh}", &good[..good.len() - 1]);
            fs::write(store.away_file(), &text).unwrap();
            assert_eq!(store.read_away(OURS), Found::Unusable, "{text}");
            assert_eq!(store.away_for(Some(OURS)), unusable(), "{text}");
        }
    }

    // ---- The lock at the end as a setting (the unlock and end-lock plan, part H4) ----

    /// With the lock at the end ticked, as installed, the file is to the byte the one helper 0.5.0
    /// writes and reads, and a file of 0.5.0 reads as ticked.
    #[test]
    fn a_ticked_file_is_ten_fields_as_before() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        store.write_away(OURS, &ticked()).unwrap();
        let before = r#"{"v":1,"p":"made-up-pairing-ours","on":true,"until":1766400000,"row":3,"all":7,"owed":true,"last_at":1766300000,"last_s":640,"last_ctl":true}"#;
        assert_eq!(fs::read_to_string(store.away_file()).unwrap(), before);
        fs::write(store.away_file(), before).unwrap();
        assert_eq!(store.read_away(OURS), Found::Ours(ticked()));
        assert!(!store.away_for(Some(OURS)).no_lock);
    }

    #[test]
    fn an_unticked_file_has_nolock_true_last() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        store.write_away(OURS, &unticked_lock()).unwrap();
        assert_eq!(fs::read_to_string(store.away_file()).unwrap(), with_nolock("true"));
        assert_eq!(store.read_away(OURS), Found::Ours(unticked_lock()));
        assert_eq!(store.away_for(Some(OURS)), unticked_lock());
        // The service still reads the mark of the lock owed in it.
        assert_eq!(store.read_owed(), Some(true));
        store.write_away(OURS, &away::Record { owed: false, ..unticked_lock() }).unwrap();
        assert_eq!(store.read_owed(), Some(false));
        // Ticked again: the ten fields.
        store.write_away(OURS, &ticked()).unwrap();
        assert_eq!(fs::read_to_string(store.away_file()).unwrap(), away_text(OURS, &ticked()));
    }

    /// The untick is written in one way only: `"nolock":true`, last.
    #[test]
    fn nolock_false_or_any_other_value_is_unusable() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let good = with_nolock("true");
        let mut bad: Vec<String> = ["false", "1", "0", "null", r#""true""#, "[true]"].map(with_nolock).to_vec();
        bad.extend([
            good.replace(r#""nolock":true"#, r#""nolock":true,"nolock":true"#),
            good.replace(r#""nolock":true"#, r#""nolock":true,"x":1"#),
            good.replace(r#""nolock":true"#, r#""no_lock":true"#),
            good.replace(r#""nolock":true"#, r#""nolock": true"#),
            // Not last.
            good.replace(r#","nolock":true"#, "").replace(r#""v":1,"#, r#""v":1,"nolock":true,"#),
            // In the place of another field.
            good.replace(r#","last_ctl":true"#, ""),
        ]);
        for text in &bad {
            fs::write(store.away_file(), text).unwrap();
            assert_eq!(store.read_away(OURS), Found::Unusable, "{text}");
            assert_eq!(store.read_owed(), None, "{text}");
        }
    }

    /// A file that can't be read or understood is never an untick: the lock stands, and one is owed.
    #[test]
    fn an_unusable_file_reads_lock_on_and_owed() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        for text in ["", "not an away file", &with_nolock("false"), &with_nolock("true")[..40]] {
            fs::write(store.away_file(), text).unwrap();
            let read = store.away_for(Some(OURS));
            assert!(!read.no_lock && read.owed && !read.on, "{text}");
        }
    }

    /// Rule 8: a new pairing and an Unpair start with the lock ticked: another pairing's untick
    /// goes with its file.
    #[test]
    fn away_for_a_new_pairing_reads_lock_on() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        for id in [Some(OURS), None] {
            store.write_away(THEIRS, &unticked_lock()).unwrap();
            assert_eq!(store.away_for(id), away::Record::default(), "{id:?}");
            assert!(!store.away_for(id).no_lock);
            assert!(names(temp.path()).is_empty(), "{:?}", names(temp.path()));
        }
    }

    #[test]
    fn another_pairings_away_files_are_deleted() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let both = |store: &Store| {
            store.write_away(THEIRS, &ticked()).unwrap();
            store.write_away_code(&code(b"482913")).unwrap();
            fs::write(temp.path().join("screen-away.json.tmp"), b"half").unwrap();
            fs::write(temp.path().join("screen-awaycode.bin.tmp"), b"half").unwrap();
        };
        // Another pairing's: both files go, their temporary files too, and it reads as unticked.
        both(&store);
        assert_eq!(store.away_for(Some(OURS)), away::Record::default());
        assert!(names(temp.path()).is_empty(), "{:?}", names(temp.path()));
        // No pairing at all: the same.
        both(&store);
        assert_eq!(store.away_for(None), away::Record::default());
        assert!(names(temp.path()).is_empty(), "{:?}", names(temp.path()));
        // The pairing's own: kept, both files.
        store.write_away(OURS, &ticked()).unwrap();
        store.write_away_code(&code(b"482913")).unwrap();
        assert_eq!(store.away_for(Some(OURS)), ticked());
        assert_eq!(names(temp.path()), ["screen-away.json", "screen-awaycode.bin"]);
        assert_eq!(store.read_away_code(), Some(code(b"482913")));
        // Deleting says whether there was an away file.
        assert!(store.delete_away());
        assert!(!store.delete_away());
        assert!(names(temp.path()).is_empty());
        // No other file of the folder goes with them.
        fs::write(store.bond_file(), b"x").unwrap();
        store.write_away(THEIRS, &ticked()).unwrap();
        let _ = store.away_for(Some(OURS));
        assert_eq!(names(temp.path()), ["screen-bond.bin"]);
    }

    // ---- The Timer's file ----

    use crate::timer::{Kept, Rule, Times};

    /// Times with something set, so they are seen to come back.
    fn some_times() -> Kept {
        let sleep = Rule { on: true, at: 23 * 60 + 30, days: 0b001_1111 };
        Kept { times: Times { once: Some(1_766_400_000), sleep, ..Times::default() }, n: 3, from: 1_766_300_000, heard: Some(1_766_300_001) }
    }

    #[test]
    fn the_timers_file_belongs_to_its_pairing() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        assert_eq!(store.timer_file(), temp.path().join("screen-timer.json"));
        assert_eq!(store.timer_for(Some(OURS)), Found::Missing);
        store.write_timer(OURS, &some_times()).unwrap();
        assert_eq!(fs::read_to_string(store.timer_file()).unwrap(), some_times().text(OURS));
        assert_eq!(store.timer_for(Some(OURS)), Found::Ours(some_times()));
        // Written whole, by the one replacing write: no temporary file stays.
        assert_eq!(names(temp.path()), ["screen-timer.json"]);
        assert_eq!(core_of_store().matches("write_replacing(&self.timer_file(), ").count(), 1);
    }

    #[test]
    fn another_pairings_times_are_deleted() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        for id in [Some(OURS), None] {
            store.write_timer(THEIRS, &some_times()).unwrap();
            store.write_away(OURS, &ticked()).unwrap();
            fs::write(temp.path().join("screen-timer.json.tmp"), b"half").unwrap();
            assert_ne!(store.timer_for(id), Found::Ours(some_times()), "{id:?}");
            // Its temporary file too, and no other file of the folder.
            assert_eq!(names(temp.path()), ["screen-away.json"], "{id:?}");
        }
        // With no pairing there are no times, not even a file that can't be read.
        fs::write(store.timer_file(), b"{").unwrap();
        assert_eq!(store.timer_for(None), Found::Missing);
        assert_eq!(names(temp.path()), ["screen-away.json"]);
    }

    #[test]
    fn a_timers_file_that_cant_be_read_is_never_used_and_stays() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        for bad in [&b"{"[..], b"", b"\xff", &[b' '; 5_000]] {
            fs::write(store.timer_file(), bad).unwrap();
            assert_eq!(store.timer_for(Some(OURS)), Found::Unusable);
            assert_eq!(fs::read(store.timer_file()).unwrap(), bad);
        }
    }

    #[test]
    fn the_code_file_is_protected_and_wiped() {
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        assert_eq!(store.away_code_file(), temp.path().join("screen-awaycode.bin"));
        assert_eq!(store.read_away_code(), None, "missing");
        store.write_away_code(&code(b"042917")).unwrap();
        let blob = fs::read(store.away_code_file()).unwrap();
        // Protected: the digits are not in the file, and it opens only with its own entropy text.
        assert!(!blob.windows(6).any(|six| six == b"042917"));
        assert_eq!(crypto::unprotect(&blob, AWAY_CODE_ENTROPY).unwrap(), b"042917");
        assert!(crypto::unprotect(&blob, BOND_ENTROPY).is_err());
        assert!(crypto::unprotect(&blob, b"").is_err());
        assert_ne!(AWAY_CODE_ENTROPY, BOND_ENTROPY);
        // Leading zeros are kept.
        assert_eq!(store.read_away_code(), Some(code(b"042917")));
        assert_ne!(store.read_away_code(), Some(code(b"429170")));
        // Strict: exactly six digits under its own entropy, else no code (every code is then wrong).
        for plain in [&b"04291"[..], b"0429170", b"04291a", b" 42917", b"", b"042917\n"] {
            fs::write(store.away_code_file(), crypto::protect(plain, AWAY_CODE_ENTROPY).unwrap()).unwrap();
            assert_eq!(store.read_away_code(), None, "{plain:?}");
        }
        fs::write(store.away_code_file(), crypto::protect(b"042917", BOND_ENTROPY).unwrap()).unwrap();
        assert_eq!(store.read_away_code(), None, "the bond's entropy");
        fs::write(store.away_code_file(), b"042917").unwrap();
        assert_eq!(store.read_away_code(), None, "unprotected");
        fs::write(store.away_code_file(), vec![7u8; 70_000]).unwrap();
        assert_eq!(store.read_away_code(), None, "too long");
        // Deleted, its temporary file too.
        store.write_away_code(&code(b"042917")).unwrap();
        fs::write(temp.path().join("screen-awaycode.bin.tmp"), b"half").unwrap();
        assert!(store.delete_away_code());
        assert!(!store.delete_away_code());
        assert!(names(temp.path()).is_empty());
        // Wiped: the plain text is held only as wiped bytes, read and written; the digits go to
        // nothing but the protect call and the code.
        let core = core_of_store();
        let read = &core[core.find("pub fn read_away_code(").unwrap()..core.find("pub fn write_away_code(").unwrap()];
        assert!(read.contains("let plain = Wiped(crypto::unprotect(&blob, AWAY_CODE_ENTROPY).ok()?);"), "{read}");
        assert!(read.contains("AwayCode::read(&plain.0)"), "{read}");
        let write = &core[core.find("pub fn write_away_code(").unwrap()..core.find("pub fn delete_away_code(").unwrap()];
        assert!(write.contains("crypto::protect(code.digits(), AWAY_CODE_ENTROPY)"), "{write}");
        assert_eq!(core.matches("AWAY_CODE_ENTROPY").count(), 3, "its constant, one protect, one unprotect");
    }

    #[test]
    fn the_port_file_takes_20000_to_49151_and_one_home_address() {
        use std::net::Ipv4Addr;
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        assert_eq!(store.port_file(), temp.path().join("screen-port.json"));
        assert_eq!(store.read_port(), None, "missing");
        // Exactly as the install writes it: no byte order mark, no line end, the three fields in
        // their order. Made-up home addresses of the three private blocks.
        let file = |port: &str, home: &str| format!(r#"{{"v":1,"port":{port},"home":"{home}"}}"#);
        for (port, home) in [(20_000u16, Ipv4Addr::new(192, 168, 1, 20)), (49_151, Ipv4Addr::new(10, 0, 0, 7)), (31_337, Ipv4Addr::new(172, 16, 4, 2))] {
            fs::write(store.port_file(), file(&port.to_string(), &home.to_string())).unwrap();
            assert_eq!(store.read_port(), Some(PortFile { port, home }));
        }
        let bad = [
            file("19999", "192.168.1.20"),
            file("49152", "192.168.1.20"),
            file("0", "192.168.1.20"),
            file("65536", "192.168.1.20"),
            file("020000", "192.168.1.20"),
            file("31337", "192.168.001.20"),
            file("31337", "8.8.4.4"),
            file("31337", "127.0.0.1"),
            file("31337", "169.254.1.2"),
            file("31337", "0.0.0.0"),
            file("31337", "192.168.1"),
            file("31337", "192.168.1.20 "),
            file("31337", "192.168.1.20,10.0.0.7"),
            file("31337", "example.test"),
            file("\"31337\"", "192.168.1.20"),
            file("31337.0", "192.168.1.20"),
            r#"{"v":2,"port":31337,"home":"192.168.1.20"}"#.to_string(),
            r#"{"port":31337,"v":1,"home":"192.168.1.20"}"#.to_string(),
            r#"{"v":1, "port":31337,"home":"192.168.1.20"}"#.to_string(),
            r#"{"v":1,"port":31337,"home":"192.168.1.20","x":1}"#.to_string(),
            r#"{"v":1,"port":31337}"#.to_string(),
            r#"{"v":1,"port":31337,"home":"192.168.1.20","home":"10.0.0.7"}"#.to_string(),
            r#"{"v":1,"port":31337,"port":31338,"home":"192.168.1.20"}"#.to_string(),
            format!("\u{feff}{}", file("31337", "192.168.1.20")),
            format!("{}\r\n", file("31337", "192.168.1.20")),
            format!("{}\n", file("31337", "192.168.1.20")),
            String::new(),
        ];
        for text in &bad {
            fs::write(store.port_file(), text).unwrap();
            assert_eq!(store.read_port(), None, "{text:?}");
        }
        // The core only reads it: no write, no delete of it under src/ outside the tests.
        let core = core_of_store();
        assert_eq!(core.matches("self.port_file()").count(), 1, "one read");
        assert!(!core.contains("PORT_FILE}.tmp"));
        // Its Debug names no number and no address: the log never holds either.
        let read = PortFile { port: 31_337, home: Ipv4Addr::new(192, 168, 1, 20) };
        assert_eq!(format!("{read:?}"), "PortFile(..)");
    }
}
