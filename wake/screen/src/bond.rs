//! The one-time bond: its hashes and its code, and its rules.
//!
//! After a new pairing, the bond swaps the QR key for a fresh secret `b`, with the owner comparing
//! a 6-digit code on both screens. The code comes from both ends' certificate fingerprints, and
//! the phone commits to its random number before it sees the helper's, so nobody in the middle can
//! steer it. The hashes, from the design:
//!
//! - c = SHA-256("rws-bond c1" ‖ nP)
//! - T = SHA-256("rws-bond t1" ‖ fp_pc ‖ fp_phone ‖ sid ‖ nP ‖ nH)
//! - the code = the first 4 bytes of T, big-endian, mod 1,000,000
//!
//! The labels are ASCII with no end mark, and the sid is its 8 bytes. The page and the offline
//! tool make the same values: the shared vectors' `bond` entry holds them.
//!
//! The rules are a pure state machine, `Bond`, as `control.rs` is for the grant: the session hands
//! it what happened, with the time, and it puts the orders in `Out` in order. It reads no file,
//! opens no window and sends nothing itself, so the tests run on a made-up clock.
//!
//! Design: "What changes for a pairing", "The one-time bond", "Allow control at the PC" and
//! "Logging" in docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.

use std::fmt;
use std::io;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::base64;
use crate::crypto::{self, CryptoError};
use crate::envelope::{Keys, Sid};
use crate::json;
use crate::log::LogLine;
use crate::session::Now;
use crate::signal::ntfy::Channel;

/// The label of the phone's commitment `c`.
pub const C_LABEL: &[u8] = b"rws-bond c1";
/// The label of the transcript hash `T`.
pub const T_LABEL: &[u8] = b"rws-bond t1";

/// The phone's commitment to its random number: c = SHA-256("rws-bond c1" ‖ nP).
pub fn commitment(n_p: &[u8; 32]) -> Result<[u8; 32], CryptoError> {
    crypto::sha256(&[C_LABEL, n_p].concat())
}

/// The two certificate fingerprints the link checked in its handshake: the helper's (`pc`) and
/// the page's (`phone`), as SHA-256's 32 bytes each. Debug shows neither.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Prints {
    pub pc: [u8; 32],
    pub phone: [u8; 32],
}

impl fmt::Debug for Prints {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Prints").finish_non_exhaustive()
    }
}

/// The transcript hash: T = SHA-256("rws-bond t1" ‖ fp_pc ‖ fp_phone ‖ sid ‖ nP ‖ nH).
pub fn transcript(prints: &Prints, sid: &Sid, n_p: &[u8; 32], n_h: &[u8; 32]) -> Result<[u8; 32], CryptoError> {
    crypto::sha256(&[T_LABEL, &prints.pc, &prints.phone, &sid.bytes(), n_p, n_h].concat())
}

/// The 6-digit code both screens show. It is no secret, but no log line holds it, so Debug
/// doesn't show it. Display gives it as the screens do: two groups of three, "048 213".
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Code(u32);

impl Code {
    /// The code of a transcript hash: its first 4 bytes as a big-endian number, mod 1,000,000.
    pub fn of(t: &[u8; 32]) -> Code {
        Code(u32::from_be_bytes([t[0], t[1], t[2], t[3]]) % 1_000_000)
    }

    /// The six digits, leading zeros kept: "048213".
    pub fn digits(self) -> String {
        format!("{:06}", self.0)
    }

    /// The number, 0 to 999,999.
    pub fn value(self) -> u32 {
        self.0
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:03} {:03}", self.0 / 1000, self.0 % 1000)
    }
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Code").finish_non_exhaustive()
    }
}

/// A value of the bond's messages (`c` and both `n`): 32 bytes as base64url without padding,
/// so exactly 43 characters, in the one form that writes them back. Anything else is None,
/// before anything is hashed.
///
/// It reads secrets too (b from the bond file, nP), so the copies it makes on the way are wiped:
/// the decoded bytes, the text written back, and the value when it is refused.
pub fn read32(text: &str) -> Option<[u8; 32]> {
    // Every character checked first, so the decoding can't stop half way with part of a
    // secret in a copy that isn't wiped.
    if text.len() != 43 || !text.bytes().all(|character| character.is_ascii_alphanumeric() || character == b'-' || character == b'_') {
        return None;
    }
    let mut decoded = base64::decode_url(text)?;
    let value = <[u8; 32]>::try_from(decoded.as_slice()).ok();
    crypto::wipe(&mut decoded);
    let mut value = value?;
    let mut again = base64::encode_url(&value).into_bytes();
    let same = again == text.as_bytes();
    crypto::wipe(&mut again);
    if !same {
        crypto::wipe(&mut value);
        return None;
    }
    Some(value)
}

/// A new channel name, made like a pairing's: `rws-` and 16 random bytes as 22 base64url
/// characters.
pub fn channel_name(bytes: &[u8; 16]) -> Channel {
    // 22 characters of base64url after "rws-": always a name ntfy allows.
    Channel::new(&format!("rws-{}", base64::encode_url(bytes))).expect("rws- and 22 base64url characters")
}

/// 32 secret bytes, wiped when dropped. Debug shows nothing.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub [u8; 32]);

impl Secret {
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        crypto::wipe(&mut self.0);
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Secret").finish_non_exhaustive()
    }
}

/// A bond as it is made at Matches: the secret `b`, the two new channel names (`up` is the new
/// `u`, phone to PC; `down` the new `d`), and when, in unix seconds. The bond file holds it with
/// the pairing id, and a finished bond hands it on. Debug shows nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub struct Made {
    pub secret: Secret,
    pub up: Channel,
    pub down: Channel,
    pub made: u64,
}

impl Made {
    /// `K_up` and `K_down` from `b`: stage 1's derivation with `b` in the QR key's place.
    pub fn keys(&self) -> Result<Keys, CryptoError> {
        Keys::derive(self.secret.bytes())
    }
}

impl fmt::Debug for Made {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Made").field("made", &self.made).finish_non_exhaustive()
    }
}

// ---- The rules ---------------------------------------------------------------------------------

/// The pairing's window, in seconds: a `bond_ask` must come inside it.
pub const WINDOW_S: u64 = 600;
/// At most this many `start`s are answered for an unbonded pairing. The next one kills it.
pub const STARTS_MOST: u32 = 4;
/// At most this many bond tries per pairing.
pub const TRIES_MOST: u32 = 3;
/// How long the helper waits for `bond_open` after `bond_nonce`: stage 1's silence time.
pub const OPEN_WAIT: Duration = Duration::from_secs(20);
/// How long the code window stays up, in seconds, as `bond_show` tells the page.
pub const CODE_S: u32 = 120;
pub const CODE_WAIT: Duration = Duration::from_secs(CODE_S as u64);
/// How long the helper waits for `bond_kept` after `bond_key`.
pub const KEPT_WAIT: Duration = Duration::from_secs(75);
/// How long the page has after `bond_kept` to close the session itself.
pub const BYE_WAIT: Duration = Duration::from_secs(10);
/// How long Matches stays greyed once the window is up; in an "again" window, longer.
pub const MATCHES_GREY: Duration = Duration::from_secs(2);
pub const MATCHES_GREY_AGAIN: Duration = Duration::from_secs(5);

/// Where the bond's random bytes come from: Windows' generator, or a made-up one in tests.
pub type Random = Box<dyn FnMut(&mut [u8]) -> Result<(), CryptoError> + Send>;

/// Windows' own generator, for the helper.
pub fn system_random() -> Random {
    Box::new(crypto::random)
}

/// Why the helper refused or ended a try: `bond_no`'s ten words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BondNo {
    /// Too late: the pairing's 10 minutes are over.
    Window,
    /// A bond exists.
    Bonded,
    /// The tries, or the starts, are used up.
    Tries,
    /// The PC isn't showing the desktop.
    Locked,
    /// A bond is already running, or a grant is live or being set up.
    Busy,
    /// A value wasn't 32 bytes of base64url, or `nP` didn't fit `c`.
    Bad,
    /// 20 s without `bond_open`, or the code window's 2 minutes or its close box.
    Timeout,
    /// Doesn't match, at the PC.
    Mismatch,
    /// Windows wouldn't hide the code window, so no code was shown.
    NoHide,
    /// Anything else: the bond file, the fingerprints, the random bytes, a hash.
    Error,
}

impl BondNo {
    pub const ALL: [BondNo; 10] = [
        BondNo::Window,
        BondNo::Bonded,
        BondNo::Tries,
        BondNo::Locked,
        BondNo::Busy,
        BondNo::Bad,
        BondNo::Timeout,
        BondNo::Mismatch,
        BondNo::NoHide,
        BondNo::Error,
    ];

    pub fn word(self) -> &'static str {
        match self {
            BondNo::Window => "window",
            BondNo::Bonded => "bonded",
            BondNo::Tries => "tries",
            BondNo::Locked => "locked",
            BondNo::Busy => "busy",
            BondNo::Bad => "bad",
            BondNo::Timeout => "timeout",
            BondNo::Mismatch => "mismatch",
            BondNo::NoHide => "nohide",
            BondNo::Error => "error",
        }
    }
}

/// What the helper says to the page during the bond, on `ctl`.
#[derive(Clone, PartialEq, Eq)]
pub enum Say {
    /// `bond_nonce`, with the helper's random number nH.
    Nonce([u8; 32]),
    /// `bond_show`: the code window is up, for this many seconds.
    Show(u32),
    /// `bond_key`: the secret b and the two new channel names.
    Key(Made),
    /// `bond_no`, with its reason.
    No(BondNo),
}

impl Say {
    /// The message's text, its fields in the design's order. `bond_key`'s holds b: it is made in
    /// one buffer of its full size with b's text wiped after, and the link wipes the text once it
    /// is written.
    pub fn text(&self) -> String {
        match self {
            Say::Nonce(n_h) => json::object(&[("y", "bond_nonce".into()), ("n", base64::encode_url(n_h).into())]),
            Say::Show(s) => json::object(&[("y", "bond_show".into()), ("s", (*s).into())]),
            Say::Key(made) => key_text(made),
            Say::No(no) => json::object(&[("y", "bond_no".into()), ("r", no.word().into())]),
        }
    }
}

/// `bond_key`'s text. The two names are `rws-` and base64url, so nothing in them needs escaping.
fn key_text(made: &Made) -> String {
    let mut k = base64::encode_url(made.secret.bytes()).into_bytes();
    let (up, down) = (made.up.as_str(), made.down.as_str());
    let mut text = String::with_capacity(64 + k.len() + up.len() + down.len());
    text.push_str(r#"{"y":"bond_key","k":""#);
    // 43 base64url characters: always text.
    text.push_str(std::str::from_utf8(&k).unwrap_or_default());
    crypto::wipe(&mut k);
    text.push_str(r#"","u":""#);
    text.push_str(up);
    text.push_str(r#"","d":""#);
    text.push_str(down);
    text.push_str(r#""}"#);
    text
}

impl fmt::Debug for Say {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Say::Nonce(_) => f.debug_tuple("Nonce").finish_non_exhaustive(),
            Say::Show(s) => f.debug_tuple("Show").field(s).finish(),
            Say::Key(made) => f.debug_tuple("Key").field(made).finish(),
            Say::No(no) => f.debug_tuple("No").field(no).finish(),
        }
    }
}

/// What the control file keeps of an unbonded pairing (without its id and the Allow control
/// tick, which `store.rs` adds): when the helper first saw it, in unix seconds; the `start`s
/// answered; the tries used; whether it is dead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub seen: u64,
    pub starts: u32,
    pub tries: u32,
    pub dead: bool,
}

/// Why a pairing died. A pairing dead before a restart reads as `Window`: the control file keeps
/// only that it is dead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dead {
    Window,
    Tries,
    Starts,
    Mismatch,
    /// A file of the pairing can't be read and no bond is kept: what it held can't be known, so
    /// the pairing fails closed. Not kept as a cause: the next run reads the same file.
    File,
}

impl Dead {
    /// Its word in `pairing_dead`.
    pub fn word(self) -> &'static str {
        match self {
            Dead::Window => "window",
            Dead::Tries => "tries",
            Dead::Starts => "starts",
            Dead::Mismatch => "mismatch",
            Dead::File => "file",
        }
    }

    /// The tray's status line.
    pub fn status(self) -> &'static str {
        match self {
            Dead::Mismatch => "Pairing stopped. Pair again in RigWake Setup.",
            _ => "Pairing ran out. Pair again in RigWake Setup.",
        }
    }

    /// What a `bond_ask` hears from a dead pairing.
    fn no(self) -> BondNo {
        match self {
            Dead::Window | Dead::File => BondNo::Window,
            Dead::Tries | Dead::Starts => BondNo::Tries,
            Dead::Mismatch => BondNo::Mismatch,
        }
    }
}

/// A tray notice of the bond's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Windows wouldn't hide the code window.
    NotHidden,
    /// 75 s passed after `bond_key` without `bond_kept`.
    Unconfirmed,
}

impl Notice {
    pub fn text(self) -> &'static str {
        match self {
            Notice::NotHidden => "Windows wouldn't hide the pairing code, so nothing was shown.",
            Notice::Unconfirmed => "The phone didn't confirm. If it can't connect, pair again.",
        }
    }
}

/// How the code window is kept out of the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hidden {
    /// `WDA_EXCLUDEFROMCAPTURE`.
    Exclude,
    /// `WDA_MONITOR`, when Windows refused the first.
    Monitor,
    /// No window at all: the development build's stand-in.
    NoWindow,
}

impl Hidden {
    /// Its word in `bond_shown`.
    pub fn word(self) -> &'static str {
        match self {
            Hidden::Exclude => "exclude",
            Hidden::Monitor => "monitor",
            Hidden::NoWindow => "none",
        }
    }
}

/// What becomes of a `start` under the QR key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartIs {
    /// Answered: one of the 4 is used, and the session goes on as stage 1's.
    Answered,
    /// A bond is running: dropped and counted, and the running session stays.
    Dropped,
    /// The pairing is bonded or dead, or this start killed it: nothing is answered.
    Refused,
}

/// An order from the bond, for the session to carry out, in the order given.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    /// Send this on session `session`'s `ctl`.
    Send { session: u64, say: Say },
    Log(LogLine),
    /// Keep the record in the control file.
    Save(Record),
    /// Open the code window with this code. `window`: its number, which `code_shown` and every
    /// answer from it give back, so nothing of an older window counts for this one. `again`: the
    /// "A different request" window.
    ShowCode { session: u64, window: u64, code: Code, again: bool },
    /// Close the code window if it is up.
    CloseCode,
    /// Write the bond file, then answer with `written`. Nothing is sent before that.
    WriteBond(Made),
    /// The bond file is written. From now on only keys from b open a `start`, the helper listens
    /// on the new up channel, the seen list and the newest `t` are forgotten, and the QR key is
    /// wiped.
    Bonded(Made),
    /// Tick Allow control: the bond's one tick, at `bond_kept`.
    Tick,
    /// Show a tray notice.
    Notice(Notice),
    /// The pairing is dead: wipe the QR key, end any session with `bye` / `expired`, and show
    /// `Dead::status` in the tray.
    Dead(Dead),
    /// End session `session` with `bye` / `stopped`: the page didn't close it in time.
    End { session: u64 },
    /// A bond message that doesn't fit the bond as it stands: dropped, and counted in
    /// `ctl_unread`.
    Unread,
}

/// What the bond starts from: the control file's record (None the first time this pairing is
/// seen), whether a bond file for this pairing exists, the pairing file's last-write time in
/// unix seconds, and whether a file of this pairing can't be read with no bond kept (the bond
/// file, or the control file of an unbonded pairing). Such a pairing starts dead, and nothing of
/// it is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BondSetup {
    pub saved: Option<Record>,
    pub bonded: bool,
    pub file_time: Option<u64>,
    pub unreadable: bool,
}

/// A `bond_ask`, with what the session knows as it comes.
#[derive(Clone, Copy, Debug)]
pub struct Asked<'a> {
    pub session: u64,
    pub sid: Sid,
    /// The commitment `c`, as the message holds it.
    pub c: &'a str,
    /// The two fingerprints the link checked; None when they couldn't be read.
    pub prints: Option<Prints>,
    /// The PC isn't showing the desktop.
    pub locked: bool,
    /// A grant is live or being set up.
    pub granting: bool,
}

/// The try that is running, from `bond_nonce` to its end.
struct Run {
    session: u64,
    step: Step,
    /// No `bond_kept` can count any more: Allow control was unticked, control was stopped at the
    /// PC, or the session is gone.
    spoiled: bool,
    /// The session is gone.
    gone: bool,
}

enum Step {
    /// `bond_nonce` went out: waiting for `bond_open`.
    Open { c: [u8; 32], n_h: Secret, prints: Prints, sid: Sid, since: Instant },
    /// Code window `window` was ordered; `shown` once it is up. The code itself went with the
    /// order and isn't kept.
    Code { window: u64, ordered: Instant, shown: Option<Instant>, again: bool },
    /// Matches: the bond file is being written.
    Writing { made: Made },
    /// `bond_key` went out, or the session was gone: waiting for `bond_kept`.
    Kept { since: Instant },
    /// `bond_kept` counted: waiting for the page to close the session.
    Closing { since: Instant },
}

/// The bond of one pairing: its window, its tries and starts, the try that runs, and whether it
/// is bonded or dead. A new pairing, or `bond reset` in the development build, makes a new one.
pub struct Bond {
    record: Record,
    /// When the window began, in unix seconds.
    from: u64,
    bonded: bool,
    dead: Option<Dead>,
    /// A code window of this pairing closed without an answer, so the next one says so.
    again: bool,
    /// The last code window's number. A new pairing's bond goes on from the old one's
    /// (`windows_after`), so no two windows of a run share one.
    windows: u64,
    run: Option<Run>,
    /// `start`s dropped while a bond ran, for the log.
    dropped: u64,
    random: Random,
}

impl Bond {
    /// The bond of the pairing the helper holds. A pairing seen for the first time gets its
    /// record; one whose window or tries are over dies at once; a dead one stays dead; one with a
    /// file that can't be read dies at once, and keeps nothing.
    pub fn new(setup: BondSetup, random: Random, now: Now, out: &mut Vec<Out>) -> Bond {
        let first = setup.saved.is_none();
        let record = setup.saved.unwrap_or(Record { seen: now.unix, starts: 0, tries: 0, dead: false });
        // The earlier of the file's time and the first sight. A file time in the future is ignored,
        // and a first sight in the future (a clock set back since) counts as now, so the window
        // is never longer than 10 minutes from here.
        let seen = record.seen.min(now.unix);
        let from = setup.file_time.filter(|&time| time <= now.unix).map_or(seen, |time| time.min(seen));
        // Whether an earlier code window closed without an answer isn't kept: after a restart,
        // any try used before makes the next window the "again" one.
        let again = record.tries > 0;
        let mut bond = Bond { record, from, bonded: setup.bonded, dead: None, again, windows: 0, run: None, dropped: 0, random };
        if setup.bonded {
            return bond;
        }
        if setup.unreadable {
            // What the file held can't be known: the pairing fails closed, and nothing is kept,
            // so the file is left as it is.
            bond.dead = Some(Dead::File);
            out.push(log("pairing_dead", vec![("reason", Dead::File.word().into())]));
            out.push(Out::Dead(Dead::File));
            return bond;
        }
        if first {
            out.push(Out::Save(record));
        }
        if record.dead {
            bond.dead = Some(Dead::Window);
            out.push(Out::Dead(Dead::Window));
            return bond;
        }
        // Its tries used up (the helper stopped while the last one ran) or its window over: it
        // dies before a start can be answered.
        bond.settle(now, out);
        if bond.dead.is_none() {
            out.push(log("pairing_seen", vec![("window_s", bond.window_left(now).into())]));
        }
        bond
    }

    /// A bond exists: sessions start under its keys only.
    pub fn bonded(&self) -> bool {
        self.bonded
    }

    /// The last code window's number.
    pub fn windows(&self) -> u64 {
        self.windows
    }

    /// Numbers this bond's code windows on from `last`, the old pairing's bond's last.
    pub fn windows_after(&mut self, last: u64) {
        self.windows = self.windows.max(last);
    }

    pub fn dead(&self) -> Option<Dead> {
        self.dead
    }

    pub fn record(&self) -> Record {
        self.record
    }

    /// A try is running, from `bond_nonce` to its end.
    pub fn running(&self) -> bool {
        self.run.is_some()
    }

    /// The session the running try belongs to.
    pub fn session(&self) -> Option<u64> {
        self.run.as_ref().map(|run| run.session)
    }

    /// Whole seconds left of the window.
    pub fn window_left(&self, now: Now) -> u64 {
        self.from.saturating_add(WINDOW_S).saturating_sub(now.unix)
    }

    /// When `tick` next has something to do: the running step's wait, or the window's end.
    pub fn next_deadline(&self, now: Now) -> Option<Instant> {
        let step = self.run.as_ref().and_then(|run| match &run.step {
            Step::Open { since, .. } => Some(*since + OPEN_WAIT),
            Step::Code { ordered, .. } => Some(*ordered + CODE_WAIT),
            Step::Writing { .. } => None,
            Step::Kept { since } => Some(*since + KEPT_WAIT),
            Step::Closing { since } => Some(*since + BYE_WAIT),
        });
        let open = !self.bonded && self.dead.is_none() && self.run.is_none();
        let window = open.then(|| now.at + Duration::from_secs(self.window_left(now)));
        step.into_iter().chain(window).min()
    }

    /// A `start` under the QR key, that stage 1's rules and the budget passed: whether to
    /// answer it. Called before the newest start wins.
    pub fn start(&mut self, now: Now, out: &mut Vec<Out>) -> StartIs {
        if self.bonded || self.dead.is_some() {
            return StartIs::Refused;
        }
        if self.run.is_some() {
            self.dropped += 1;
            out.push(log("start_dropped", vec![("why", "bond_running".into()), ("count", self.dropped.into())]));
            return StartIs::Dropped;
        }
        if self.window_left(now) == 0 {
            self.die(Dead::Window, out);
            return StartIs::Refused;
        }
        if self.record.starts >= STARTS_MOST {
            self.die(Dead::Starts, out);
            return StartIs::Refused;
        }
        self.record.starts += 1;
        out.push(Out::Save(self.record));
        StartIs::Answered
    }

    /// `bond_ask`. Answered with `bond_nonce`, which counts a try, or refused with `bond_no`.
    pub fn ask(&mut self, asked: Asked<'_>, now: Now, out: &mut Vec<Out>) {
        let session = asked.session;
        let ours = self.run.as_ref().is_some_and(|run| run.session == session);
        let refusal = if asked.granting || ours {
            Some(BondNo::Busy)
        } else if self.bonded {
            Some(BondNo::Bonded)
        } else if let Some(dead) = self.dead {
            Some(dead.no())
        } else if self.run.is_some() {
            Some(BondNo::Busy)
        } else if self.window_left(now) == 0 {
            Some(BondNo::Window)
        } else if self.record.tries >= TRIES_MOST {
            Some(BondNo::Tries)
        } else if asked.locked {
            Some(BondNo::Locked)
        } else {
            None
        };
        if let Some(no) = refusal {
            self.refuse(session, no, None, true, out);
            // Only a pairing still alive can die here: its window or its tries are over.
            self.settle(now, out);
            return;
        }
        let Some(c) = read32(asked.c) else {
            return self.refuse(session, BondNo::Bad, None, true, out);
        };
        let Some(prints) = asked.prints else {
            return self.refuse(session, BondNo::Error, Some("fingerprints"), true, out);
        };
        let mut n_h = Secret([0; 32]);
        if (self.random)(&mut n_h.0).is_err() {
            return self.refuse(session, BondNo::Error, Some("random"), true, out);
        }
        self.record.tries += 1;
        out.push(Out::Save(self.record));
        out.push(Out::Send { session, say: Say::Nonce(n_h.0) });
        let fields = vec![("session", session.into()), ("try", self.record.tries.into()), ("window_s", self.window_left(now).into())];
        out.push(log("bond_asked", fields));
        let step = Step::Open { c, n_h, prints, sid: asked.sid, since: now.at };
        self.run = Some(Run { session, step, spoiled: false, gone: false });
    }

    /// `bond_open`, with the page's number nP. If it fits `c`, the code window is ordered.
    pub fn open(&mut self, session: u64, n_p: &str, now: Now, out: &mut Vec<Out>) {
        let since = match &self.run {
            Some(Run { session: ours, step: Step::Open { since, .. }, .. }) if *ours == session => *since,
            _ => return out.push(Out::Unread),
        };
        // The note may come before the tick that ends the wait: past its 20 s it ends the try, as
        // the tick would.
        if now.at >= since + OPEN_WAIT {
            return self.fail(Some((BondNo::Timeout, None)), now, out);
        }
        let Some(Run { step: Step::Open { c, n_h, prints, sid, .. }, .. }) = &self.run else {
            return;
        };
        let Some(n_p) = read32(n_p).map(Secret) else {
            return self.fail(Some((BondNo::Bad, None)), now, out);
        };
        let made = commitment(n_p.bytes()).and_then(|made| transcript(prints, sid, n_p.bytes(), n_h.bytes()).map(|t| (made, t)));
        drop(n_p);
        let code = match made {
            Ok((made, t)) if made == *c => Code::of(&t),
            Ok(_) => return self.fail(Some((BondNo::Bad, None)), now, out),
            Err(_) => return self.fail(Some((BondNo::Error, Some("hash"))), now, out),
        };
        let again = self.again;
        self.windows += 1;
        let window = self.windows;
        if let Some(run) = &mut self.run {
            run.step = Step::Code { window, ordered: now.at, shown: None, again };
        }
        out.push(Out::ShowCode { session, window, code, again });
    }

    /// Code window `window` is up and hidden from capture, or (None) Windows refused to hide it,
    /// so nothing was shown: then the try is given back.
    pub fn code_shown(&mut self, window: u64, hidden: Option<Hidden>, now: Now, out: &mut Vec<Out>) {
        let Some(run) = &mut self.run else { return };
        let Step::Code { window: ours, shown: shown @ None, again, .. } = &mut run.step else { return };
        if *ours != window {
            return;
        }
        let session = run.session;
        let Some(hidden) = hidden else {
            self.run = None;
            self.refuse(session, BondNo::NoHide, None, true, out);
            self.record.tries = self.record.tries.saturating_sub(1);
            out.push(Out::Save(self.record));
            out.push(Out::Notice(Notice::NotHidden));
            return self.settle(now, out);
        };
        *shown = Some(now.at);
        let fields = vec![("session", session.into()), ("hidden", hidden.word().into()), ("again", (*again).into())];
        out.push(Out::Send { session, say: Say::Show(CODE_S) });
        out.push(log("bond_shown", fields));
    }

    /// Matches, at the PC, in code window `window`. Taken only while that window is up, no longer
    /// greyed and inside its 2 minutes; then b and two new channel names are made, and the bond
    /// file is written before anything is sent.
    pub fn matches(&mut self, window: u64, now: Now, out: &mut Vec<Out>) -> bool {
        let Some(Run { session, step: Step::Code { window: ours, ordered, shown: Some(shown), again }, .. }) = &self.run else {
            return false;
        };
        if *ours != window {
            return false;
        }
        let (session, ordered, shown) = (*session, *ordered, *shown);
        let grey = if *again { MATCHES_GREY_AGAIN } else { MATCHES_GREY };
        // The click may come before the tick that ends the 2 minutes: past them it ends the try,
        // as the tick would.
        if now.at >= ordered + CODE_WAIT {
            out.push(answer_line(session, "timeout", now.at - shown));
            self.fail(Some((BondNo::Timeout, None)), now, out);
            return false;
        }
        if now.at < shown + grey {
            return false;
        }
        out.push(answer_line(session, "matches", now.at - shown));
        out.push(Out::CloseCode);
        match self.make(now) {
            Ok(made) => {
                if let Some(run) = &mut self.run {
                    run.step = Step::Writing { made: made.clone() };
                }
                out.push(Out::WriteBond(made));
            }
            Err(_) => {
                self.run = None;
                self.refuse(session, BondNo::Error, Some("random"), true, out);
                self.settle(now, out);
            }
        }
        true
    }

    /// Doesn't match, at the PC, in code window `window`: the pairing is dead at once.
    pub fn mismatch(&mut self, window: u64, now: Now, out: &mut Vec<Out>) -> bool {
        let Some(Run { session, step: Step::Code { window: ours, ordered, shown, .. }, .. }) = &self.run else {
            return false;
        };
        if *ours != window {
            return false;
        }
        let (session, after) = (*session, now.at - shown.unwrap_or(*ordered));
        self.run = None;
        out.push(answer_line(session, "mismatch", after));
        self.refuse(session, BondNo::Mismatch, None, true, out);
        out.push(Out::CloseCode);
        self.die(Dead::Mismatch, out);
        true
    }

    /// Code window `window`'s close box: as its 2 minutes running out.
    pub fn closed(&mut self, window: u64, now: Now, out: &mut Vec<Out>) {
        let Some(Run { session, step: Step::Code { window: ours, ordered, shown, .. }, .. }) = &self.run else { return };
        if *ours != window {
            return;
        }
        out.push(answer_line(*session, "closed", now.at - shown.unwrap_or(*ordered)));
        self.fail(Some((BondNo::Timeout, None)), now, out);
    }

    /// The bond file's write ended. Written: the keys switch, then `bond_key` goes out. Not
    /// written: nothing switches, and the QR key stays good.
    pub fn written(&mut self, ok: bool, now: Now, out: &mut Vec<Out>) {
        let Some(Run { session, step: Step::Writing { made }, gone, .. }) = &self.run else { return };
        let (session, made, gone) = (*session, made.clone(), *gone);
        if !ok {
            self.run = None;
            self.refuse(session, BondNo::Error, Some("file"), !gone, out);
            return self.settle(now, out);
        }
        self.bonded = true;
        out.push(Out::Bonded(made.clone()));
        if !gone {
            out.push(Out::Send { session, say: Say::Key(made) });
        }
        if let Some(run) = &mut self.run {
            run.step = Step::Kept { since: now.at };
        }
    }

    /// `bond_kept`. It counts once only: on the bond's own session, after Matches and
    /// `bond_key`, inside the 75 s, and not after an untick or a stop. Then Allow control is
    /// ticked. Any other is dropped and counted, and ticks nothing.
    pub fn kept(&mut self, session: u64, now: Now, out: &mut Vec<Out>) {
        match &mut self.run {
            Some(run) if run.session == session && !run.spoiled && matches!(run.step, Step::Kept { since } if now.at < since + KEPT_WAIT) => {
                run.step = Step::Closing { since: now.at };
                out.push(Out::Tick);
                out.push(log("bond_made", vec![("session", session.into())]));
            }
            _ => out.push(Out::Unread),
        }
    }

    /// `bond_end`: the page gave up (Cancel on its card) before Matches. The try is used.
    pub fn cancel(&mut self, session: u64, now: Now, out: &mut Vec<Out>) {
        match &self.run {
            Some(run) if run.session == session && matches!(run.step, Step::Open { .. } | Step::Code { .. }) => self.fail(None, now, out),
            _ => out.push(Out::Unread),
        }
    }

    /// Allow control was unticked at the PC, or control was stopped there: a `bond_kept` still
    /// to come ticks nothing.
    pub fn untick(&mut self) {
        if let Some(run) = &mut self.run {
            run.spoiled = true;
        }
    }

    /// Session `session` ended (its link dropped, the page closed it or was hidden too long).
    /// Before Matches the try ends; after it the bond waits out its 75 s unconfirmed.
    pub fn link_gone(&mut self, session: u64, now: Now, out: &mut Vec<Out>) {
        let Some(run) = &mut self.run else { return };
        if run.session != session {
            return;
        }
        match run.step {
            Step::Open { .. } | Step::Code { .. } => self.fail(None, now, out),
            Step::Writing { .. } | Step::Kept { .. } => {
                run.spoiled = true;
                run.gone = true;
            }
            Step::Closing { .. } => self.run = None,
        }
    }

    /// The pairing changed or went: close the code window if it is up and forget the try. The
    /// session ends with `bye` / `unpaired` as stage 1's does.
    pub fn pairing_gone(&mut self, out: &mut Vec<Out>) {
        if let Some(Run { step: Step::Code { .. }, .. }) = self.run.take() {
            out.push(Out::CloseCode);
        }
    }

    /// The clock: the running step's wait, and the window.
    pub fn tick(&mut self, now: Now, out: &mut Vec<Out>) {
        if let Some(run) = &self.run {
            let session = run.session;
            match run.step {
                Step::Open { since, .. } if now.at >= since + OPEN_WAIT => self.fail(Some((BondNo::Timeout, None)), now, out),
                Step::Code { ordered, shown, .. } if now.at >= ordered + CODE_WAIT => {
                    out.push(answer_line(session, "timeout", now.at - shown.unwrap_or(ordered)));
                    self.fail(Some((BondNo::Timeout, None)), now, out);
                }
                Step::Kept { since } if now.at >= since + KEPT_WAIT => {
                    let gone = run.gone;
                    self.run = None;
                    out.push(log("bond_unconfirmed", vec![("session", session.into())]));
                    out.push(Out::Notice(Notice::Unconfirmed));
                    if !gone {
                        out.push(Out::End { session });
                    }
                }
                Step::Closing { since } if now.at >= since + BYE_WAIT => {
                    self.run = None;
                    out.push(Out::End { session });
                }
                _ => {}
            }
        }
        self.settle(now, out);
    }

    /// b and the two new channel names, made at Matches.
    fn make(&mut self, now: Now) -> Result<Made, CryptoError> {
        let mut secret = Secret([0; 32]);
        let (mut up, mut down) = ([0u8; 16], [0u8; 16]);
        (self.random)(&mut secret.0)?;
        (self.random)(&mut up)?;
        (self.random)(&mut down)?;
        let (up, down) = (channel_name(&up), channel_name(&down));
        if up == down {
            return Err(CryptoError("two channel names alike".into()));
        }
        Ok(Made { secret, up, down, made: now.unix })
    }

    /// The running try failed before Matches: say why if there is a reason (the page gave up or
    /// is gone if not), close the code window if one was ordered, and see what is left of the
    /// pairing. The try stays used.
    fn fail(&mut self, no: Option<(BondNo, Option<&'static str>)>, now: Now, out: &mut Vec<Out>) {
        let Some(run) = self.run.take() else { return };
        if let Some((no, what)) = no {
            self.refuse(run.session, no, what, true, out);
        }
        if let Step::Code { .. } = run.step {
            out.push(Out::CloseCode);
            self.again = true;
        }
        self.settle(now, out);
    }

    /// `bond_no` to the page, if `send`, and `bond_refused` in the log.
    fn refuse(&self, session: u64, no: BondNo, what: Option<&'static str>, send: bool, out: &mut Vec<Out>) {
        if send {
            out.push(Out::Send { session, say: Say::No(no) });
        }
        let mut fields = vec![("session", session.into()), ("reason", no.word().into())];
        if let Some(what) = what {
            fields.push(("what", what.into()));
        }
        out.push(log("bond_refused", fields));
    }

    /// With no try running and no bond, a pairing whose tries or window are used up dies.
    fn settle(&mut self, now: Now, out: &mut Vec<Out>) {
        if self.bonded || self.dead.is_some() || self.run.is_some() {
            return;
        }
        if self.record.tries >= TRIES_MOST {
            self.die(Dead::Tries, out);
        } else if self.window_left(now) == 0 {
            self.die(Dead::Window, out);
        }
    }

    fn die(&mut self, dead: Dead, out: &mut Vec<Out>) {
        if let Some(Run { step: Step::Code { .. }, .. }) = self.run.take() {
            out.push(Out::CloseCode);
        }
        self.dead = Some(dead);
        self.record.dead = true;
        out.push(Out::Save(self.record));
        out.push(log("pairing_dead", vec![("reason", dead.word().into())]));
        out.push(Out::Dead(dead));
    }
}

// ---- What is kept between runs ----------------------------------------------------------------

/// What the pairing file holds now, as what is kept sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holds {
    /// A pairing, by its id `p`.
    Pairing(String),
    /// No pairing file.
    Nothing,
    /// A pairing file that can't be used.
    Unusable,
}

/// Why a bond went, for `bond_removed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removed {
    /// A new pairing took its place.
    Paired,
    /// The pairing went.
    Unpaired,
    /// Its file was of another pairing, or there was no pairing, as the helper started or as a
    /// pairing came back.
    StaleFile,
}

impl Removed {
    /// Its word in `bond_removed`'s `reason`.
    pub fn word(self) -> &'static str {
        match self {
            Removed::Paired => "paired",
            Removed::Unpaired => "unpaired",
            Removed::StaleFile => "stale_file",
        }
    }
}

/// What a change of the pairing file did to what is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    /// The pairing held was read again: nothing changes, the session included.
    pub same: bool,
    /// A bond went with the change.
    pub removed: Option<Removed>,
}

/// What is kept of the bond: the bond itself, the unbonded pairing's record and the Allow control
/// tick. A build with the bond that reads the pairing file keeps them in the bond file and the
/// control file (`store::FileKeep`); the development build keeps them in memory.
pub trait Keep {
    /// The bond of the pairing held, if one was made.
    fn bond(&self) -> Option<Made>;
    /// What the bond of the pairing held starts from.
    fn setup(&self) -> BondSetup;
    /// Allow control's tick as kept. Never without a bond.
    fn allow(&self) -> bool;
    /// Keeps the unbonded pairing's record.
    fn save_record(&mut self, record: Record) -> io::Result<()>;
    /// Keeps the bond. Done before anything of it is sent. A bond that couldn't be kept isn't held.
    fn write_bond(&mut self, made: &Made) -> io::Result<()>;
    /// Keeps Allow control's tick. It stands for this run either way. True: what is kept says it
    /// (written, or nothing is kept, which reads as off). False: the files are left as they are
    /// (the pairing file can't be used, or a file of the pairing can't be read). False or an
    /// error: the next run may read the tick as it was before.
    fn save_allow(&mut self, on: bool) -> io::Result<bool>;
    /// The pairing file changed, or `bond reset`: what is kept follows the pairing it holds now.
    fn pairing(&mut self, holds: Holds) -> Change;
}

/// What is kept, in memory only: nothing outlives the run, or a change of the pairing.
#[derive(Default)]
pub struct MemoryKeep {
    made: Option<Made>,
    record: Option<Record>,
    allow: bool,
}

impl MemoryKeep {
    /// Holding this bond, with Allow control ticked as after a bond: the development build's start.
    pub fn bonded(made: Made) -> MemoryKeep {
        MemoryKeep { made: Some(made), record: None, allow: true }
    }
}

impl Keep for MemoryKeep {
    fn bond(&self) -> Option<Made> {
        self.made.clone()
    }

    fn setup(&self) -> BondSetup {
        BondSetup { saved: self.record, bonded: self.made.is_some(), file_time: None, unreadable: false }
    }

    fn allow(&self) -> bool {
        self.allow && self.made.is_some()
    }

    fn save_record(&mut self, record: Record) -> io::Result<()> {
        self.record = Some(record);
        Ok(())
    }

    fn write_bond(&mut self, made: &Made) -> io::Result<()> {
        self.made = Some(made.clone());
        Ok(())
    }

    fn save_allow(&mut self, on: bool) -> io::Result<bool> {
        self.allow = on;
        Ok(true)
    }

    /// All of it goes, at any change: `bond reset` reads as a new pairing each time.
    fn pairing(&mut self, holds: Holds) -> Change {
        let removed = self.made.is_some().then_some(match holds {
            Holds::Pairing(_) => Removed::Paired,
            Holds::Nothing | Holds::Unusable => Removed::Unpaired,
        });
        *self = MemoryKeep::default();
        Change { same: false, removed }
    }
}

fn log(event: &'static str, fields: Vec<(&'static str, Value)>) -> Out {
    Out::Log(LogLine { event, fields })
}

/// `bond_answer`: what the owner did at the code window, and how long after it came up.
fn answer_line(session: u64, answer: &'static str, after: Duration) -> Out {
    let after_ms = u64::try_from(after.as_millis()).unwrap_or(u64::MAX);
    log("bond_answer", vec![("session", session.into()), ("answer", answer.into()), ("after_ms", after_ms.into())])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::{self, Keys, Sid, Way};
    use serde_json::Value;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../screen-vectors.json")).unwrap()
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// Bytes from hex digits. Test data only.
    fn unhex<const N: usize>(text: &str) -> [u8; N] {
        let bytes: Vec<u8> = (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect();
        bytes.try_into().unwrap()
    }

    #[test]
    fn the_commitment_the_transcript_and_the_code_match_the_vectors() {
        let vectors = vectors();
        let cases = vectors["bond"]["cases"].as_array().unwrap();
        assert!(cases.len() >= 6);
        for case in cases {
            let field = |name: &str| case[name].as_str().unwrap();
            let why = field("why");
            let prints = Prints { pc: unhex(field("pc")), phone: unhex(field("phone")) };
            let sid = Sid::parse(field("sid")).unwrap();
            let (n_p, n_h) = (unhex(field("nP")), unhex(field("nH")));
            assert_eq!(hex(&commitment(&n_p).unwrap()), field("c"), "{why}");
            let t = transcript(&prints, &sid, &n_p, &n_h).unwrap();
            assert_eq!(hex(&t), field("t"), "{why}");
            let code = Code::of(&t);
            assert_eq!(code.digits(), field("code"), "{why}");
            assert_eq!(code.to_string(), field("shown"), "{why}");
        }
    }

    #[test]
    fn the_secrets_keys_match_the_vectors() {
        let vectors = vectors();
        let secret = &vectors["bond"]["secret"];
        let b: [u8; 32] = unhex(secret["b"].as_str().unwrap());
        // Stage 1's derivation with `b` in `k`'s place.
        for (way, name) in [(Way::Up, "up"), (Way::Down, "down")] {
            assert_eq!(hex(&crypto::hkdf_sha256_32(&b, way.info()).unwrap()), secret["keys"][name].as_str().unwrap(), "{name}");
        }
        // The keys a made bond hands on are those keys: what one seals, the other opens.
        let made = Made { secret: Secret(b), up: channel_name(&[1; 16]), down: channel_name(&[2; 16]), made: 1 };
        let body = envelope::seal(&made.keys().unwrap(), Way::Down, "a test text").unwrap();
        assert_eq!(envelope::open(&Keys::derive(&b).unwrap(), Way::Down, &body).as_deref(), Some("a test text"));
    }

    #[test]
    fn the_code_is_six_digits_with_its_leading_zeros() {
        let t = |first: [u8; 4]| {
            let mut t = [0xa5; 32];
            t[..4].copy_from_slice(&first);
            Code::of(&t)
        };
        // The first 4 bytes, big-endian, mod 1,000,000; nothing after them counts.
        assert_eq!(t([0, 0, 0, 0]).digits(), "000000");
        assert_eq!(t([0, 0, 0, 0]).to_string(), "000 000");
        assert_eq!(t([0, 0x0f, 0x42, 0x40]).digits(), "000000"); // 1,000,000
        assert_eq!(t([0, 0, 0xc8, 0xd5]).to_string(), "051 413");
        assert_eq!(t([0, 0, 0, 7]).to_string(), "000 007");
        assert_eq!(t([0xff, 0xff, 0xff, 0xff]).digits(), "967295"); // 4,294,967,295
        assert_eq!(t([0x80, 0, 0, 0]).to_string(), "483 648"); // 2,147,483,648
        assert_eq!(t([0, 0, 0, 7]).value(), 7);
        // The code is no secret, but no log line holds it: Debug doesn't show it.
        assert!(!format!("{:?}", t([0, 0, 0xc8, 0xd5])).contains("51413"));
    }

    #[test]
    fn the_labels_and_the_order_of_the_parts_are_the_designs() {
        assert_eq!(C_LABEL, b"rws-bond c1");
        assert_eq!(T_LABEL, b"rws-bond t1");
        let n_p = [3; 32];
        assert_eq!(commitment(&n_p).unwrap(), crypto::sha256(&[&b"rws-bond c1"[..], &n_p].concat()).unwrap());
        let prints = Prints { pc: [1; 32], phone: [2; 32] };
        let sid = Sid::parse("0011223344556677").unwrap();
        let joined = [&b"rws-bond t1"[..], &[1; 32], &[2; 32], &[0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77], &n_p, &[4; 32]].concat();
        assert_eq!(transcript(&prints, &sid, &n_p, &[4; 32]).unwrap(), crypto::sha256(&joined).unwrap());
        // Each part counts: swapping the fingerprints, or the two numbers, changes the hash.
        let swapped = Prints { pc: [2; 32], phone: [1; 32] };
        assert_ne!(transcript(&swapped, &sid, &n_p, &[4; 32]).unwrap(), transcript(&prints, &sid, &n_p, &[4; 32]).unwrap());
        assert_ne!(transcript(&prints, &sid, &[4; 32], &n_p).unwrap(), transcript(&prints, &sid, &n_p, &[4; 32]).unwrap());
    }

    #[test]
    fn a_value_is_32_bytes_as_43_base64url_characters_and_nothing_else() {
        let bytes: [u8; 32] = std::array::from_fn(|at| at as u8 * 7);
        let text = crate::base64::encode_url(&bytes);
        assert_eq!(text.len(), 43);
        assert_eq!(read32(&text), Some(bytes));
        // The last character carries 2 spare bits, zero in the one form: with the lowest set,
        // it reads as the same bytes to a lenient reader, and this one refuses it.
        const ALPHABET: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let last = ALPHABET.find(&text[42..]).unwrap();
        assert_eq!(last % 4, 0);
        let mut wrong_tail = text.clone();
        wrong_tail.replace_range(42.., &ALPHABET[last + 1..last + 2]);
        assert_eq!(crate::base64::decode_url(&wrong_tail).as_deref(), Some(&bytes[..]));
        for bad in [
            String::new(),
            text[..42].to_owned(),
            format!("{text}A"),
            format!("{text}="),
            crate::base64::encode_url(&[0; 31]),
            crate::base64::encode_url(&[0; 33]),
            format!("+{}", &text[1..]),
            format!(" {}", &text[1..]),
            format!("{}.", &text[..42]),
            format!("{}/", &text[..42]),
            wrong_tail,
        ] {
            assert_eq!(read32(&bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_new_channel_name_is_of_stage_1s_form() {
        let name = channel_name(&[0xff; 16]);
        assert_eq!(name.as_str(), "rws-_____________________w");
        assert_eq!(channel_name(&[0; 16]).as_str(), "rws-AAAAAAAAAAAAAAAAAAAAAA");
        // As a pairing's are: the reader of a pairing code takes it.
        let code = serde_json::json!({ "v": 1, "k": crate::base64::encode_url(&[9; 32]), "u": name.as_str(), "d": channel_name(&[7; 16]).as_str() });
        let code = format!("{}{}", crate::pairing::PREFIX, crate::base64::encode_url(code.to_string().as_bytes()));
        assert!(crate::pairing::parse_code(&code).is_ok());
    }

    #[test]
    fn secrets_prints_and_made_bonds_show_nothing_in_debug() {
        let made = Made { secret: Secret([0x5a; 32]), up: channel_name(&[1; 16]), down: channel_name(&[2; 16]), made: 1 };
        let shown = format!("{made:?} {:?} {:?}", made.secret, Prints { pc: [0x5a; 32], phone: [0x5b; 32] });
        assert!(!shown.contains("90") && !shown.contains("5a") && !shown.contains("5b"), "{shown}");
        assert!(!shown.contains(made.up.as_str()) && !shown.contains(made.down.as_str()), "{shown}");
    }
}

#[cfg(test)]
mod rule_tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::{Duration, Instant};

    use serde_json::Value;

    use super::*;
    use crate::envelope::{self, Way};
    use crate::log::LogLine;

    const UNIX: u64 = 1_796_774_400;
    /// The bond's session, and another one.
    const S: u64 = 7;
    const OTHER: u64 = 8;
    const PRINTS: Prints = Prints { pc: [0xc1; 32], phone: [0xd2; 32] };
    /// The page's number, nP.
    const N_P: [u8; 32] = [0x3c; 32];

    fn sid() -> Sid {
        Sid::parse("0123456789abcdef").unwrap()
    }

    /// Made-up random bytes: a count that runs on from call to call, from 1. `fail` makes the
    /// next call fail.
    fn counting(fail: Arc<AtomicBool>) -> Random {
        let mut next = 1u8;
        Box::new(move |bytes: &mut [u8]| {
            if fail.swap(false, SeqCst) {
                return Err(CryptoError("a made-up failure".into()));
            }
            for byte in bytes {
                *byte = next;
                next = next.wrapping_add(1);
            }
            Ok(())
        })
    }

    /// The first `nH` the counting source gives: 1 to 32.
    fn first_n_h() -> [u8; 32] {
        std::array::from_fn(|at| at as u8 + 1)
    }

    fn record(seen: u64, starts: u32, tries: u32, dead: bool) -> Record {
        Record { seen, starts, tries, dead }
    }

    fn line(event: &'static str, fields: Vec<(&'static str, Value)>) -> Out {
        Out::Log(LogLine { event, fields })
    }

    fn say(session: u64, say: Say) -> Out {
        Out::Send { session, say }
    }

    fn no(session: u64, no: BondNo) -> Out {
        say(session, Say::No(no))
    }

    fn refused(session: u64, reason: &str, what: Option<&str>) -> Out {
        let mut fields = vec![("session", session.into()), ("reason", reason.into())];
        if let Some(what) = what {
            fields.push(("what", what.into()));
        }
        line("bond_refused", fields)
    }

    fn answer(session: u64, answer: &str, after_ms: u64) -> Out {
        line("bond_answer", vec![("session", session.into()), ("answer", answer.into()), ("after_ms", after_ms.into())])
    }

    fn asked_line(session: u64, try_: u32, window_s: u64) -> Out {
        line("bond_asked", vec![("session", session.into()), ("try", try_.into()), ("window_s", window_s.into())])
    }

    fn dead_lines(saved: Record, dead: Dead) -> Vec<Out> {
        vec![Out::Save(saved), line("pairing_dead", vec![("reason", dead.word().into())]), Out::Dead(dead)]
    }

    /// A bond on a made-up clock, from a pairing first seen at 0 ms. The code window's helpers
    /// answer the last window ordered, as a click answers the window it is on.
    struct Rig {
        base: Instant,
        bond: Bond,
        fail: Arc<AtomicBool>,
        window: u64,
    }

    impl Rig {
        fn new() -> Rig {
            Rig::with(BondSetup { saved: None, bonded: false, file_time: None, unreadable: false }).0
        }

        fn with(setup: BondSetup) -> (Rig, Vec<Out>) {
            let base = Instant::now();
            let fail = Arc::new(AtomicBool::new(false));
            let mut out = Vec::new();
            let bond = Bond::new(setup, counting(fail.clone()), Now { at: base, unix: UNIX }, &mut out);
            (Rig { base, bond, fail, window: 0 }, out)
        }

        fn at(&self, ms: u64) -> Now {
            Now { at: self.base + Duration::from_millis(ms), unix: UNIX + ms / 1000 }
        }

        fn on(&mut self, ms: u64, act: impl FnOnce(&mut Bond, Now, &mut Vec<Out>)) -> Vec<Out> {
            let now = self.at(ms);
            let mut out = Vec::new();
            act(&mut self.bond, now, &mut out);
            if let Some(window) = out.iter().find_map(|order| match order {
                Out::ShowCode { window, .. } => Some(*window),
                _ => None,
            }) {
                self.window = window;
            }
            out
        }

        fn start(&mut self, ms: u64) -> (StartIs, Vec<Out>) {
            let mut is = StartIs::Refused;
            let out = self.on(ms, |bond, now, out| is = bond.start(now, out));
            (is, out)
        }

        fn ask(&mut self, ms: u64, session: u64) -> Vec<Out> {
            let c = base64::encode_url(&commitment(&N_P).unwrap());
            self.ask_with(ms, Asked { session, sid: sid(), c: &c, prints: Some(PRINTS), locked: false, granting: false })
        }

        fn ask_with(&mut self, ms: u64, asked: Asked<'_>) -> Vec<Out> {
            self.on(ms, |bond, now, out| bond.ask(asked, now, out))
        }

        fn open(&mut self, ms: u64, session: u64) -> Vec<Out> {
            self.open_with(ms, session, &base64::encode_url(&N_P))
        }

        fn open_with(&mut self, ms: u64, session: u64, n_p: &str) -> Vec<Out> {
            self.on(ms, |bond, now, out| bond.open(session, n_p, now, out))
        }

        fn shown(&mut self, ms: u64, hidden: Option<Hidden>) -> Vec<Out> {
            let window = self.window;
            self.on(ms, |bond, now, out| bond.code_shown(window, hidden, now, out))
        }

        fn matches(&mut self, ms: u64) -> (bool, Vec<Out>) {
            let window = self.window;
            self.matches_in(ms, window)
        }

        fn matches_in(&mut self, ms: u64, window: u64) -> (bool, Vec<Out>) {
            let mut taken = false;
            let out = self.on(ms, |bond, now, out| taken = bond.matches(window, now, out));
            (taken, out)
        }

        fn mismatch(&mut self, ms: u64) -> (bool, Vec<Out>) {
            let window = self.window;
            self.mismatch_in(ms, window)
        }

        fn mismatch_in(&mut self, ms: u64, window: u64) -> (bool, Vec<Out>) {
            let mut taken = false;
            let out = self.on(ms, |bond, now, out| taken = bond.mismatch(window, now, out));
            (taken, out)
        }

        fn closed(&mut self, ms: u64) -> Vec<Out> {
            let window = self.window;
            self.on(ms, |bond, now, out| bond.closed(window, now, out))
        }

        fn written(&mut self, ms: u64, ok: bool) -> Vec<Out> {
            self.on(ms, |bond, now, out| bond.written(ok, now, out))
        }

        fn kept(&mut self, ms: u64, session: u64) -> Vec<Out> {
            self.on(ms, |bond, now, out| bond.kept(session, now, out))
        }

        fn cancel(&mut self, ms: u64, session: u64) -> Vec<Out> {
            self.on(ms, |bond, now, out| bond.cancel(session, now, out))
        }

        fn gone(&mut self, ms: u64, session: u64) -> Vec<Out> {
            self.on(ms, |bond, now, out| bond.link_gone(session, now, out))
        }

        fn tick(&mut self, ms: u64) -> Vec<Out> {
            self.on(ms, |bond, now, out| bond.tick(now, out))
        }

        /// One try up to its code window: a start at `ms`, the ask 1 s later, the open 2 s
        /// later, and the window up 3 s later. Everything it gave, in order.
        fn to_window(&mut self, ms: u64, session: u64) -> Vec<Out> {
            let mut out = self.start(ms).1;
            out.extend(self.ask(ms + 1000, session));
            out.extend(self.open(ms + 2000, session));
            out.extend(self.shown(ms + 3000, Some(Hidden::Exclude)));
            out
        }

        /// One try up to `bond_key`: the window as above, Matches at 5 s and the file written at
        /// 5.1 s. The bond made, and everything it gave, in order.
        fn to_key(&mut self, ms: u64, session: u64) -> (Made, Vec<Out>) {
            let mut out = self.to_window(ms, session);
            let (taken, matched) = self.matches(ms + 5000);
            assert!(taken);
            out.extend(matched);
            out.extend(self.written(ms + 5100, true));
            let made = out
                .iter()
                .find_map(|order| match order {
                    Out::Bonded(made) => Some(made.clone()),
                    _ => None,
                })
                .expect("a bond made");
            (made, out)
        }

        /// Whether the next try's code window is the "again" one.
        fn next_is_again(&mut self, ms: u64) -> bool {
            self.start(ms);
            self.ask(ms + 1000, S);
            match self.open(ms + 2000, S).as_slice() {
                [Out::ShowCode { again, .. }] => *again,
                other => panic!("no code window: {other:?}"),
            }
        }
    }

    #[test]
    fn the_helpers_bond_messages_are_exactly_the_designs() {
        let made = Made { secret: Secret([0xfb; 32]), up: channel_name(&[1; 16]), down: channel_name(&[2; 16]), made: 1 };
        let texts = [Say::Nonce([0xfb; 32]).text(), Say::Show(CODE_S).text(), Say::Key(made.clone()).text(), Say::No(BondNo::Mismatch).text()];
        let b = base64::encode_url(&[0xfb; 32]);
        assert_eq!(texts[0], format!(r#"{{"y":"bond_nonce","n":"{b}"}}"#));
        assert_eq!(texts[1], r#"{"y":"bond_show","s":120}"#);
        assert_eq!(texts[2], format!(r#"{{"y":"bond_key","k":"{b}","u":"{}","d":"{}"}}"#, made.up.as_str(), made.down.as_str()));
        assert_eq!(texts[3], r#"{"y":"bond_no","r":"mismatch"}"#);
        // The design's sizes.
        assert_eq!(texts.iter().map(String::len).collect::<Vec<_>>(), [68, 25, 132, 30]);
        // The ten reasons, each with its word, and each a message of about 30 bytes.
        let words: Vec<&str> = BondNo::ALL.iter().map(|no| no.word()).collect();
        assert_eq!(words, ["window", "bonded", "tries", "locked", "busy", "bad", "timeout", "mismatch", "nohide", "error"]);
        for no in BondNo::ALL {
            let text = Say::No(no).text();
            assert_eq!(text, format!(r#"{{"y":"bond_no","r":"{}"}}"#, no.word()));
            assert!((25..=30).contains(&text.len()), "{text}");
        }
        // Debug shows no number, key or name.
        let shown = format!("{:?} {:?}", Say::Nonce([0xfb; 32]), Say::Key(made.clone()));
        assert!(!shown.contains("251") && !shown.contains(&b) && !shown.contains(made.up.as_str()), "{shown}");
    }

    #[test]
    fn a_bond_from_the_start_to_bond_kept() {
        let (mut rig, out) = Rig::with(BondSetup { saved: None, bonded: false, file_time: None, unreadable: false });
        // A new pairing: its first sight is kept, and it has its 10 minutes.
        assert_eq!(out, [Out::Save(record(UNIX, 0, 0, false)), line("pairing_seen", vec![("window_s", 600.into())])]);
        assert_eq!(rig.start(1000), (StartIs::Answered, vec![Out::Save(record(UNIX, 1, 0, false))]));
        // bond_ask: a try is counted, then bond_nonce.
        let n_h = first_n_h();
        assert_eq!(rig.ask(2000, S), [Out::Save(record(UNIX, 1, 1, false)), say(S, Say::Nonce(n_h)), asked_line(S, 1, 598)]);
        assert!(rig.bond.running());
        // bond_open: c fits nP, so the code window is ordered with the code of both numbers.
        let code = Code::of(&transcript(&PRINTS, &sid(), &N_P, &n_h).unwrap());
        assert_eq!(rig.open(3000, S), [Out::ShowCode { session: S, window: 1, code, again: false }]);
        // The window is up and hidden from capture: bond_show.
        assert_eq!(
            rig.shown(3100, Some(Hidden::Exclude)),
            [say(S, Say::Show(120)), line("bond_shown", vec![("session", S.into()), ("hidden", "exclude".into()), ("again", false.into())])]
        );
        // Matches, 2 s after the window came up: the bond file is written first.
        let (taken, out) = rig.matches(5100);
        assert!(taken);
        let made = Made {
            secret: Secret(std::array::from_fn(|at| at as u8 + 33)),
            up: channel_name(&std::array::from_fn(|at| at as u8 + 65)),
            down: channel_name(&std::array::from_fn(|at| at as u8 + 81)),
            made: UNIX + 5,
        };
        assert_eq!(out, [answer(S, "matches", 2000), Out::CloseCode, Out::WriteBond(made.clone())]);
        assert!(!rig.bond.bonded());
        // Written: the keys switch, then bond_key goes out. Allow control isn't ticked yet.
        assert_eq!(rig.written(5200, true), [Out::Bonded(made.clone()), say(S, Say::Key(made))]);
        assert!(rig.bond.bonded());
        // bond_kept: the tick, and the bond is made.
        assert_eq!(rig.kept(20_000, S), [Out::Tick, line("bond_made", vec![("session", S.into())])]);
        // The page closes the session itself; if it doesn't in 10 s, the helper does.
        assert!(rig.tick(29_999).is_empty());
        assert_eq!(rig.tick(30_000), [Out::End { session: S }]);
        assert!(!rig.bond.running());
        assert!(rig.tick(40_000).is_empty());
    }

    #[test]
    fn allow_control_is_ticked_at_bond_kept_and_not_before() {
        let mut rig = Rig::new();
        let (_, out) = rig.to_key(0, S);
        assert!(!out.contains(&Out::Tick), "{out:?}");
        assert_eq!(rig.kept(6000, S)[0], Out::Tick);
    }

    #[test]
    fn without_bond_kept_in_75_s_the_tick_stays_off() {
        let mut rig = Rig::new();
        rig.to_key(0, S); // bond_key at 5.1 s
        assert!(rig.tick(80_099).is_empty());
        assert_eq!(
            rig.tick(80_100),
            [line("bond_unconfirmed", vec![("session", S.into())]), Out::Notice(Notice::Unconfirmed), Out::End { session: S }]
        );
        assert_eq!(Notice::Unconfirmed.text(), "The phone didn't confirm. If it can't connect, pair again.");
        // A late bond_kept ticks nothing. The bond stays: the owner pairs again.
        assert_eq!(rig.kept(80_200, S), [Out::Unread]);
        assert!(rig.bond.bonded());
    }

    #[test]
    fn bond_kept_counts_once_only() {
        let mut rig = Rig::new();
        rig.start(0);
        // Before any try, before bond_open, and before Matches: dropped.
        assert_eq!(rig.kept(500, S), [Out::Unread]);
        rig.ask(1000, S);
        assert_eq!(rig.kept(1500, S), [Out::Unread]);
        rig.open(2000, S);
        rig.shown(3000, Some(Hidden::Exclude));
        assert_eq!(rig.kept(3500, S), [Out::Unread]);
        assert!(rig.matches(5000).0);
        // While the bond file is written, before bond_key: dropped.
        assert_eq!(rig.kept(5050, S), [Out::Unread]);
        rig.written(5100, true);
        // On any other session: dropped.
        assert_eq!(rig.kept(6000, OTHER), [Out::Unread]);
        // The one that counts.
        assert_eq!(rig.kept(7000, S), [Out::Tick, line("bond_made", vec![("session", S.into())])]);
        // A second one: dropped.
        assert_eq!(rig.kept(7500, S), [Out::Unread]);
    }

    #[test]
    fn bond_kept_counts_inside_the_75_s_only() {
        let mut rig = Rig::new();
        rig.to_key(0, S); // bond_key at 5.1 s
        assert_eq!(rig.kept(80_099, S)[0], Out::Tick);
        // At 75 s, even before the tick that ends the wait: dropped.
        let mut rig = Rig::new();
        rig.to_key(0, S);
        assert_eq!(rig.kept(80_100, S), [Out::Unread]);
    }

    #[test]
    fn after_an_untick_or_a_stop_bond_kept_ticks_nothing() {
        let mut rig = Rig::new();
        rig.to_key(0, S);
        rig.bond.untick();
        assert_eq!(rig.kept(6000, S), [Out::Unread]);
        assert_eq!(rig.tick(80_100)[0], line("bond_unconfirmed", vec![("session", S.into())]));
        // Unticked before Matches: the same.
        let mut rig = Rig::new();
        rig.to_window(0, S);
        rig.bond.untick();
        rig.matches(5000);
        rig.written(5100, true);
        assert_eq!(rig.kept(6000, S), [Out::Unread]);
    }

    #[test]
    fn a_link_that_drops_after_matches_leaves_the_bond_unconfirmed() {
        let mut rig = Rig::new();
        rig.to_window(0, S);
        rig.matches(5000);
        assert!(rig.gone(5050, S).is_empty());
        // The write still ends: the bond is made, and bond_key has nowhere to go.
        let out = rig.written(5100, true);
        assert!(matches!(out.as_slice(), [Out::Bonded(_)]), "{out:?}");
        assert_eq!(rig.kept(6000, S), [Out::Unread]);
        // 75 s on: unconfirmed, with nothing to end.
        assert_eq!(rig.tick(80_100), [line("bond_unconfirmed", vec![("session", S.into())]), Out::Notice(Notice::Unconfirmed)]);
        // The same when the link drops at the question, after bond_key.
        let mut rig = Rig::new();
        rig.to_key(0, S);
        assert!(rig.gone(6000, S).is_empty());
        assert_eq!(rig.kept(6500, S), [Out::Unread]);
        assert_eq!(rig.tick(80_100), [line("bond_unconfirmed", vec![("session", S.into())]), Out::Notice(Notice::Unconfirmed)]);
    }

    #[test]
    fn after_bond_kept_the_pages_own_bye_ends_it() {
        let mut rig = Rig::new();
        rig.to_key(0, S);
        rig.kept(6000, S);
        assert!(rig.gone(7000, S).is_empty());
        assert!(!rig.bond.running());
        assert!(rig.tick(20_000).is_empty());
    }

    #[test]
    fn a_bond_open_that_doesnt_fit_its_commitment_is_refused_and_the_try_is_used() {
        let mut rig = Rig::new();
        rig.start(0);
        rig.ask(1000, S);
        assert_eq!(rig.open_with(2000, S, &base64::encode_url(&[0x3d; 32])), [no(S, BondNo::Bad), refused(S, "bad", None)]);
        assert_eq!(rig.bond.record().tries, 1);
        assert!(!rig.bond.running());
    }

    #[test]
    fn values_that_arent_32_bytes_of_base64url_are_refused_before_anything_is_hashed() {
        let good = base64::encode_url(&N_P);
        let bad = vec![String::new(), good[..42].to_owned(), format!("{good}="), format!("+{}", &good[1..]), base64::encode_url(&[0x3c; 33])];
        for bad in &bad {
            // As the commitment: refused, and no try is used.
            let mut rig = Rig::new();
            rig.start(0);
            let asked = Asked { session: S, sid: sid(), c: bad, prints: Some(PRINTS), locked: false, granting: false };
            assert_eq!(rig.ask_with(1000, asked), [no(S, BondNo::Bad), refused(S, "bad", None)], "{bad:?}");
            assert_eq!(rig.bond.record().tries, 0);
            // As nP: refused, and the try is used.
            rig.ask(2000, S);
            assert_eq!(rig.open_with(3000, S, bad), [no(S, BondNo::Bad), refused(S, "bad", None)], "{bad:?}");
            assert_eq!(rig.bond.record().tries, 1);
        }
    }

    #[test]
    fn twenty_seconds_for_bond_open() {
        let mut rig = Rig::new();
        rig.start(0);
        rig.ask(1000, S);
        assert!(rig.tick(20_999).is_empty());
        assert_eq!(rig.tick(21_000), [no(S, BondNo::Timeout), refused(S, "timeout", None)]);
        assert_eq!(rig.bond.record().tries, 1);
        assert!(!rig.bond.running());
        // A late bond_open is a message out of place.
        assert_eq!(rig.open(21_500, S), [Out::Unread]);
        // No code window was shown, so the next one isn't "again".
        assert!(!rig.next_is_again(30_000));
    }

    /// The executor hands a note to the session before it looks at the clock, so a `bond_open` or
    /// a Matches just past its wait can come before the tick that would end it. Each checks its
    /// own wait: the same end as the tick's.
    #[test]
    fn bond_open_and_matches_check_their_own_waits() {
        // bond_open: asked at 1 s, so its 20 s end at 21 s.
        let mut rig = Rig::new();
        rig.start(0);
        rig.ask(1000, S);
        assert!(matches!(rig.open(20_999, S).as_slice(), [Out::ShowCode { .. }]));
        let mut rig = Rig::new();
        rig.start(0);
        rig.ask(1000, S);
        assert_eq!(rig.open(21_000, S), [no(S, BondNo::Timeout), refused(S, "timeout", None)]);
        assert!(!rig.bond.running());
        assert_eq!(rig.bond.record().tries, 1);
        // Matches: the window ordered at 2 s and up at 3 s, so its 2 minutes end at 122 s.
        let mut rig = Rig::new();
        rig.to_window(0, S);
        assert!(rig.matches(121_999).0);
        let mut rig = Rig::new();
        rig.to_window(0, S);
        let want = vec![answer(S, "timeout", 119_000), no(S, BondNo::Timeout), refused(S, "timeout", None), Out::CloseCode];
        assert_eq!(rig.matches(122_000), (false, want));
        assert!(!rig.bond.running());
        assert!(!rig.bond.bonded());
        assert_eq!(rig.bond.record().tries, 1);
        // The window closed without an answer, so the next one says "again".
        assert!(rig.next_is_again(130_000));
    }

    /// Each window's events count for that window only: a late "up", Matches, Doesn't match or
    /// close from an older window does nothing to the one up now.
    #[test]
    fn an_older_code_windows_events_count_for_nothing() {
        let mut rig = Rig::new();
        rig.to_window(0, S);
        assert_eq!(rig.window, 1);
        // The link drops: window 1 closes, and the next try orders window 2.
        rig.gone(4000, S);
        rig.start(5000);
        rig.ask(6000, OTHER);
        assert!(matches!(rig.open(7000, OTHER).as_slice(), [Out::ShowCode { session: OTHER, window: 2, again: true, .. }]));
        // Window 1 says it is up, or that Windows wouldn't hide it: window 2 is neither.
        assert!(rig.on(7100, |bond, now, out| bond.code_shown(1, Some(Hidden::Exclude), now, out)).is_empty());
        assert!(rig.on(7100, |bond, now, out| bond.code_shown(1, None, now, out)).is_empty());
        assert!(rig.bond.running());
        assert_eq!(rig.matches_in(13_000, 2), (false, vec![]));
        // Window 2 is up at 8 s, greyed for 5 s as the "again" one.
        assert!(rig.shown(8000, Some(Hidden::Exclude)).contains(&say(OTHER, Say::Show(CODE_S))));
        // Window 1's buttons and close box, late: nothing.
        assert_eq!(rig.matches_in(14_000, 1), (false, vec![]));
        assert_eq!(rig.mismatch_in(14_000, 1), (false, vec![]));
        assert!(rig.on(14_000, |bond, now, out| bond.closed(1, now, out)).is_empty());
        assert!(rig.bond.running() && rig.bond.dead().is_none());
        // Window 2's Matches is taken.
        assert!(rig.matches_in(14_000, 2).0);
        // A new pairing's bond numbers its windows on from the old one's.
        let mut next = Rig::new();
        next.bond.windows_after(rig.bond.windows());
        next.start(0);
        next.ask(1000, S);
        assert!(matches!(next.open(2000, S).as_slice(), [Out::ShowCode { window: 3, .. }]));
    }

    #[test]
    fn two_minutes_at_the_code_window_then_the_next_window_says_again() {
        let mut rig = Rig::new();
        rig.start(0);
        rig.ask(1000, S);
        rig.open(2000, S); // ordered at 2 s
        rig.shown(3000, Some(Hidden::Monitor));
        assert!(rig.tick(121_999).is_empty());
        assert_eq!(rig.tick(122_000), [answer(S, "timeout", 119_000), no(S, BondNo::Timeout), refused(S, "timeout", None), Out::CloseCode]);
        assert_eq!(rig.matches(122_500), (false, vec![]));
        assert_eq!(rig.bond.record().tries, 1);
        // The next window is the "again" one, and Matches waits 5 s there.
        rig.start(130_000);
        rig.ask(131_000, S);
        assert!(matches!(rig.open(132_000, S).as_slice(), [Out::ShowCode { session: S, again: true, .. }]));
        assert_eq!(
            rig.shown(133_000, Some(Hidden::Exclude)),
            [say(S, Say::Show(120)), line("bond_shown", vec![("session", S.into()), ("hidden", "exclude".into()), ("again", true.into())])]
        );
        assert_eq!(rig.matches(137_999), (false, vec![]));
        assert!(rig.matches(138_000).0);
    }

    #[test]
    fn the_close_box_cancel_and_a_link_drop_close_the_window_and_mark_the_next() {
        // The close box: the 2 minutes cut short.
        let mut rig = Rig::new();
        rig.to_window(0, S);
        assert_eq!(rig.closed(4500), [answer(S, "closed", 1500), no(S, BondNo::Timeout), refused(S, "timeout", None), Out::CloseCode]);
        assert_eq!(rig.bond.record().tries, 1);
        assert!(rig.next_is_again(10_000));
        // Cancel on the phone (bond_end): the page gave up, so nothing is said back.
        let mut rig = Rig::new();
        rig.to_window(0, S);
        assert_eq!(rig.cancel(4500, S), [Out::CloseCode]);
        assert_eq!(rig.bond.record().tries, 1);
        assert!(rig.next_is_again(10_000));
        // The link drops.
        let mut rig = Rig::new();
        rig.to_window(0, S);
        assert_eq!(rig.gone(4500, S), [Out::CloseCode]);
        assert_eq!(rig.bond.record().tries, 1);
        assert!(rig.next_is_again(10_000));
        // Cancel and a drop before the window: the try is used, and no window was shown.
        let mut rig = Rig::new();
        rig.start(0);
        rig.ask(1000, S);
        assert!(rig.cancel(1500, S).is_empty());
        assert!(!rig.bond.running());
        rig.start(10_000);
        rig.ask(11_000, S);
        assert!(rig.gone(11_500, S).is_empty());
        assert!(!rig.bond.running());
        assert_eq!(rig.bond.record().tries, 2);
        assert!(!rig.next_is_again(20_000));
    }

    #[test]
    fn matches_is_greyed_for_its_first_2_seconds_and_while_no_window_is_up() {
        let mut rig = Rig::new();
        rig.to_window(0, S); // up at 3 s
        assert_eq!(rig.matches(4999), (false, vec![]));
        assert!(rig.matches(5000).0);
        // Ordered but not yet up.
        let mut rig = Rig::new();
        rig.start(0);
        rig.ask(1000, S);
        rig.open(2000, S);
        assert_eq!(rig.matches(9000), (false, vec![]));
    }

    #[test]
    fn a_code_that_cant_be_hidden_isnt_shown_and_the_try_comes_back() {
        let mut rig = Rig::new();
        rig.start(0);
        rig.ask(1000, S);
        rig.open(2000, S);
        assert_eq!(
            rig.shown(2100, None),
            [no(S, BondNo::NoHide), refused(S, "nohide", None), Out::Save(record(UNIX, 1, 0, false)), Out::Notice(Notice::NotHidden)]
        );
        assert_eq!(Notice::NotHidden.text(), "Windows wouldn't hide the pairing code, so nothing was shown.");
        assert!(!rig.bond.running());
        assert_eq!(rig.matches(9000), (false, vec![]));
        // Nothing was shown, so the next window isn't "again".
        assert!(!rig.next_is_again(10_000));
    }

    #[test]
    fn doesnt_match_kills_the_pairing_at_once() {
        let mut rig = Rig::new();
        rig.to_window(0, S); // up at 3 s
        let (taken, out) = rig.mismatch(4000);
        assert!(taken);
        let mut want = vec![answer(S, "mismatch", 1000), no(S, BondNo::Mismatch), refused(S, "mismatch", None), Out::CloseCode];
        want.extend(dead_lines(record(UNIX, 1, 1, true), Dead::Mismatch));
        assert_eq!(out, want);
        assert_eq!(Dead::Mismatch.status(), "Pairing stopped. Pair again in RigWake Setup.");
        assert_eq!(rig.bond.dead(), Some(Dead::Mismatch));
        // Dead: a start is refused, an ask says why, and the window's buttons do nothing.
        assert_eq!(rig.start(5000), (StartIs::Refused, vec![]));
        assert_eq!(rig.ask(5000, S), [no(S, BondNo::Mismatch), refused(S, "mismatch", None)]);
        assert_eq!(rig.matches(9000), (false, vec![]));
        assert_eq!(rig.mismatch(9000), (false, vec![]));
    }

    #[test]
    fn the_ten_minutes_start_at_the_earlier_of_the_file_time_and_the_first_sight() {
        // First seen now, the file written 100 s ago: 500 s left.
        let (_, out) = Rig::with(BondSetup { saved: None, bonded: false, file_time: Some(UNIX - 100), unreadable: false });
        assert_eq!(out, [Out::Save(record(UNIX, 0, 0, false)), line("pairing_seen", vec![("window_s", 500.into())])]);
        // A file time in the future is ignored.
        let (_, out) = Rig::with(BondSetup { saved: None, bonded: false, file_time: Some(UNIX + 5), unreadable: false });
        assert_eq!(out[1], line("pairing_seen", vec![("window_s", 600.into())]));
        // A restart: first seen 200 s ago, the file later. The first sight counts, and it is kept.
        let (rig, out) = Rig::with(BondSetup { saved: Some(record(UNIX - 200, 1, 1, false)), bonded: false, file_time: Some(UNIX - 50), unreadable: false });
        assert_eq!(out, [line("pairing_seen", vec![("window_s", 400.into())])]);
        assert_eq!(rig.bond.record(), record(UNIX - 200, 1, 1, false));
        // A first sight in the future (the clock was set back): it counts as now.
        let (_, out) = Rig::with(BondSetup { saved: Some(record(UNIX + 3600, 0, 0, false)), bonded: false, file_time: None, unreadable: false });
        assert_eq!(out, [line("pairing_seen", vec![("window_s", 600.into())])]);
        // An old pairing, its window long over: dead at once.
        let (rig, out) = Rig::with(BondSetup { saved: None, bonded: false, file_time: Some(UNIX - 600), unreadable: false });
        let mut want = vec![Out::Save(record(UNIX, 0, 0, false))];
        want.extend(dead_lines(record(UNIX, 0, 0, true), Dead::Window));
        assert_eq!(out, want);
        assert_eq!(rig.bond.dead(), Some(Dead::Window));
        assert_eq!(Dead::Window.status(), "Pairing ran out. Pair again in RigWake Setup.");
    }

    #[test]
    fn a_bond_ask_must_come_inside_the_ten_minutes() {
        let mut rig = Rig::new();
        rig.start(0);
        assert!(rig.ask(599_999, S).contains(&asked_line(S, 1, 1)));
        let mut rig = Rig::new();
        rig.start(0);
        let mut want = vec![no(S, BondNo::Window), refused(S, "window", None)];
        want.extend(dead_lines(record(UNIX, 1, 0, true), Dead::Window));
        assert_eq!(rig.ask(600_000, S), want);
        // And a start after it: refused, and the pairing is dead.
        let mut rig = Rig::new();
        assert_eq!(rig.start(600_000), (StartIs::Refused, dead_lines(record(UNIX, 0, 0, true), Dead::Window)));
    }

    #[test]
    fn a_bond_begun_in_time_may_finish_after_the_window() {
        let mut rig = Rig::new();
        rig.start(0);
        rig.ask(590_000, S);
        rig.open(595_000, S);
        rig.shown(596_000, Some(Hidden::Exclude));
        assert!(rig.tick(700_000).is_empty());
        assert!(rig.matches(700_000).0);
        rig.written(700_100, true);
        assert!(rig.bond.bonded());
        assert_eq!(rig.kept(701_000, S)[0], Out::Tick);
        assert_eq!(rig.bond.dead(), None);
    }

    #[test]
    fn a_try_that_fails_after_the_window_ends_the_pairing() {
        let mut rig = Rig::new();
        rig.start(0);
        rig.ask(590_000, S);
        let mut want = vec![no(S, BondNo::Timeout), refused(S, "timeout", None)];
        want.extend(dead_lines(record(UNIX, 1, 1, true), Dead::Window));
        assert_eq!(rig.tick(610_000), want);
    }

    #[test]
    fn with_no_bond_running_the_window_ends_the_pairing_by_itself() {
        let mut rig = Rig::new();
        rig.start(0);
        assert!(rig.tick(599_999).is_empty());
        assert_eq!(rig.tick(600_000), dead_lines(record(UNIX, 1, 0, true), Dead::Window));
        assert!(rig.tick(601_000).is_empty());
    }

    #[test]
    fn three_tries_and_the_pairing_is_dead() {
        let mut rig = Rig::new();
        for (try_, ms) in [(1u32, 0u64), (2, 30_000), (3, 60_000)] {
            rig.start(ms);
            assert!(rig.ask(ms + 1000, S).contains(&asked_line(S, try_, 599 - ms / 1000)));
            let mut want = vec![no(S, BondNo::Timeout), refused(S, "timeout", None)];
            if try_ == 3 {
                want.extend(dead_lines(record(UNIX, 3, 3, true), Dead::Tries));
            }
            assert_eq!(rig.tick(ms + 21_000), want, "try {try_}");
        }
        assert_eq!(rig.bond.dead(), Some(Dead::Tries));
        assert_eq!(rig.start(90_000), (StartIs::Refused, vec![]));
        assert_eq!(rig.ask(91_000, S), [no(S, BondNo::Tries), refused(S, "tries", None)]);
    }

    #[test]
    fn four_starts_are_answered_and_the_fifth_kills_the_pairing() {
        let mut rig = Rig::new();
        for n in 1..=4u32 {
            assert_eq!(rig.start(u64::from(n) * 1000), (StartIs::Answered, vec![Out::Save(record(UNIX, n, 0, false))]));
        }
        assert_eq!(rig.start(5000), (StartIs::Refused, dead_lines(record(UNIX, 4, 0, true), Dead::Starts)));
        assert_eq!(rig.start(6000), (StartIs::Refused, vec![]));
        assert_eq!(Dead::Starts.status(), "Pairing ran out. Pair again in RigWake Setup.");
        // An ask on a session that is still up hears the pairing ran out.
        assert_eq!(rig.ask(7000, S), [no(S, BondNo::Tries), refused(S, "tries", None)]);
    }

    #[test]
    fn a_start_while_a_bond_runs_is_dropped_and_the_bond_goes_on() {
        let mut rig = Rig::new();
        rig.start(0);
        // Before bond_nonce no bond runs: a start is answered (the newest start wins, in the session).
        assert_eq!(rig.start(500).0, StartIs::Answered);
        rig.ask(1000, S);
        let dropped = |count: u64| vec![line("start_dropped", vec![("why", "bond_running".into()), ("count", count.into())])];
        assert_eq!(rig.start(2000), (StartIs::Dropped, dropped(1)));
        rig.open(3000, S);
        assert_eq!(rig.start(4000), (StartIs::Dropped, dropped(2)));
        rig.shown(4500, Some(Hidden::Exclude));
        assert!(rig.matches(6500).0);
        assert_eq!(rig.start(6600), (StartIs::Dropped, dropped(3)));
        // Not counted among the four.
        assert_eq!(rig.bond.record().starts, 2);
        rig.written(7000, true);
        // Bonded: the QR key starts nothing any more.
        assert_eq!(rig.start(8000), (StartIs::Refused, vec![]));
    }

    #[test]
    fn refusals_that_use_no_try() {
        let mut rig = Rig::new();
        rig.start(0);
        let c = base64::encode_url(&commitment(&N_P).unwrap());
        let asked = |locked: bool, granting: bool, prints: Option<Prints>| Asked { session: S, sid: sid(), c: &c, prints, locked, granting };
        assert_eq!(rig.ask_with(1000, asked(true, false, Some(PRINTS))), [no(S, BondNo::Locked), refused(S, "locked", None)]);
        assert_eq!(rig.ask_with(1000, asked(false, true, Some(PRINTS))), [no(S, BondNo::Busy), refused(S, "busy", None)]);
        assert_eq!(rig.ask_with(1000, asked(false, false, None)), [no(S, BondNo::Error), refused(S, "error", Some("fingerprints"))]);
        rig.fail.store(true, SeqCst);
        assert_eq!(rig.ask_with(1000, asked(false, false, Some(PRINTS))), [no(S, BondNo::Error), refused(S, "error", Some("random"))]);
        assert_eq!(rig.bond.record().tries, 0);
        assert!(!rig.bond.running());
        // Then a good one is the first try.
        assert!(rig.ask(2000, S).contains(&asked_line(S, 1, 598)));
        // Another ask in the same session while its bond runs, or from another session: busy.
        assert_eq!(rig.ask(3000, S), [no(S, BondNo::Busy), refused(S, "busy", None)]);
        assert_eq!(rig.ask(3000, OTHER), [no(OTHER, BondNo::Busy), refused(OTHER, "busy", None)]);
        assert_eq!(rig.bond.record().tries, 1);
        // The bond goes on.
        assert!(matches!(rig.open(4000, S).as_slice(), [Out::ShowCode { .. }]));
    }

    #[test]
    fn one_bond_per_pairing() {
        let mut rig = Rig::new();
        rig.to_key(0, S);
        assert_eq!(rig.ask(20_000, OTHER), [no(OTHER, BondNo::Bonded), refused(OTHER, "bonded", None)]);
        assert_eq!(rig.start(20_000), (StartIs::Refused, vec![]));
        // A helper that starts with a bond: no window, no tries, nothing to say.
        let (mut rig, out) = Rig::with(BondSetup { saved: Some(record(UNIX - 9999, 1, 1, false)), bonded: true, file_time: None, unreadable: false });
        assert!(out.is_empty(), "{out:?}");
        assert!(rig.bond.bonded());
        assert_eq!(rig.ask(0, S), [no(S, BondNo::Bonded), refused(S, "bonded", None)]);
        assert!(rig.tick(10_000_000).is_empty());
        assert_eq!(rig.bond.next_deadline(rig.at(0)), None);
    }

    #[test]
    fn a_dead_pairing_stays_dead_across_a_restart() {
        let (mut rig, out) = Rig::with(BondSetup { saved: Some(record(UNIX - 30, 2, 1, true)), bonded: false, file_time: None, unreadable: false });
        // Not logged again; the tray is told.
        assert_eq!(out, [Out::Dead(Dead::Window)]);
        assert_eq!(rig.bond.dead(), Some(Dead::Window));
        assert_eq!(rig.start(1000), (StartIs::Refused, vec![]));
        assert_eq!(rig.ask(1000, S), [no(S, BondNo::Window), refused(S, "window", None)]);
        assert!(rig.tick(2000).is_empty());
        assert_eq!(rig.bond.next_deadline(rig.at(2000)), None);
    }

    /// The helper stopped while its third try ran, so the record says 3 tries and not dead. It
    /// dies as it starts, before a start can be answered.
    #[test]
    fn three_tries_kept_and_not_dead_die_at_the_restart() {
        let (mut rig, out) = Rig::with(BondSetup { saved: Some(record(UNIX - 30, 3, 3, false)), bonded: false, file_time: None, unreadable: false });
        assert_eq!(out, dead_lines(record(UNIX - 30, 3, 3, true), Dead::Tries));
        assert_eq!(rig.bond.dead(), Some(Dead::Tries));
        assert_eq!(rig.start(1000), (StartIs::Refused, vec![]));
        assert_eq!(rig.ask(1000, S), [no(S, BondNo::Tries), refused(S, "tries", None)]);
    }

    /// Whether an earlier code window closed without an answer isn't kept. After a restart, any
    /// try used before makes the next window the "again" one, as the safer of the two.
    #[test]
    fn after_a_restart_a_used_try_makes_the_next_window_say_again() {
        let (mut rig, out) = Rig::with(BondSetup { saved: Some(record(UNIX - 30, 1, 1, false)), bonded: false, file_time: None, unreadable: false });
        assert_eq!(out, [line("pairing_seen", vec![("window_s", 570.into())])]);
        assert!(rig.next_is_again(1000));
        // No try used: the first window is the plain one.
        let (mut rig, _) = Rig::with(BondSetup { saved: Some(record(UNIX - 30, 1, 0, false)), bonded: false, file_time: None, unreadable: false });
        assert!(!rig.next_is_again(1000));
    }

    /// A file of the pairing can't be read and no bond is kept: the pairing starts dead, says
    /// why, and keeps nothing, so the file is left as it is. Whatever the record said.
    #[test]
    fn a_pairing_whose_files_cant_be_read_starts_dead_and_keeps_nothing() {
        for saved in [None, Some(record(UNIX - 30, 1, 1, false)), Some(record(UNIX - 30, 2, 1, true))] {
            let (mut rig, out) = Rig::with(BondSetup { saved, bonded: false, file_time: Some(UNIX - 5), unreadable: true });
            assert_eq!(out, [line("pairing_dead", vec![("reason", "file".into())]), Out::Dead(Dead::File)], "{saved:?}");
            assert_eq!(rig.bond.dead(), Some(Dead::File));
            assert_eq!(rig.start(1000), (StartIs::Refused, vec![]));
            assert_eq!(rig.ask(1000, S), [no(S, BondNo::Window), refused(S, "window", None)]);
            assert!(rig.tick(700_000).is_empty());
            assert_eq!(rig.bond.next_deadline(rig.at(2000)), None);
        }
        assert_eq!(Dead::File.status(), "Pairing ran out. Pair again in RigWake Setup.");
    }

    #[test]
    fn the_bond_file_is_written_before_bond_key_goes_out() {
        let mut rig = Rig::new();
        rig.to_window(0, S);
        let (_, out) = rig.matches(5000);
        let Some(Out::WriteBond(made)) = out.last().cloned() else { panic!("{out:?}") };
        assert_eq!(out, [answer(S, "matches", 2000), Out::CloseCode, Out::WriteBond(made.clone())]);
        // Nothing is sent and nothing switches until the write's result.
        assert!(!rig.bond.bonded());
        assert_eq!(rig.written(5100, true), [Out::Bonded(made.clone()), say(S, Say::Key(made))]);
        assert!(rig.bond.bonded());
        // A second result changes nothing.
        assert!(rig.written(5200, true).is_empty());
    }

    #[test]
    fn a_bond_file_that_cant_be_written_switches_nothing() {
        let mut rig = Rig::new();
        rig.to_window(0, S);
        rig.matches(5000);
        assert_eq!(rig.written(5100, false), [no(S, BondNo::Error), refused(S, "error", Some("file"))]);
        assert!(!rig.bond.bonded());
        assert!(!rig.bond.running());
        // The QR key is still good inside the window: another try.
        assert_eq!(rig.start(6000).0, StartIs::Answered);
        assert!(rig.ask(7000, S).contains(&asked_line(S, 2, 593)));
        // Random bytes that can't be made at Matches: the same.
        let mut rig = Rig::new();
        rig.to_window(0, S);
        rig.fail.store(true, SeqCst);
        let (taken, out) = rig.matches(5000);
        assert!(taken);
        assert_eq!(out, [answer(S, "matches", 2000), Out::CloseCode, no(S, BondNo::Error), refused(S, "error", Some("random"))]);
        assert!(!rig.bond.bonded());
    }

    #[test]
    fn a_finished_bond_hands_on_new_keys_new_names_and_the_tick() {
        let mut rig = Rig::new();
        let (made, _) = rig.to_key(0, S);
        // b and the two names come from the random source at Matches, and differ.
        assert_eq!(made.secret.bytes(), &std::array::from_fn::<u8, 32, _>(|at| at as u8 + 33));
        assert_eq!(made.up, channel_name(&std::array::from_fn(|at| at as u8 + 65)));
        assert_eq!(made.down, channel_name(&std::array::from_fn(|at| at as u8 + 81)));
        assert_ne!(made.up, made.down);
        assert_eq!(made.made, UNIX + 5);
        // Its keys are stage 1's, made from b.
        let body = envelope::seal(&made.keys().unwrap(), Way::Up, "a test text").unwrap();
        assert_eq!(envelope::open(&Keys::derive(made.secret.bytes()).unwrap(), Way::Up, &body).as_deref(), Some("a test text"));
        // And the tick comes with bond_kept.
        assert_eq!(rig.kept(6000, S), [Out::Tick, line("bond_made", vec![("session", S.into())])]);
    }

    #[test]
    fn bond_messages_out_of_place_are_unread() {
        let mut rig = Rig::new();
        rig.start(0);
        assert_eq!(rig.open(1000, S), [Out::Unread]);
        assert_eq!(rig.cancel(1000, S), [Out::Unread]);
        rig.ask(1000, S);
        assert_eq!(rig.open(2000, OTHER), [Out::Unread]);
        assert_eq!(rig.cancel(2000, OTHER), [Out::Unread]);
        // The window's own events, with no window, do nothing.
        assert!(rig.shown(2000, Some(Hidden::Exclude)).is_empty());
        assert!(rig.closed(2000).is_empty());
        assert_eq!(rig.mismatch(2000), (false, vec![]));
        assert!(rig.written(2000, true).is_empty());
        // The bond still runs.
        assert!(matches!(rig.open(3000, S).as_slice(), [Out::ShowCode { .. }]));
        assert_eq!(rig.open(3500, S), [Out::Unread]);
        // After bond_key, bond_end is out of place too.
        let mut rig = Rig::new();
        rig.to_key(0, S);
        assert_eq!(rig.cancel(6000, S), [Out::Unread]);
    }

    #[test]
    fn the_next_deadline_is_the_running_steps_wait_or_the_windows_end() {
        let mut rig = Rig::new();
        let after = |rig: &Rig, ms: u64| rig.base + Duration::from_millis(ms);
        assert_eq!(rig.bond.next_deadline(rig.at(1000)), Some(after(&rig, 600_000)));
        rig.start(0);
        rig.ask(1000, S);
        assert_eq!(rig.bond.next_deadline(rig.at(1000)), Some(after(&rig, 21_000)));
        rig.open(2000, S);
        assert_eq!(rig.bond.next_deadline(rig.at(2000)), Some(after(&rig, 122_000)));
        rig.shown(3000, Some(Hidden::Exclude));
        rig.matches(5000);
        assert_eq!(rig.bond.next_deadline(rig.at(5000)), None);
        rig.written(5100, true);
        assert_eq!(rig.bond.next_deadline(rig.at(5100)), Some(after(&rig, 80_100)));
        rig.kept(6000, S);
        assert_eq!(rig.bond.next_deadline(rig.at(6000)), Some(after(&rig, 16_000)));
        rig.tick(16_000);
        assert_eq!(rig.bond.next_deadline(rig.at(16_000)), None);
    }

    #[test]
    fn a_new_pairing_closes_the_code_window_and_ends_the_try() {
        let mut rig = Rig::new();
        rig.to_window(0, S);
        let mut out = Vec::new();
        rig.bond.pairing_gone(&mut out);
        assert_eq!(out, [Out::CloseCode]);
        assert!(!rig.bond.running());
    }

    #[test]
    fn no_log_line_holds_the_code_a_secret_a_number_a_fingerprint_or_a_name() {
        // A try refused as bad, one whose code couldn't be hidden, then a bond made and kept.
        let mut rig = Rig::new();
        let mut out = rig.start(0).1;
        out.extend(rig.ask(1000, S));
        out.extend(rig.open_with(2000, S, &base64::encode_url(&[9; 32])));
        out.extend(rig.start(3000).1);
        out.extend(rig.ask(4000, S));
        out.extend(rig.open(5000, S));
        out.extend(rig.shown(6000, None));
        let (made, more) = rig.to_key(10_000, S);
        out.extend(more);
        out.extend(rig.kept(16_000, S));
        out.extend(rig.tick(26_000));
        // A window that timed out, and one answered Doesn't match.
        let mut rig = Rig::new();
        out.extend(rig.to_window(0, S));
        out.extend(rig.tick(122_000));
        out.extend(rig.to_window(130_000, S));
        out.extend(rig.mismatch(135_000).1);
        let mut secrets = vec![hex_of(made.secret.bytes()), base64::encode_url(made.secret.bytes()), made.up.as_str().into(), made.down.as_str().into()];
        for value in [N_P, PRINTS.pc, PRINTS.phone, commitment(&N_P).unwrap()] {
            secrets.extend([hex_of(&value), base64::encode_url(&value)]);
        }
        for order in &out {
            match order {
                Out::Send { say: Say::Nonce(n_h), .. } => secrets.extend([hex_of(n_h), base64::encode_url(n_h)]),
                Out::ShowCode { code, .. } => secrets.extend([code.digits(), code.to_string()]),
                _ => {}
            }
        }
        let logs: Vec<String> = out
            .iter()
            .filter_map(|order| match order {
                Out::Log(line) => Some(format!("{} {}", line.event, serde_json::to_string(&line.fields).unwrap())),
                _ => None,
            })
            .collect();
        assert!(logs.len() > 10);
        for log in &logs {
            for secret in &secrets {
                assert!(!log.contains(secret.as_str()), "{log}");
            }
        }
        // And Debug, for any order printed while testing, shows none of them either.
        let shown = format!("{out:?}");
        for secret in &secrets {
            assert!(!shown.contains(secret.as_str()), "{secret}");
        }
    }

    fn hex_of(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    // ---- What is kept ----

    fn a_made_bond() -> Made {
        Made { secret: Secret([9; 32]), up: channel_name(&[1; 16]), down: channel_name(&[2; 16]), made: 1_800_000_000 }
    }

    #[test]
    fn the_memory_keep_holds_the_record_the_bond_and_the_tick_until_the_pairing_changes() {
        let mut keep = MemoryKeep::default();
        // Nothing kept: a pairing never seen, with no bond, and no tick.
        assert_eq!(keep.bond(), None);
        assert_eq!(keep.setup(), BondSetup { saved: None, bonded: false, file_time: None, unreadable: false });
        assert!(!keep.allow());
        // No tick without a bond.
        keep.save_allow(true).unwrap();
        assert!(!keep.allow());
        keep.save_allow(false).unwrap();
        let record = Record { seen: 1_800_000_000, starts: 2, tries: 1, dead: false };
        keep.save_record(record).unwrap();
        assert_eq!(keep.setup(), BondSetup { saved: Some(record), bonded: false, file_time: None, unreadable: false });
        keep.write_bond(&a_made_bond()).unwrap();
        assert_eq!(keep.bond(), Some(a_made_bond()));
        assert!(keep.setup().bonded);
        // The tick comes with the bond only as the development build starts; after that, from
        // the bond's `bond_kept` or the tray, and it goes with an untick or a stop.
        assert!(!keep.allow());
        keep.save_allow(true).unwrap();
        assert!(keep.allow());
        keep.save_allow(false).unwrap();
        assert!(!keep.allow());
        // A new pairing, or `bond reset`: all of it goes, and the bond is said to have gone. It
        // never reads as the same pairing: nothing outlives a change in memory.
        keep.save_allow(true).unwrap();
        assert_eq!(keep.pairing(Holds::Pairing("an id".into())), Change { same: false, removed: Some(Removed::Paired) });
        assert_eq!(keep.bond(), None);
        assert_eq!(keep.setup(), BondSetup { saved: None, bonded: false, file_time: None, unreadable: false });
        assert!(!keep.allow());
        assert_eq!(keep.pairing(Holds::Pairing("an id".into())), Change { same: false, removed: None });
        // No pairing, or one that can't be used: the bond goes too.
        for holds in [Holds::Nothing, Holds::Unusable] {
            let mut keep = MemoryKeep::bonded(a_made_bond());
            assert_eq!(keep.pairing(holds), Change { same: false, removed: Some(Removed::Unpaired) });
            assert_eq!(keep.bond(), None);
            assert!(!keep.allow());
        }
        // The development build's start: its fixed bond, ticked as after a bond.
        let keep = MemoryKeep::bonded(a_made_bond());
        assert_eq!(keep.bond(), Some(a_made_bond()));
        assert_eq!(keep.setup(), BondSetup { saved: None, bonded: true, file_time: None, unreadable: false });
        assert!(keep.allow());
    }

    #[test]
    fn a_removed_bond_has_its_words_in_the_log() {
        assert_eq!(Removed::Paired.word(), "paired");
        assert_eq!(Removed::Unpaired.word(), "unpaired");
        assert_eq!(Removed::StaleFile.word(), "stale_file");
    }
}
