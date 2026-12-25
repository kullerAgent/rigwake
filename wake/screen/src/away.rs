//! The rules of away from home, pure: the away code and its two limits, the pass, the chain of
//! away sessions with its "Still there?" clock, and the switch's end time.
//! Design: docs/superpowers/specs/2026-12-20-rigwake-screen-stage3-away-design.md, "Safety"
//! ("Allow away and the away code", "The pass", "What stops a session when nobody is at the PC",
//! rules 7 and 8). Plan: docs/superpowers/plans/2026-12-21-rigwake-screen-stage3-step2-safety.md,
//! readings 8, 9, 11, 12 and 15.
//!
//! One machine from what happened and the time to what to do. It has no file, no clock and no
//! random call of its own: the core reads and writes the files and does what it is told, gives
//! the time with each event, and gives the machine the draw it makes passes from. The code and a
//! pass are compared in constant time, wiped when dropped, and in no Debug text.
//!
//! Every wrong code or pass is counted and handed out to be saved before it is answered: the
//! answer waits for `Event::Saved`. A save that fails unticks the switch and ends the session.

use std::collections::VecDeque;
use std::fmt;

use crate::base64;
use crate::crypto;
use crate::json;

/// Wrong codes or passes in a row that untick the switch (rule 7).
pub const ROW_LIMIT: u32 = 10;
/// Wrong codes or passes in all, for one code, that untick the switch. A right code clears only
/// the row, so someone with a copy of the bond's secret can't try 9, wait for the owner's right
/// code, and try 9 more for ever. Only a new code clears it.
pub const ALL_LIMIT: u32 = 30;
/// One try in 2 s at most. A try inside it is dropped unread, uncounted and unanswered.
pub const TRY_GAP_MS: u64 = 2_000;
/// An away session that shows no right code and no good pass in 2 minutes ends (`bye` `idle`).
pub const CODE_WAIT_MS: u64 = 120_000;
/// One touch in 5 s at most feeds "Still there?"; one inside it is dropped.
pub const TOUCH_GAP_MS: u64 = 5_000;
/// The helper ends a silent chain this long after the page should have ended it.
pub const HELPER_GRACE_MS: u64 = 5_000;
/// The switch's end time for 1 day, in seconds.
pub const DAY_S: u64 = 86_400;
/// The switch's end time for 1 week, in seconds.
pub const WEEK_S: u64 = 7 * DAY_S;
/// A pass is 16 random bytes,
pub const PASS_BYTES: usize = 16;
/// written as 22 letters of base64url.
pub const PASS_LETTERS: usize = 22;

/// A draw of 4 bytes is a number below 2^32. Below this, the largest multiple of 1,000,000 that
/// fits, each of the million codes comes from exactly 4,294 numbers. A draw at or above it is
/// thrown away, so no code is likelier than another.
const DRAW_BELOW: u64 = 4_294_000_000;
/// Draws one code may take. About 1 draw in 4,400 is thrown away, so a real generator never gets
/// here; a broken one that gives only high numbers makes no code.
const DRAW_TRIES: usize = 32;

/// Where the machine's random bytes come from: the core gives `crypto::random`, the tests a
/// made-up one. False when the draw failed.
pub type Draw = Box<dyn FnMut(&mut [u8]) -> bool + Send>;

/// The time, as the machine takes it with each event. `ms` is on a clock that only goes forward
/// (since the core began), for the tries, the pass and "Still there?". `unix` is the wall clock in
/// seconds, for the switch's end time and when a chain began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    pub ms: u64,
    pub unix: u64,
}

/// The clocks of "Still there?" and the pass. `REAL` is the design's; the development build may
/// make them short.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// No touch for this long: the page asks "Still there?".
    pub ask_ms: u64,
    /// No answer for this long after it: the page ends the session.
    pub answer_ms: u64,
    /// A pass is good for this long after the old link fell silent or was replaced.
    pub pass_ms: u64,
}

impl Timing {
    /// 10 minutes, 60 s and 90 s.
    pub const REAL: Timing = Timing { ask_ms: 600_000, answer_ms: 60_000, pass_ms: 90_000 };

    /// The development build's `still soon`: 10 s and 5 s in place of 10 minutes and 60 s, so the
    /// helper ends a silent chain 20 s after its last touch. The pass keeps its 90 s.
    #[cfg(feature = "dev")]
    pub const SOON: Timing = Timing { ask_ms: 10_000, answer_ms: 5_000, pass_ms: 90_000 };

    /// How long a chain lives with no touch before the helper ends it: the page's two clocks and
    /// 5 s more.
    pub fn idle_ms(&self) -> u64 {
        self.ask_ms.saturating_add(self.answer_ms).saturating_add(HELPER_GRACE_MS)
    }
}

/// Whether two byte strings are the same, in constant time for one length: an OR over every XOR,
/// read to the end. Strings of different lengths differ; a length is no secret here.
fn same(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut differ = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        differ |= x ^ y;
    }
    std::hint::black_box(differ) == 0
}

/// Whether every byte is an ASCII digit.
fn all_digits(bytes: &[u8]) -> bool {
    bytes.iter().all(u8::is_ascii_digit)
}

/// The six digits of a number below 1,000,000, leading zeros kept.
fn six_digits(mut number: u32) -> [u8; 6] {
    let mut digits = [b'0'; 6];
    for place in digits.iter_mut().rev() {
        *place = b'0' + (number % 10) as u8;
        number /= 10;
    }
    digits
}

/// The away code: six ASCII digits, made by the PC. Equality is in constant time; Debug shows
/// nothing of it; it is wiped when dropped.
#[derive(Clone)]
pub struct AwayCode([u8; 6]);

impl AwayCode {
    /// The code of one draw of 4 bytes, or None for a draw that must be thrown away.
    pub fn from_draw(draw: [u8; 4]) -> Option<AwayCode> {
        let number = u64::from(u32::from_be_bytes(draw));
        if number >= DRAW_BELOW {
            return None;
        }
        Some(AwayCode(six_digits((number % 1_000_000) as u32)))
    }

    /// A new code from `draw`, drawing again for a draw thrown away. None if the draw fails.
    pub fn make(draw: &mut dyn FnMut(&mut [u8]) -> bool) -> Option<AwayCode> {
        for _ in 0..DRAW_TRIES {
            let mut bytes = [0u8; 4];
            let drawn = draw(&mut bytes);
            let code = if drawn { AwayCode::from_draw(bytes) } else { None };
            crypto::wipe(&mut bytes);
            if !drawn {
                return None;
            }
            if code.is_some() {
                return code;
            }
        }
        None
    }

    /// Exactly six ASCII digits, as the code file holds them once unprotected, or None.
    pub fn read(bytes: &[u8]) -> Option<AwayCode> {
        let digits: [u8; 6] = bytes.try_into().ok()?;
        let code = AwayCode(digits);
        all_digits(&code.0).then_some(code)
    }

    /// The six digits, for the code file and the ask's pipe only.
    pub fn digits(&self) -> &[u8; 6] {
        &self.0
    }

    /// Whether `sent` is this code: all six digits are read, whatever the first differing one.
    pub fn matches(&self, sent: &SentCode) -> bool {
        same(&self.0, &sent.0)
    }
}

impl PartialEq for AwayCode {
    fn eq(&self, other: &AwayCode) -> bool {
        same(&self.0, &other.0)
    }
}

impl Eq for AwayCode {}

impl Drop for AwayCode {
    fn drop(&mut self) {
        crypto::wipe(&mut self.0);
    }
}

impl fmt::Debug for AwayCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AwayCode(..)")
    }
}

/// The code the page sent: exactly six ASCII digits. Like the code, never in a Debug text.
#[derive(Clone)]
pub struct SentCode([u8; 6]);

impl SentCode {
    /// The `c` of a `code` message: exactly six ASCII digits, or None.
    pub fn read(text: &str) -> Option<SentCode> {
        let digits: [u8; 6] = text.as_bytes().try_into().ok()?;
        let sent = SentCode(digits);
        all_digits(&sent.0).then_some(sent)
    }
}

impl PartialEq for SentCode {
    fn eq(&self, other: &SentCode) -> bool {
        same(&self.0, &other.0)
    }
}

impl Eq for SentCode {}

impl Drop for SentCode {
    fn drop(&mut self) {
        crypto::wipe(&mut self.0);
    }
}

impl fmt::Debug for SentCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SentCode(..)")
    }
}

/// Whether a byte is a letter of base64url.
fn url_letter(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

/// The pass: 16 random bytes as 22 letters of base64url. It lives in memory only, is compared in
/// constant time, is wiped when dropped, and is in no Debug text.
#[derive(Clone)]
pub struct Pass([u8; PASS_LETTERS]);

impl Pass {
    /// The pass of 16 drawn bytes.
    pub fn of(bytes: &[u8; PASS_BYTES]) -> Pass {
        let mut text = base64::encode_url(bytes).into_bytes();
        let mut letters = [0u8; PASS_LETTERS];
        for (place, letter) in letters.iter_mut().zip(text.iter()) {
            *place = *letter;
        }
        crypto::wipe(&mut text);
        Pass(letters)
    }

    /// The 22 letters, for the message that gives it.
    pub fn text(&self) -> &str {
        // Only base64url letters are ever kept.
        std::str::from_utf8(&self.0).unwrap_or("")
    }

    /// Whether `sent` is this pass, all 22 letters read.
    pub fn matches(&self, sent: &SentPass) -> bool {
        same(&self.0, &sent.0)
    }

    /// `{"y":"pass","p":"<22 letters>"}`, the message that gives it to the page.
    pub fn message(&self) -> String {
        json::object(&[("y", "pass".into()), ("p", self.text().into())])
    }
}

impl PartialEq for Pass {
    fn eq(&self, other: &Pass) -> bool {
        same(&self.0, &other.0)
    }
}

impl Eq for Pass {}

impl Drop for Pass {
    fn drop(&mut self) {
        crypto::wipe(&mut self.0);
    }
}

impl fmt::Debug for Pass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pass(..)")
    }
}

/// The pass the page sent: exactly 22 letters of base64url. Never in a Debug text.
#[derive(Clone)]
pub struct SentPass([u8; PASS_LETTERS]);

impl SentPass {
    /// The `p` of a `pass` message: exactly 22 letters of base64url, or None.
    pub fn read(text: &str) -> Option<SentPass> {
        let letters: [u8; PASS_LETTERS] = text.as_bytes().try_into().ok()?;
        let sent = SentPass(letters);
        sent.0.iter().all(|&byte| url_letter(byte)).then_some(sent)
    }
}

impl PartialEq for SentPass {
    fn eq(&self, other: &SentPass) -> bool {
        same(&self.0, &other.0)
    }
}

impl Eq for SentPass {}

impl Drop for SentPass {
    fn drop(&mut self) {
        crypto::wipe(&mut self.0);
    }
}

impl fmt::Debug for SentPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SentPass(..)")
    }
}

/// The last away session, for the answer to a right code and the tray: when it began (unix
/// seconds, 0 for none), how long it ran (seconds), and whether it had control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Last {
    pub at: u64,
    pub s: u64,
    pub ctl: bool,
}

/// What the away file holds besides its version and its pairing, as the machine keeps it. The
/// default is what a missing or unreadable file reads as: unticked, nothing counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Record {
    /// The switch is ticked.
    pub on: bool,
    /// Its end time, unix seconds; 0 for none.
    pub until: u64,
    /// Wrong codes or passes since the last right code.
    pub row: u32,
    /// Wrong codes or passes since this code was made.
    pub all: u32,
    /// The lock is owed (Part F).
    pub owed: bool,
    pub last: Last,
    /// Lock the PC after away control is unticked: no new mark is written. As installed, after a
    /// new pairing and in a file that can't be read it is false: the PC locks.
    pub no_lock: bool,
}

/// How long the switch stays ticked: the ask window's three answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    Day,
    Week,
    Open,
}

impl Until {
    /// The end time for a tick at `now_unix`: 1 day or 1 week on, or 0 for no end.
    pub fn end(self, now_unix: u64) -> u64 {
        match self {
            Until::Day => now_unix.saturating_add(DAY_S),
            Until::Week => now_unix.saturating_add(WEEK_S),
            Until::Open => 0,
        }
    }

    /// Its word in the log.
    pub fn word(self) -> &'static str {
        match self {
            Until::Day => "day",
            Until::Week => "week",
            Until::Open => "open",
        }
    }
}

/// What unticked the switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// The tray's untick.
    Menu,
    /// Its end time.
    EndTime,
    /// A limit of wrong codes.
    Limit,
    /// The bond went: a new pairing, Unpair screen.
    Bond,
    /// Stop RigWake Screen.
    Stop,
    /// A save of the away file failed.
    Save,
}

impl By {
    /// Its word in the log's `away` line.
    pub fn word(self) -> &'static str {
        match self {
            By::Menu => "menu",
            By::EndTime => "end_time",
            By::Limit => "limit",
            By::Bond => "bond",
            By::Stop => "stop",
            By::Save => "save",
        }
    }
}

/// The design's events that void the pass, other than the switch, the clock, a limit, a new
/// pairing and a restart, which the machine sees in their own way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Void {
    /// `bye` from the phone.
    Bye,
    /// Stop watching, at the PC.
    StopWatching,
    /// The stop keys.
    StopKeys,
    /// Allow control unticked.
    ControlOff,
    /// A lock at the PC.
    Locked,
    /// Lock PC, from the phone.
    LockPc,
    /// The core's orderly end (`quit`): the plan's word for it is `stop`.
    Quit,
}

impl Void {
    /// Its word in the log.
    pub fn word(self) -> &'static str {
        match self {
            Void::Bye => "bye",
            Void::StopWatching => "stop_watching",
            Void::StopKeys => "stop_keys",
            Void::ControlOff => "control_off",
            Void::Locked => "locked",
            Void::LockPc => "lock_pc",
            Void::Quit => "stop",
        }
    }
}

/// How a session's link went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone {
    /// It fell silent at `since` (ms) and ended for it.
    Silent { since: u64 },
    /// A new start replaced it.
    Replaced,
    /// It ended by one of the events that void the pass.
    Void(Void),
}

/// Why the helper ends a session itself, as its `bye` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bye {
    /// No right code in 2 minutes, or no touch for "Still there?" and 5 s more.
    Idle,
    /// The switch was unticked.
    AwayOff,
    /// Lock the PC after away control was ticked while the chain lived, and it couldn't be saved.
    Unsaved,
}

impl Bye {
    /// The `r` of the `bye` message.
    pub fn word(self) -> &'static str {
        match self {
            Bye::Idle => "idle",
            Bye::AwayOff => "away_off",
            Bye::Unsaved => "error",
        }
    }
}

/// What brought an away session its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    Code,
    Pass,
}

/// Why a pass was wrong, for the log only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassWhy {
    /// None lived.
    None,
    /// Its 90 s were over.
    Late,
    /// Another one lives.
    Wrong,
}

impl PassWhy {
    /// Its word in the log's `pass` line.
    pub fn word(self) -> &'static str {
        match self {
            PassWhy::None => "none",
            PassWhy::Late => "late",
            PassWhy::Wrong => "wrong",
        }
    }
}

/// What was tried and found wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tried {
    Code,
    Pass(PassWhy),
}

/// The answer to a code or a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Wrong. The message says that and nothing else, never what is left; what was tried is for
    /// the log.
    Wrong(Tried),
    /// The right code: the wrong ones since the last right one, and the last away session.
    Right { wrong: u32, last: Last },
}

impl Answer {
    /// The message on `ctl`.
    pub fn message(&self) -> String {
        match self {
            Answer::Wrong(_) => json::object(&[("y", "code".into()), ("ok", false.into())]),
            Answer::Right { wrong, last } => json::object(&[
                ("y", "code".into()),
                ("ok", true.into()),
                ("wrong", (*wrong).into()),
                ("at", last.at.into()),
                ("s", last.s.into()),
                ("ctl", last.ctl.into()),
            ]),
        }
    }
}

/// Why a chain ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainWhy {
    /// The phone's `bye`.
    Bye,
    /// Its link fell silent, and no pass lived.
    Silent,
    /// A new start replaced it, and no pass lived.
    Replaced,
    /// One of the other events that void the pass.
    Void(Void),
    /// The pass's 90 s ran out.
    Late,
    /// The next session read as home.
    Home,
    /// "Still there?" ran out.
    Idle,
    /// The switch was unticked.
    Off(By),
    /// The core's orderly end.
    Stop,
    /// A wrong pass.
    WrongPass,
    /// The next session showed a code in place of a pass.
    Code,
    /// A new code was made.
    NewCode,
    /// Lock the PC after away control was ticked, and the mark couldn't be saved with it.
    Unsaved,
}

impl ChainWhy {
    /// Its word in the log, as the plan's line for the lock at the end has them.
    pub fn word(self) -> &'static str {
        match self {
            ChainWhy::Bye => "bye",
            ChainWhy::Silent => "silent",
            ChainWhy::Replaced | ChainWhy::Code => "replaced",
            ChainWhy::Late => "late",
            ChainWhy::Home => "home",
            ChainWhy::Idle => "idle",
            ChainWhy::Off(By::Stop) | ChainWhy::Stop => "stop",
            ChainWhy::Void(_) | ChainWhy::Off(_) | ChainWhy::WrongPass | ChainWhy::NewCode | ChainWhy::Unsaved => "void",
        }
    }
}

/// A chain at its end: why, whether it had control, its bytes, its sessions and the last of them,
/// when it began (unix seconds) and how long it ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainEnd {
    pub why: ChainWhy,
    pub ctl: bool,
    pub bytes: u64,
    pub sessions: u32,
    /// Part I: its last session, for the log's `away_session`.
    pub session: u64,
    pub began: u64,
    pub ran_s: u64,
}

/// What happened, as the machine takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The tick stands, with a new code: the code window said it was shown.
    On { until: Until },
    /// The switch was unticked.
    Off { by: By },
    /// A session read as away: it waits for its code or its pass.
    Began { session: u64 },
    /// A session read as home.
    Home { session: u64 },
    /// The page sent a code; `kept` is the code file's, None if it is missing or unreadable.
    Code { session: u64, sent: SentCode, kept: Option<AwayCode> },
    /// The page sent a pass.
    Pass { session: u64, sent: SentPass },
    /// The away file was written and flushed, or not: the oldest save on its way.
    Saved { ok: bool },
    /// A real touch on the phone.
    Touch { session: u64 },
    /// A grant was given in this session.
    Control { session: u64 },
    /// Bytes at the PC's sockets, both ways.
    Data { bytes: u64 },
    /// An event that voids the pass and leaves the session as it is.
    Void(Void),
    /// A session's link went.
    Ended { session: u64, gone: Gone },
    /// Nothing happened: the time.
    Tick,
    /// Part F (rule 12): grant `g` of `session` is to be given. The lock is owed from now: the mark
    /// is written and flushed, and the grant hears `LockOwed` after its save. With Lock the PC after
    /// away control unticked no mark is written, and the grant hears it at once.
    OweLock { session: u64, g: u64 },
    /// Lock the PC after away control was ticked (`on`) or unticked, `by` what: `ask`, `menu` or
    /// `pairing`, for the log.
    EndLock { on: bool, by: &'static str },
    /// Part F: the lock owed was paid: the core read the PC locked, or nobody is signed in. The mark
    /// is cleared.
    LockPaid,
}

/// What the machine says to do, in its order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Write and flush the away file with this, then say `Event::Saved`.
    Save(Record),
    /// Delete the code file.
    ForgetCode,
    /// Send this answer to the session.
    Answer { session: u64, answer: Answer },
    /// The session gets its picture: start the video, say `ToLink::CodeOk`, a new `hello`.
    Open { session: u64, by: Opened },
    /// Send this pass to the session.
    SendPass { session: u64, pass: Pass },
    /// End the session with this `bye`.
    End { session: u64, bye: Bye },
    /// A chain ended.
    ChainEnded(ChainEnd),
    /// The switch is unticked now.
    Off(By),
    /// Part F: what came of grant `g`'s mark.
    LockOwed { g: u64, owed: Owed },
    /// Lock the PC after away control was changed `by` what, or tried: `on` is the tick as it stands
    /// now, `saved` whether the away file took the change.
    EndLockSet { on: bool, by: &'static str, saved: bool },
}

/// What came of the mark of the lock owed, for a grant that waits for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owed {
    /// Written and flushed: the grant goes on.
    Saved,
    /// It couldn't be written: the ask is refused.
    Failed,
    /// Lock the PC after away control is unticked: none was written, and the grant goes on.
    Off,
}

/// The away session that waits for its code or pass, and since when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Waiting {
    session: u64,
    since: u64,
}

/// A chain: a first session with its right code, and the sessions that follow it by a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Chain {
    /// Its session now; None between two sessions.
    live: Option<u64>,
    began_ms: u64,
    began_unix: u64,
    sessions: u32,
    /// Its last session: the one that runs, or the one that went last.
    last: u64,
    /// The last touch that fed "Still there?", or the chain's start.
    touched: u64,
    /// It had control.
    ctl: bool,
    bytes: u64,
    /// Between two sessions: when the old link fell silent or was replaced.
    gap: Option<u64>,
    /// The pass was voided while a session ran: the chain ends with that session.
    closing: bool,
}

/// What a save on its way holds until it is said done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    /// A wrong try's answer, and whether it reached a limit.
    Wrong { session: u64, tried: Tried, limit: bool },
    /// A right code's opening, with the wrong ones it clears.
    Right { session: u64, wrong: u32 },
    /// Grant `g`'s mark, and whether the mark stood before it.
    Owe { g: u64, was: bool },
    /// Lock the PC after away control, to be `on` or not, changed `by` what.
    EndLock { on: bool, by: &'static str },
    /// Nothing waits.
    Plain,
}

/// The rules of away, as one machine.
pub struct Away {
    record: Record,
    timing: Timing,
    draw: Draw,
    waiting: Option<Waiting>,
    chain: Option<Chain>,
    /// The one pass that lives.
    pass: Option<Pass>,
    /// The last pass died because its 90 s ran out, for the log's word.
    pass_late: bool,
    /// When the last try was taken.
    last_try: Option<u64>,
    saves: VecDeque<After>,
    /// Part G: a chain ended and its three values are not in a save yet. Each event that ends one
    /// writes them once, with whatever else it saves.
    last_unsaved: bool,
    /// The development build's `pass late`: the chain's pass is out of its 90 s now.
    #[cfg(feature = "dev")]
    late_now: bool,
}

impl Away {
    /// The machine at the core's start: the away file as read, no session, no chain, no pass.
    pub fn new(record: Record, draw: Draw) -> Away {
        Away {
            record,
            timing: Timing::REAL,
            draw,
            waiting: None,
            chain: None,
            pass: None,
            pass_late: false,
            last_try: None,
            saves: VecDeque::new(),
            last_unsaved: false,
            #[cfg(feature = "dev")]
            late_now: false,
        }
    }

    /// Other clocks for "Still there?" and the pass.
    pub fn set_timing(&mut self, timing: Timing) {
        self.timing = timing;
    }

    /// The development build's `pass late`: the 90 s of the chain's pass are over now. The chain
    /// then ends as at its 90 s once its session has gone, and the next pass is wrong as late. With
    /// no chain it does nothing.
    #[cfg(feature = "dev")]
    pub fn pass_late(&mut self) {
        if self.chain.is_some() {
            self.late_now = true;
        }
    }

    /// How long a pass is good after the chain's last session went.
    fn pass_ms(&self) -> u64 {
        #[cfg(feature = "dev")]
        if self.late_now {
            return 0;
        }
        self.timing.pass_ms
    }

    /// The away file's values as the machine keeps them.
    pub fn record(&self) -> Record {
        self.record
    }

    /// The switch is ticked.
    pub fn is_on(&self) -> bool {
        self.record.on
    }

    /// Part G: the machine needs the clock: the switch is ticked (its end time), a session waits
    /// (its 2 minutes), or a chain lives ("Still there?" and the pass's 90 s).
    pub fn ticking(&self) -> bool {
        self.record.on || self.waiting.is_some() || self.chain.is_some()
    }

    /// Part G: when, in ms on the machine's clock, `on` next needs to hear the clock (`Tick`): a
    /// limit read from the file at once; an end time each second, as unix seconds are known only
    /// whole, so it ends at most a second late; the 2 minutes, "Still there?" and the pass's 90 s
    /// exactly. None while nothing waits on the clock.
    pub fn next_due(&self, now: Now) -> Option<u64> {
        let mut due: Option<u64> = None;
        let mut at = |ms: u64| due = Some(due.map_or(ms, |due| due.min(ms)));
        if self.record.on {
            if self.record.row >= ROW_LIMIT || self.record.all >= ALL_LIMIT || (self.record.until != 0 && now.unix >= self.record.until) {
                at(now.ms);
            } else if self.record.until != 0 {
                at(now.ms.saturating_add(1_000));
            }
        }
        if let Some(waiting) = self.waiting {
            at(waiting.since.saturating_add(CODE_WAIT_MS));
        }
        if let Some(chain) = self.chain {
            at(chain.touched.saturating_add(self.timing.idle_ms()));
            if let Some(from) = chain.gap {
                at(from.saturating_add(self.pass_ms()));
            }
        }
        due
    }

    /// `session` waits for its code or its pass: nothing of the PC is told to it.
    pub fn waits(&self, session: u64) -> bool {
        self.waiting.is_some_and(|waiting| waiting.session == session)
    }

    /// `session` is the chain's, after its right code or good pass.
    pub fn in_chain(&self, session: u64) -> bool {
        self.chain.is_some_and(|chain| chain.live == Some(session))
    }

    /// A pass lives.
    pub fn pass_lives(&self) -> bool {
        self.pass.is_some()
    }

    /// The chain's bytes, if a chain lives.
    pub fn chain_bytes(&self) -> Option<u64> {
        self.chain.map(|chain| chain.bytes)
    }

    /// Part F: the lock is owed and no chain lives, so it is to be paid now: the mark read at the
    /// start, or one whose lock didn't take. While a chain lives it waits for the chain's end.
    pub fn lock_due(&self) -> bool {
        self.record.owed && self.chain.is_none()
    }

    /// Whether a code or pass from `session` would be taken now: the switch ticked, the session
    /// waiting, no save on its way, and 2 s since the last try. The core may ask this before it
    /// reads the code file.
    pub fn takes_a_try(&self, session: u64, now: Now) -> bool {
        self.record.on
            && self.waits(session)
            && self.saves.is_empty()
            && self.last_try.is_none_or(|last| now.ms >= last.saturating_add(TRY_GAP_MS))
    }

    /// What to do for one event at `now`. The clocks are read first, whatever the event.
    pub fn on(&mut self, event: Event, now: Now) -> Vec<Action> {
        let mut out = Vec::new();
        self.clocks(now, &mut out);
        match event {
            Event::On { until } => self.tick_on(until, now, &mut out),
            Event::Off { by } => {
                if self.record.on || self.waiting.is_some() || self.chain.is_some() {
                    self.switch_off(by, true, now, &mut out);
                }
            }
            Event::Began { session } => self.began(session, now, &mut out),
            Event::Home { session } => {
                if self.waits(session) {
                    self.waiting = None;
                }
                self.end_chain(ChainWhy::Home, now, &mut out);
            }
            Event::Code { session, sent, kept } => self.code(session, &sent, kept.as_ref(), now, &mut out),
            Event::Pass { session, sent } => self.pass_try(session, &sent, now, &mut out),
            Event::Saved { ok } => self.saved(ok, now, &mut out),
            Event::Touch { session } => {
                if let Some(chain) = self.chain.as_mut() {
                    if chain.live == Some(session) && now.ms >= chain.touched.saturating_add(TOUCH_GAP_MS) {
                        chain.touched = now.ms;
                    }
                }
            }
            Event::Control { session } => {
                if let Some(chain) = self.chain.as_mut() {
                    if chain.live == Some(session) {
                        chain.ctl = true;
                    }
                }
            }
            Event::Data { bytes } => {
                if let Some(chain) = self.chain.as_mut() {
                    chain.bytes = chain.bytes.saturating_add(bytes);
                }
            }
            Event::Void(void) => {
                self.void_pass();
                match self.chain.map(|chain| chain.live.is_some()) {
                    // The chain ends with the session that runs: no pass can carry it on.
                    Some(true) => {
                        if let Some(chain) = self.chain.as_mut() {
                            chain.closing = true;
                        }
                    }
                    Some(false) => self.end_chain(ChainWhy::Void(void), now, &mut out),
                    None => {}
                }
            }
            Event::Ended { session, gone } => self.ended(session, gone, now, &mut out),
            Event::Tick => {}
            // Unticked: no mark, no save. One that stands already stays, and is paid.
            Event::OweLock { g, .. } if self.record.no_lock => out.push(Action::LockOwed { g, owed: Owed::Off }),
            Event::EndLock { on, by } => self.end_lock(on, by, &mut out),
            Event::OweLock { g, .. } => {
                let was = self.record.owed;
                self.record.owed = true;
                self.save(After::Owe { g, was }, &mut out);
            }
            // A chain that lives keeps the mark: its own end pays.
            Event::LockPaid => {
                if self.record.owed && self.chain.is_none() {
                    self.record.owed = false;
                    self.save(After::Plain, &mut out);
                }
            }
        }
        // Part G: a chain that ended here is written, once, if nothing above saved after it.
        if self.last_unsaved {
            self.save(After::Plain, &mut out);
        }
        out
    }

    /// The clocks: a limit read from the file or the end time unticks; a session that waited 2
    /// minutes ends; a chain with no touch for "Still there?" ends; a pass's 90 s run out.
    fn clocks(&mut self, now: Now, out: &mut Vec<Action>) {
        if self.record.on {
            if self.record.row >= ROW_LIMIT || self.record.all >= ALL_LIMIT {
                self.switch_off(By::Limit, true, now, out);
            } else if self.record.until != 0 && now.unix >= self.record.until {
                self.switch_off(By::EndTime, true, now, out);
            }
        }
        if let Some(waiting) = self.waiting {
            if now.ms >= waiting.since.saturating_add(CODE_WAIT_MS) {
                self.waiting = None;
                out.push(Action::End { session: waiting.session, bye: Bye::Idle });
            }
        }
        if let Some(chain) = self.chain {
            if now.ms >= chain.touched.saturating_add(self.timing.idle_ms()) {
                if let Some(live) = chain.live {
                    out.push(Action::End { session: live, bye: Bye::Idle });
                }
                self.end_chain(ChainWhy::Idle, now, out);
            } else if chain.gap.is_some_and(|from| now.ms >= from.saturating_add(self.pass_ms())) {
                self.end_chain(ChainWhy::Late, now, out);
                self.pass_late = true;
            }
        }
    }

    /// The tick stands with a new code: both counts start again.
    fn tick_on(&mut self, until: Until, now: Now, out: &mut Vec<Action>) {
        // Nothing runs on the old code: the tray asks only while unticked, so this is a guard.
        if let Some(waiting) = self.waiting.take() {
            out.push(Action::End { session: waiting.session, bye: Bye::AwayOff });
        }
        if let Some(live) = self.chain.and_then(|chain| chain.live) {
            out.push(Action::End { session: live, bye: Bye::AwayOff });
        }
        self.end_chain(ChainWhy::NewCode, now, out);
        self.void_pass();
        self.record.on = true;
        self.record.until = until.end(now.unix);
        self.record.row = 0;
        self.record.all = 0;
        self.save(After::Plain, out);
    }

    /// The switch goes off: the session that waits and the chain's end, the pass goes, and with
    /// `save` the code file goes and the file is written.
    fn switch_off(&mut self, by: By, save: bool, now: Now, out: &mut Vec<Action>) {
        self.record.on = false;
        self.record.until = 0;
        if let Some(waiting) = self.waiting.take() {
            out.push(Action::End { session: waiting.session, bye: Bye::AwayOff });
        }
        if let Some(live) = self.chain.and_then(|chain| chain.live) {
            out.push(Action::End { session: live, bye: Bye::AwayOff });
        }
        self.end_chain(ChainWhy::Off(by), now, out);
        self.void_pass();
        if save {
            out.push(Action::ForgetCode);
            self.save(After::Plain, out);
        }
        out.push(Action::Off(by));
    }

    /// A session read as away. While unticked it is ended at once. A chain's session still running
    /// is taken as replaced by it.
    fn began(&mut self, session: u64, now: Now, out: &mut Vec<Action>) {
        if !self.record.on {
            out.push(Action::End { session, bye: Bye::AwayOff });
            return;
        }
        if self.in_chain(session) {
            return;
        }
        if let Some(old) = self.chain.and_then(|chain| chain.live) {
            self.ended(old, Gone::Replaced, now, out);
        }
        self.waiting = Some(Waiting { session, since: now.ms });
    }

    /// A session's link went. The chain's: with a pass living, the 90 s begin; with none, the
    /// chain ends.
    fn ended(&mut self, session: u64, gone: Gone, now: Now, out: &mut Vec<Action>) {
        if self.waits(session) {
            self.waiting = None;
        }
        let Some(chain) = self.chain else {
            return;
        };
        if chain.live != Some(session) {
            return;
        }
        let from = match gone {
            Gone::Silent { since } => Some(since.min(now.ms)),
            Gone::Replaced => Some(now.ms),
            Gone::Void(_) => None,
        };
        match from {
            Some(from) if self.pass.is_some() && !chain.closing => {
                if let Some(chain) = self.chain.as_mut() {
                    chain.live = None;
                    chain.gap = Some(from);
                }
            }
            _ => {
                let why = match gone {
                    Gone::Silent { .. } => ChainWhy::Silent,
                    Gone::Replaced => ChainWhy::Replaced,
                    Gone::Void(Void::Bye) => ChainWhy::Bye,
                    Gone::Void(Void::Quit) => ChainWhy::Stop,
                    Gone::Void(void) => ChainWhy::Void(void),
                };
                self.end_chain(why, now, out);
            }
        }
    }

    /// A code from the page. A chain waiting for a pass ends: this start showed none.
    fn code(&mut self, session: u64, sent: &SentCode, kept: Option<&AwayCode>, now: Now, out: &mut Vec<Action>) {
        if !self.takes_a_try(session, now) {
            return;
        }
        self.last_try = Some(now.ms);
        self.end_chain(ChainWhy::Code, now, out);
        // No code file, or one that can't be read: every code is wrong.
        let right = kept.is_some_and(|kept| kept.matches(sent));
        if right {
            let wrong = self.record.row;
            if wrong > 0 {
                self.record.row = 0;
                self.save(After::Right { session, wrong }, out);
            } else {
                self.open_by_code(session, 0, now, out);
            }
        } else {
            self.count_wrong(session, Tried::Code, out);
        }
    }

    /// A pass from the page, in place of the code. Good only once, only the one that lives, and
    /// only inside its 90 s after the chain's last session went.
    fn pass_try(&mut self, session: u64, sent: &SentPass, now: Now, out: &mut Vec<Action>) {
        if !self.takes_a_try(session, now) {
            return;
        }
        self.last_try = Some(now.ms);
        let pass_ms = self.pass_ms();
        let open = self.chain.is_some_and(|chain| {
            chain.live.is_none() && chain.gap.is_some_and(|from| now.ms < from.saturating_add(pass_ms))
        });
        let wrong = match &self.pass {
            Some(pass) => (!(pass.matches(sent) && open)).then_some(PassWhy::Wrong),
            None if self.pass_late => Some(PassWhy::Late),
            None => Some(PassWhy::None),
        };
        match wrong {
            None => {
                // Used: it is good once.
                self.pass = None;
                self.waiting = None;
                if let Some(chain) = self.chain.as_mut() {
                    chain.live = Some(session);
                    chain.gap = None;
                    chain.sessions = chain.sessions.saturating_add(1);
                    chain.last = session;
                }
                out.push(Action::Open { session, by: Opened::Pass });
                self.give_pass(session, out);
            }
            Some(why) => {
                let ends = if why == PassWhy::Late { ChainWhy::Late } else { ChainWhy::WrongPass };
                self.end_chain(ends, now, out);
                self.void_pass();
                self.count_wrong(session, Tried::Pass(why), out);
            }
        }
    }

    /// A wrong code or pass: both counts grow and are handed out to be saved; the answer waits
    /// for the save. At a limit the code goes at once and the save says unticked.
    fn count_wrong(&mut self, session: u64, tried: Tried, out: &mut Vec<Action>) {
        self.record.row = self.record.row.saturating_add(1);
        self.record.all = self.record.all.saturating_add(1);
        let limit = self.record.row >= ROW_LIMIT || self.record.all >= ALL_LIMIT;
        if limit {
            self.record.on = false;
            self.record.until = 0;
            out.push(Action::ForgetCode);
        }
        self.save(After::Wrong { session, tried, limit }, out);
    }

    /// Lock the PC after away control, ticked or unticked. A tick stands at once, and while a chain
    /// lives its mark goes into the same save; if that fails the chain ends. An untick
    /// stands only once it is saved, so no grant is left without a mark by a write that failed. The
    /// tick as it is already is no change.
    fn end_lock(&mut self, on: bool, by: &'static str, out: &mut Vec<Action>) {
        // The newest change on its way, or the tick as it stands.
        let newest = self.saves.iter().rev().find_map(|after| match after {
            After::EndLock { on, .. } => Some(*on),
            _ => None,
        });
        if newest.unwrap_or(!self.record.no_lock) == on {
            return;
        }
        if on {
            self.record.no_lock = false;
            self.record.owed |= self.chain.is_some();
        }
        out.push(Action::Save(Record { no_lock: !on, ..self.record }));
        self.saves.push_back(After::EndLock { on, by });
        self.last_unsaved = false;
    }

    /// The oldest save on its way is done, or failed.
    fn saved(&mut self, ok: bool, now: Now, out: &mut Vec<Action>) {
        let Some(after) = self.saves.pop_front() else {
            return;
        };
        if ok {
            match after {
                After::Wrong { session, tried, limit } => {
                    if self.waits(session) {
                        out.push(Action::Answer { session, answer: Answer::Wrong(tried) });
                    }
                    if limit {
                        self.switch_off(By::Limit, false, now, out);
                    }
                }
                After::Right { session, wrong } => self.open_by_code(session, wrong, now, out),
                After::Owe { g, .. } => out.push(Action::LockOwed { g, owed: Owed::Saved }),
                After::EndLock { on, by } => {
                    // The untick stands from here, unless a newer tick is on its way already.
                    self.record.no_lock = !on && !self.saves.iter().any(|after| matches!(after, After::EndLock { on: true, .. }));
                    out.push(Action::EndLockSet { on: !self.record.no_lock, by, saved: true });
                }
                After::Plain => {}
            }
        } else {
            match after {
                // Rule 12: the ask is refused, and the mark is as it was. Nothing was counted, so
                // the switch stays.
                After::Owe { g, was } => {
                    self.record.owed = was;
                    out.push(Action::LockOwed { g, owed: Owed::Failed });
                }
                // The safe side both ways: a tick stands in memory, with the mark of the chain that
                // lives, and an untick never stood. Nothing was counted, so the switch stays. But
                // the file has no mark then, and a crash would pay nothing: control doesn't go on
                // without one, so the chain ends here, and its end pays from memory.
                After::EndLock { on, by } => {
                    out.push(Action::EndLockSet { on: !self.record.no_lock, by, saved: false });
                    if on {
                        if let Some(live) = self.chain.and_then(|chain| chain.live) {
                            out.push(Action::End { session: live, bye: Bye::Unsaved });
                        }
                        self.end_chain(ChainWhy::Unsaved, now, out);
                    }
                }
                // A write that failed while already unticked: nothing more to take away.
                After::Plain if !self.record.on => {}
                // Unanswered: the switch goes off and the session ends.
                _ => self.switch_off(By::Save, true, now, out),
            }
        }
    }

    /// The right code: a new chain begins with this session, which gets its answer, its picture
    /// and a pass.
    fn open_by_code(&mut self, session: u64, wrong: u32, now: Now, out: &mut Vec<Action>) {
        if !self.waits(session) {
            return;
        }
        self.waiting = None;
        self.end_chain(ChainWhy::Code, now, out);
        self.chain = Some(Chain {
            live: Some(session),
            began_ms: now.ms,
            began_unix: now.unix,
            sessions: 1,
            last: session,
            touched: now.ms,
            ctl: false,
            bytes: 0,
            gap: None,
            closing: false,
        });
        out.push(Action::Answer { session, answer: Answer::Right { wrong, last: self.record.last } });
        out.push(Action::Open { session, by: Opened::Code });
        self.give_pass(session, out);
    }

    /// A new pass for `session`, the one that lives from now. A draw that fails gives none: the
    /// next session then needs the code.
    fn give_pass(&mut self, session: u64, out: &mut Vec<Action>) {
        let mut bytes = [0u8; PASS_BYTES];
        if (self.draw)(&mut bytes) {
            let pass = Pass::of(&bytes);
            self.pass = Some(pass.clone());
            self.pass_late = false;
            out.push(Action::SendPass { session, pass });
        }
        crypto::wipe(&mut bytes);
    }

    /// The chain ends, if one lives, and its pass with it.
    fn end_chain(&mut self, why: ChainWhy, now: Now, out: &mut Vec<Action>) {
        let Some(chain) = self.chain.take() else {
            return;
        };
        self.void_pass();
        let ran_s = now.ms.saturating_sub(chain.began_ms) / 1000;
        out.push(Action::ChainEnded(ChainEnd {
            why,
            ctl: chain.ctl,
            bytes: chain.bytes,
            sessions: chain.sessions,
            session: chain.last,
            began: chain.began_unix,
            ran_s,
        }));
        // Part G: the last away session, for the next right code and the tray.
        self.record.last = Last { at: chain.began_unix, s: ran_s, ctl: chain.ctl };
        self.last_unsaved = true;
        #[cfg(feature = "dev")]
        {
            self.late_now = false;
        }
    }

    /// The pass goes, if one lives.
    fn void_pass(&mut self) {
        self.pass = None;
        self.pass_late = false;
    }

    /// Hands out the record to be written, and keeps what waits for it.
    fn save(&mut self, after: After, out: &mut Vec<Action>) {
        out.push(Action::Save(self.record));
        self.saves.push_back(after);
        self.last_unsaved = false;
    }
}

impl fmt::Debug for Away {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Away")
            .field("record", &self.record)
            .field("timing", &self.timing)
            .field("waiting", &self.waiting)
            .field("chain", &self.chain)
            .field("pass_lives", &self.pass.is_some())
            .field("pass_late", &self.pass_late)
            .field("last_try", &self.last_try)
            .field("saves", &self.saves)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RIGHT: &str = "482913";
    const WRONG: &str = "000000";
    /// A pass the made-up draw never makes: its bytes are never all zero.
    const OTHER_PASS: &str = "AAAAAAAAAAAAAAAAAAAAAA";
    const BASE_MS: u64 = 1_000_000;
    const BASE_UNIX: u64 = 1_800_000_000;

    /// A draw that fills each call with 1, then 2, and so on: each pass differs.
    fn counting() -> Draw {
        let mut n = 0u8;
        Box::new(move |out: &mut [u8]| {
            n = n.wrapping_add(1);
            out.fill(n);
            true
        })
    }

    fn kept() -> AwayCode {
        AwayCode::read(RIGHT.as_bytes()).expect("six digits")
    }

    fn sent(text: &str) -> SentCode {
        SentCode::read(text).expect("six digits")
    }

    fn ticked() -> Record {
        Record { on: true, ..Record::default() }
    }

    /// The machine with its own clock.
    struct Rig {
        away: Away,
        now: Now,
    }

    impl Rig {
        fn new() -> Rig {
            Rig::with(ticked())
        }

        fn with(record: Record) -> Rig {
            Rig { away: Away::new(record, counting()), now: Now { ms: BASE_MS, unix: BASE_UNIX } }
        }

        fn at(&mut self, event: Event) -> Vec<Action> {
            self.away.on(event, self.now)
        }

        fn later(&mut self, ms: u64) {
            self.now.ms += ms;
            self.now.unix = BASE_UNIX + (self.now.ms - BASE_MS) / 1000;
        }

        fn tick(&mut self) -> Vec<Action> {
            self.at(Event::Tick)
        }

        fn began(&mut self, session: u64) -> Vec<Action> {
            self.at(Event::Began { session })
        }

        /// A code, 2 s after the last try.
        fn code(&mut self, session: u64, text: &str) -> Vec<Action> {
            self.later(TRY_GAP_MS);
            self.at(Event::Code { session, sent: sent(text), kept: Some(kept()) })
        }

        /// A pass, 2 s after the last try.
        fn pass(&mut self, session: u64, text: &str) -> Vec<Action> {
            self.later(TRY_GAP_MS);
            self.at(Event::Pass { session, sent: SentPass::read(text).expect("22 letters") })
        }

        fn saved(&mut self) -> Vec<Action> {
            self.at(Event::Saved { ok: true })
        }

        /// A wrong code, and its save.
        fn wrong(&mut self, session: u64) -> Vec<Action> {
            let mut out = self.code(session, WRONG);
            out.extend(self.saved());
            out
        }

        /// The right code, and its save if it had one.
        fn right(&mut self, session: u64) -> Vec<Action> {
            let mut out = self.code(session, RIGHT);
            if out.iter().any(|action| matches!(action, Action::Save(_))) {
                out.extend(self.saved());
            }
            out
        }

        /// A new away session opened by the right code: the pass it got.
        fn opened(&mut self, session: u64) -> String {
            self.began(session);
            let out = self.right(session);
            pass_in(&out).expect("a pass")
        }

        /// A new start replaces `old` with `new`, which waits.
        fn replaced(&mut self, old: u64, new: u64) {
            self.at(Event::Ended { session: old, gone: Gone::Replaced });
            self.began(new);
        }
    }

    fn pass_in(actions: &[Action]) -> Option<String> {
        actions.iter().find_map(|action| match action {
            Action::SendPass { pass, .. } => Some(pass.text().to_owned()),
            _ => None,
        })
    }

    fn chain_why(actions: &[Action]) -> Option<ChainWhy> {
        actions.iter().find_map(|action| match action {
            Action::ChainEnded(end) => Some(end.why),
            _ => None,
        })
    }

    fn opens(actions: &[Action]) -> bool {
        actions.iter().any(|action| matches!(action, Action::Open { .. }))
    }

    fn wrong_answer(session: u64, tried: Tried) -> Action {
        Action::Answer { session, answer: Answer::Wrong(tried) }
    }

    fn counted(row: u32, all: u32) -> Action {
        Action::Save(Record { on: true, row, all, ..Record::default() })
    }

    #[test]
    fn six_digits_with_no_bias_and_leading_zeros_kept() {
        let digits = |number: u32| AwayCode::from_draw(number.to_be_bytes()).map(|code| *code.digits());
        assert_eq!(digits(0), Some(*b"000000"));
        assert_eq!(digits(42), Some(*b"000042"));
        assert_eq!(digits(1_000_007), Some(*b"000007"));
        assert_eq!(digits(482_913), Some(*b"482913"));
        assert_eq!(digits(4_293_999_999), Some(*b"999999"));
        // From here to 2^32 - 1 the codes 0 to 967,295 would come once more than the rest.
        assert_eq!(digits(4_294_000_000), None);
        assert_eq!(digits(u32::MAX), None);
        assert_eq!(DRAW_BELOW % 1_000_000, 0);
        assert!(DRAW_BELOW <= 1u64 << 32 && DRAW_BELOW + 1_000_000 > 1u64 << 32);
        // A draw thrown away is drawn again.
        let mut draws = [u32::MAX, 4_294_000_000, 7].into_iter();
        let code = AwayCode::make(&mut |out: &mut [u8]| {
            out.copy_from_slice(&draws.next().expect("a draw").to_be_bytes());
            true
        });
        assert_eq!(code.map(|code| *code.digits()), Some(*b"000007"));
        // A draw that fails, or one that gives only high numbers, makes no code.
        assert!(AwayCode::make(&mut |_: &mut [u8]| false).is_none());
        assert!(
            AwayCode::make(&mut |out: &mut [u8]| {
                out.fill(0xff);
                true
            })
            .is_none()
        );
    }

    #[test]
    fn the_compare_reads_all_six() {
        let kept = kept();
        assert!(kept.matches(&sent(RIGHT)));
        for place in 0..6 {
            let mut other = *b"482913";
            other[place] = if other[place] == b'9' { b'0' } else { other[place] + 1 };
            let text = std::str::from_utf8(&other).expect("digits");
            assert!(!kept.matches(&sent(text)), "the digit at {place}");
        }
        for text in ["", "48291", "4829130", "48291a", " 82913", "48291\u{0}"] {
            assert!(SentCode::read(text).is_none(), "{text:?}");
        }
        assert!(AwayCode::read(b"48291").is_none());
        assert!(AwayCode::read(b"48291x").is_none());
    }

    #[test]
    fn the_tenth_wrong_in_a_row_unticks() {
        let mut rig = Rig::new();
        rig.began(1);
        for n in 1..10 {
            let out = rig.wrong(1);
            assert_eq!(out.last(), Some(&wrong_answer(1, Tried::Code)), "{n}");
            assert!(rig.away.is_on(), "{n}");
        }
        let out = rig.code(1, WRONG);
        assert_eq!(out, [Action::ForgetCode, Action::Save(Record { row: 10, all: 10, ..Record::default() })]);
        assert!(!rig.away.is_on());
        assert_eq!(
            rig.saved(),
            [wrong_answer(1, Tried::Code), Action::End { session: 1, bye: Bye::AwayOff }, Action::Off(By::Limit)]
        );
        // Away is off: no try is taken, and a new away session is ended.
        assert!(rig.code(1, RIGHT).is_empty());
        assert_eq!(rig.began(2), [Action::End { session: 2, bye: Bye::AwayOff }]);
    }

    #[test]
    fn nine_wrong_a_right_and_nine_more_reach_thirty_in_all() {
        let mut rig = Rig::new();
        for round in 1..=3u32 {
            let session = u64::from(round);
            rig.began(session);
            for _ in 0..9 {
                rig.wrong(session);
            }
            let out = rig.right(session);
            assert!(out.contains(&Action::Open { session, by: Opened::Code }), "{round}");
            assert_eq!((rig.away.record().row, rig.away.record().all), (0, 9 * round));
            rig.at(Event::Ended { session, gone: Gone::Void(Void::Bye) });
            // Part G: the chain's end writes the last away session.
            rig.saved();
        }
        rig.began(4);
        rig.wrong(4);
        rig.wrong(4);
        assert!(rig.away.is_on());
        let out = rig.code(4, WRONG);
        assert_eq!(out.first(), Some(&Action::ForgetCode));
        assert_eq!(rig.away.record(), Record { row: 3, all: 30, last: rig.away.record().last, ..Record::default() });
        assert_eq!(rig.saved().last(), Some(&Action::Off(By::Limit)));
    }

    #[test]
    fn a_right_code_clears_the_row_and_never_the_all() {
        let last = Last { at: BASE_UNIX - 3_600, s: 300, ctl: true };
        let mut rig = Rig::with(Record { on: true, all: 5, last, ..Record::default() });
        rig.began(1);
        for _ in 0..3 {
            rig.wrong(1);
        }
        assert_eq!(rig.code(1, RIGHT), [Action::Save(Record { on: true, row: 0, all: 8, last, ..Record::default() })]);
        let out = rig.saved();
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], Action::Answer { session: 1, answer: Answer::Right { wrong: 3, last } });
        assert_eq!(out[1], Action::Open { session: 1, by: Opened::Code });
        assert!(matches!(out[2], Action::SendPass { session: 1, .. }));
        assert_eq!((rig.away.record().row, rig.away.record().all), (0, 8));
        // With no wrong one since the last right one, nothing is written: the answer comes at once.
        // Part G: it tells the chain that just ended, written at its end.
        rig.at(Event::Ended { session: 1, gone: Gone::Void(Void::Bye) });
        rig.saved();
        let last = rig.away.record().last;
        assert_eq!(last, Last { at: BASE_UNIX + 8, s: 0, ctl: false });
        rig.began(2);
        let out = rig.code(2, RIGHT);
        assert_eq!(out[0], Action::Answer { session: 2, answer: Answer::Right { wrong: 0, last } });
        assert!(!out.iter().any(|action| matches!(action, Action::Save(_))));
    }

    #[test]
    fn a_new_code_clears_both() {
        let mut rig = Rig::with(Record { on: false, row: 4, all: 17, ..Record::default() });
        let out = rig.at(Event::On { until: Until::Week });
        assert_eq!(out, [Action::Save(Record { on: true, until: BASE_UNIX + WEEK_S, ..Record::default() })]);
        assert!(rig.away.is_on());
    }

    #[test]
    fn the_count_is_saved_before_the_answer() {
        let mut rig = Rig::new();
        rig.began(1);
        assert_eq!(rig.code(1, WRONG), [counted(1, 1)]);
        assert_eq!(rig.saved(), [wrong_answer(1, Tried::Code)]);
        // A pass too, with none living.
        assert_eq!(rig.pass(1, OTHER_PASS), [counted(2, 2)]);
        assert_eq!(rig.saved(), [wrong_answer(1, Tried::Pass(PassWhy::None))]);
    }

    #[test]
    fn a_failed_save_unticks_and_ends() {
        let mut rig = Rig::new();
        rig.began(1);
        rig.code(1, WRONG);
        assert_eq!(
            rig.at(Event::Saved { ok: false }),
            [
                Action::End { session: 1, bye: Bye::AwayOff },
                Action::ForgetCode,
                Action::Save(Record { row: 1, all: 1, ..Record::default() }),
                Action::Off(By::Save),
            ]
        );
        assert!(!rig.away.is_on());
        // A right code whose save fails opens nothing and answers nothing.
        let mut rig = Rig::with(Record { on: true, row: 2, all: 2, ..Record::default() });
        rig.began(1);
        rig.code(1, RIGHT);
        let out = rig.at(Event::Saved { ok: false });
        assert!(!out.iter().any(|action| matches!(action, Action::Open { .. } | Action::Answer { .. } | Action::SendPass { .. })));
        assert_eq!(out.last(), Some(&Action::Off(By::Save)));
        // And the tick's own save.
        let mut rig = Rig::with(Record::default());
        rig.at(Event::On { until: Until::Day });
        assert_eq!(
            rig.at(Event::Saved { ok: false }),
            [Action::ForgetCode, Action::Save(Record::default()), Action::Off(By::Save)]
        );
        assert!(!rig.away.is_on());
    }

    #[test]
    fn the_answer_never_says_what_is_left() {
        let mut rig = Rig::new();
        rig.began(1);
        let first = rig.wrong(1);
        for _ in 0..7 {
            rig.wrong(1);
        }
        let ninth = rig.wrong(1);
        assert_eq!(first.last(), ninth.last());
        let wire = r#"{"y":"code","ok":false}"#;
        assert_eq!(Answer::Wrong(Tried::Code).message(), wire);
        for why in [PassWhy::None, PassWhy::Late, PassWhy::Wrong] {
            assert_eq!(Answer::Wrong(Tried::Pass(why)).message(), wire);
        }
        let right = Answer::Right { wrong: 3, last: Last { at: 1_799_990_000, s: 754, ctl: true } };
        assert_eq!(right.message(), r#"{"y":"code","ok":true,"wrong":3,"at":1799990000,"s":754,"ctl":true}"#);
        assert_eq!(
            Answer::Right { wrong: 0, last: Last::default() }.message(),
            r#"{"y":"code","ok":true,"wrong":0,"at":0,"s":0,"ctl":false}"#
        );
    }

    #[test]
    fn a_try_inside_2_s_is_dropped_uncounted() {
        let mut rig = Rig::new();
        rig.began(1);
        rig.wrong(1);
        rig.later(TRY_GAP_MS - 1);
        assert!(!rig.away.takes_a_try(1, rig.now));
        assert!(rig.at(Event::Code { session: 1, sent: sent(RIGHT), kept: Some(kept()) }).is_empty());
        assert!(rig.at(Event::Pass { session: 1, sent: SentPass::read(OTHER_PASS).expect("22") }).is_empty());
        assert_eq!(rig.away.record().row, 1);
        rig.later(1);
        assert!(rig.away.takes_a_try(1, rig.now));
        assert_eq!(rig.at(Event::Code { session: 1, sent: sent(WRONG), kept: Some(kept()) }), [counted(2, 2)]);
        // While a count is being saved, no try is taken, however late.
        rig.later(60_000);
        assert!(!rig.away.takes_a_try(1, rig.now));
        assert!(rig.at(Event::Code { session: 1, sent: sent(RIGHT), kept: Some(kept()) }).is_empty());
        assert_eq!(rig.saved(), [wrong_answer(1, Tried::Code)]);
        // Nor from a session that does not wait for a code.
        assert!(rig.code(2, RIGHT).is_empty());
        assert_eq!(rig.away.record().row, 2);
    }

    #[test]
    fn a_pass_is_good_once() {
        let mut rig = Rig::new();
        let first = rig.opened(1);
        rig.replaced(1, 2);
        let out = rig.pass(2, &first);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], Action::Open { session: 2, by: Opened::Pass });
        let second = pass_in(&out).expect("a new pass");
        assert_ne!(second, first);
        rig.replaced(2, 3);
        let out = rig.pass(3, &first);
        assert!(!opens(&out));
        assert_eq!(chain_why(&out), Some(ChainWhy::WrongPass));
        assert!(!rig.away.pass_lives());
        assert_eq!(rig.saved(), [wrong_answer(3, Tried::Pass(PassWhy::Wrong))]);
        // The second pass died with the chain.
        rig.replaced(3, 4);
        assert!(!opens(&rig.pass(4, &second)));
        assert_eq!(rig.saved(), [wrong_answer(4, Tried::Pass(PassWhy::None))]);
    }

    #[test]
    fn a_pass_is_dead_after_90_s() {
        // By the clock, from the silence.
        let mut rig = Rig::new();
        let pass = rig.opened(1);
        rig.later(30_000);
        let quiet = rig.now.ms;
        rig.later(5_000);
        rig.at(Event::Ended { session: 1, gone: Gone::Silent { since: quiet } });
        rig.began(2);
        rig.now.ms = quiet + Timing::REAL.pass_ms - 1;
        assert_eq!(chain_why(&rig.tick()), None);
        assert!(rig.away.pass_lives());
        rig.now.ms += 1;
        assert_eq!(chain_why(&rig.tick()), Some(ChainWhy::Late));
        // Part G: its end writes the last away session; no try is taken before that save is done.
        rig.saved();
        assert!(!rig.away.pass_lives());
        assert!(!opens(&rig.pass(2, &pass)));
        assert_eq!(rig.saved(), [wrong_answer(2, Tried::Pass(PassWhy::Late))]);
        // And read at the try itself, 90 s after the start that replaced it.
        let mut rig = Rig::new();
        let pass = rig.opened(1);
        rig.replaced(1, 2);
        rig.later(Timing::REAL.pass_ms - TRY_GAP_MS);
        let out = rig.pass(2, &pass);
        assert!(!opens(&out));
        assert_eq!(chain_why(&out), Some(ChainWhy::Late));
    }

    #[test]
    fn each_listed_event_voids_the_pass() {
        type Row = (&'static str, fn(&mut Rig));
        let rows: [Row; 10] = [
            ("bye from the phone", |rig| {
                rig.at(Event::Ended { session: 1, gone: Gone::Void(Void::Bye) });
            }),
            ("Stop watching", |rig| {
                rig.at(Event::Ended { session: 1, gone: Gone::Void(Void::StopWatching) });
            }),
            ("the stop keys", |rig| {
                rig.at(Event::Void(Void::StopKeys));
            }),
            ("Allow control unticked", |rig| {
                rig.at(Event::Void(Void::ControlOff));
            }),
            ("Allow away from home unticked", |rig| {
                rig.at(Event::Off { by: By::Menu });
            }),
            ("a lock at the PC", |rig| {
                rig.at(Event::Void(Void::Locked));
            }),
            ("Lock PC", |rig| {
                rig.at(Event::Void(Void::LockPc));
            }),
            ("Still there? running out", |rig| {
                rig.later(Timing::REAL.idle_ms());
                rig.tick();
            }),
            ("a new pairing", |rig| {
                rig.at(Event::Off { by: By::Bond });
            }),
            ("a restart of the core", |rig| {
                rig.away = Away::new(rig.away.record(), counting());
            }),
        ];
        for (name, void) in rows {
            let mut rig = Rig::new();
            let pass = rig.opened(1);
            void(&mut rig);
            assert!(!rig.away.pass_lives(), "{name}");
            // The pass shown in the next session opens nothing.
            rig.replaced(1, 2);
            assert!(!opens(&rig.pass(2, &pass)), "{name}");
        }
        // The same events between two sessions end the chain at once.
        for void in [Void::StopKeys, Void::ControlOff, Void::Locked, Void::LockPc] {
            let mut rig = Rig::new();
            let pass = rig.opened(1);
            rig.replaced(1, 2);
            assert_eq!(chain_why(&rig.at(Event::Void(void))), Some(ChainWhy::Void(void)), "{void:?}");
            assert!(!opens(&rig.pass(2, &pass)), "{void:?}");
        }
        // A limit of wrong codes. It comes only from a try in a session that waits, and that try
        // has already ended the chain; here the thirtieth is a wrong pass.
        let mut rig = Rig::with(Record { on: true, all: 29, ..Record::default() });
        rig.opened(1);
        rig.replaced(1, 2);
        rig.pass(2, OTHER_PASS);
        assert!(!rig.away.pass_lives());
        assert_eq!(rig.saved().last(), Some(&Action::Off(By::Limit)));
    }

    #[test]
    fn a_wrong_pass_counts_as_a_wrong_code() {
        // With none living.
        let mut rig = Rig::new();
        rig.began(1);
        assert_eq!(rig.pass(1, OTHER_PASS), [counted(1, 1)]);
        assert_eq!(rig.saved(), [wrong_answer(1, Tried::Pass(PassWhy::None))]);
        // With one living: the wrong one is counted, and the chain and its pass end.
        let mut rig = Rig::new();
        let pass = rig.opened(1);
        rig.replaced(1, 2);
        let out = rig.pass(2, OTHER_PASS);
        assert_eq!(chain_why(&out), Some(ChainWhy::WrongPass));
        // Part G: one write holds the count and the last away session.
        assert!(matches!(out.last(), Some(Action::Save(Record { on: true, row: 1, all: 1, last: Last { ctl: false, .. }, .. }))), "{out:?}");
        assert_eq!(out.iter().filter(|action| matches!(action, Action::Save(_))).count(), 1);
        assert_eq!(rig.saved(), [wrong_answer(2, Tried::Pass(PassWhy::Wrong))]);
        // The right one is too late for it now.
        assert!(!opens(&rig.pass(2, &pass)));
        assert_eq!(rig.saved(), [wrong_answer(2, Tried::Pass(PassWhy::None))]);
        // Ten wrong passes untick, as ten wrong codes do.
        for _ in 2..9 {
            rig.pass(2, OTHER_PASS);
            rig.saved();
        }
        assert_eq!(rig.away.record().row, 9);
        assert_eq!(rig.pass(2, OTHER_PASS).first(), Some(&Action::ForgetCode));
        assert_eq!(rig.saved().last(), Some(&Action::Off(By::Limit)));
    }

    #[test]
    fn a_good_pass_gives_a_new_pass_and_no_grant() {
        let mut rig = Rig::new();
        let first = rig.opened(1);
        rig.at(Event::Control { session: 1 });
        rig.replaced(1, 2);
        let out = rig.pass(2, &first);
        // The picture and a new pass, and nothing else: no answer, no grant.
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], Action::Open { session: 2, by: Opened::Pass });
        let Action::SendPass { session: 2, pass } = &out[1] else { panic!("a new pass: {out:?}") };
        assert_ne!(pass.text(), first);
        assert_eq!(pass.message(), format!(r#"{{"y":"pass","p":"{}"}}"#, pass.text()));
        assert!(rig.away.in_chain(2));
        assert!(!rig.away.waits(2));
        // The control was the chain's first session's, and the chain keeps it to its end.
        let out = rig.at(Event::Ended { session: 2, gone: Gone::Void(Void::Bye) });
        // Part G: and its end writes it into the last away session.
        assert!(
            matches!(out[..], [Action::ChainEnded(ChainEnd { ctl: true, sessions: 2, .. }), Action::Save(Record { last: Last { ctl: true, .. }, .. })]),
            "{out:?}"
        );
    }

    #[test]
    fn a_session_by_pass_takes_over_the_clock() {
        let mut rig = Rig::new();
        let pass = rig.opened(1);
        rig.later(300_000);
        rig.at(Event::Touch { session: 1 });
        let fed = rig.now.ms;
        rig.later(60_000);
        rig.replaced(1, 2);
        assert!(opens(&rig.pass(2, &pass)));
        rig.now.ms = fed + Timing::REAL.idle_ms() - 1;
        assert!(rig.tick().is_empty());
        rig.now.ms += 1;
        let out = rig.tick();
        assert_eq!(out.first(), Some(&Action::End { session: 2, bye: Bye::Idle }));
        assert_eq!(chain_why(&out), Some(ChainWhy::Idle));
    }

    #[test]
    fn a_pass_is_no_touch() {
        let mut rig = Rig::new();
        let pass = rig.opened(1);
        let began = rig.now.ms;
        rig.later(540_000);
        rig.replaced(1, 2);
        assert!(opens(&rig.pass(2, &pass)));
        rig.now.ms = began + Timing::REAL.idle_ms();
        assert_eq!(rig.tick().first(), Some(&Action::End { session: 2, bye: Bye::Idle }));
    }

    #[test]
    fn the_chain_ends_at_home_at_a_wrong_pass_and_at_90_s() {
        let mut rig = Rig::new();
        rig.opened(1);
        rig.at(Event::Ended { session: 1, gone: Gone::Replaced });
        assert_eq!(chain_why(&rig.at(Event::Home { session: 2 })), Some(ChainWhy::Home));
        assert!(!rig.away.pass_lives());

        let mut rig = Rig::new();
        rig.opened(1);
        rig.replaced(1, 2);
        assert_eq!(chain_why(&rig.pass(2, OTHER_PASS)), Some(ChainWhy::WrongPass));

        let mut rig = Rig::new();
        rig.opened(1);
        rig.at(Event::Ended { session: 1, gone: Gone::Replaced });
        rig.later(Timing::REAL.pass_ms - 1);
        assert!(rig.tick().is_empty());
        rig.later(1);
        assert_eq!(chain_why(&rig.tick()), Some(ChainWhy::Late));

        // With no pass living, the end of its session ends the chain at once.
        let mut rig = Rig::new();
        rig.opened(1);
        rig.at(Event::Void(Void::Locked));
        assert_eq!(chain_why(&rig.at(Event::Ended { session: 1, gone: Gone::Replaced })), Some(ChainWhy::Replaced));

        // A code shown in place of the pass ends it too, and the right one begins a new chain.
        let mut rig = Rig::new();
        rig.opened(1);
        rig.replaced(1, 2);
        let out = rig.code(2, RIGHT);
        assert_eq!(chain_why(&out), Some(ChainWhy::Code));
        assert!(opens(&out));
        assert!(rig.away.in_chain(2));
    }

    #[test]
    fn no_touch_for_10_min_and_65_s_ends_the_chain() {
        assert_eq!(Timing::REAL.idle_ms(), 665_000);
        let mut rig = Rig::new();
        rig.opened(1);
        rig.later(664_999);
        assert!(rig.tick().is_empty());
        rig.later(1);
        let out = rig.tick();
        assert_eq!(out.first(), Some(&Action::End { session: 1, bye: Bye::Idle }));
        assert_eq!(chain_why(&out), Some(ChainWhy::Idle));
        // A touch moves the clock.
        let mut rig = Rig::new();
        rig.opened(1);
        rig.later(300_000);
        rig.at(Event::Touch { session: 1 });
        rig.later(664_999);
        assert!(rig.tick().is_empty());
        rig.later(1);
        assert_eq!(chain_why(&rig.tick()), Some(ChainWhy::Idle));
    }

    #[test]
    fn the_end_time_unticks_by_itself() {
        let mut rig = Rig::with(Record::default());
        rig.at(Event::On { until: Until::Day });
        rig.saved();
        let until = rig.away.record().until;
        assert_eq!(until, BASE_UNIX + DAY_S);
        rig.opened(1);
        rig.now.unix = until - 1;
        assert!(rig.tick().is_empty());
        rig.now.unix = until;
        let out = rig.tick();
        assert_eq!(out.len(), 5, "{out:?}");
        assert_eq!(out[0], Action::End { session: 1, bye: Bye::AwayOff });
        assert_eq!(chain_why(&out), Some(ChainWhy::Off(By::EndTime)));
        // Part G: the one write holds the last away session too.
        let last = Last { at: BASE_UNIX + 2, s: 0, ctl: false };
        assert_eq!(out[2..], [Action::ForgetCode, Action::Save(Record { last, ..Record::default() }), Action::Off(By::EndTime)]);
        assert!(!rig.away.is_on());
    }

    #[test]
    fn one_day_is_86400_s_and_no_end_is_0() {
        assert_eq!(Until::Day.end(1_000), 87_400);
        assert_eq!(Until::Week.end(1_000), 1_000 + 7 * 86_400);
        assert_eq!(Until::Open.end(1_000), 0);
        assert_eq!([Until::Day.word(), Until::Week.word(), Until::Open.word()], ["day", "week", "open"]);
        // No end never unticks.
        let mut rig = Rig::with(Record::default());
        rig.at(Event::On { until: Until::Open });
        rig.saved();
        rig.now.unix = u64::MAX;
        assert!(rig.tick().is_empty());
        assert!(rig.away.is_on());
    }

    #[test]
    fn debug_shows_no_code_and_no_pass() {
        let mut rig = Rig::new();
        rig.began(1);
        rig.later(TRY_GAP_MS);
        let event = Event::Code { session: 1, sent: sent(RIGHT), kept: Some(kept()) };
        let event_text = format!("{event:?}");
        let out = rig.at(event);
        let pass = pass_in(&out).expect("a pass");
        assert_eq!(pass, Pass::of(&[1; PASS_BYTES]).text());
        let pass_event = Event::Pass { session: 2, sent: SentPass::read(&pass).expect("22") };
        let texts = [
            event_text,
            format!("{out:?}"),
            format!("{pass_event:?}"),
            format!("{:?}", rig.away),
            format!("{:?}", kept()),
            format!("{:?}", sent(RIGHT)),
            format!("{:?}", Pass::of(&[1; PASS_BYTES])),
        ];
        for text in &texts {
            assert!(!text.contains(RIGHT), "{text}");
            assert!(!text.contains(&pass), "{text}");
            // Nor as bytes: '4' and '8' are 52 and 56.
            assert!(!text.contains("52, 56"), "{text}");
        }
        assert_eq!(texts[4], "AwayCode(..)");
        assert_eq!(texts[6], "Pass(..)");
    }

    #[test]
    fn a_pass_is_22_letters_from_16_bytes() {
        let pass = Pass::of(&[0xfb; PASS_BYTES]);
        assert_eq!(pass.text().len(), PASS_LETTERS);
        assert!(pass.text().bytes().all(url_letter));
        assert_eq!(base64::decode_url(pass.text()), Some(vec![0xfb; PASS_BYTES]));
        assert!(SentPass::read(pass.text()).is_some_and(|sent| pass.matches(&sent)));
        let longer = format!("{}A", pass.text());
        for text in ["", &pass.text()[..21], &longer, "AAAAAAAAAAAAAAAAAAAAA=", "AAAAAAAAAAAAAAAAAAAAA+"] {
            assert!(SentPass::read(text).is_none(), "{text}");
        }
    }

    #[test]
    fn no_right_code_in_2_min_ends_the_waiting_session() {
        let mut rig = Rig::new();
        rig.began(1);
        assert!(rig.away.waits(1));
        rig.later(CODE_WAIT_MS - 1);
        assert!(rig.tick().is_empty());
        rig.later(1);
        assert_eq!(rig.tick(), [Action::End { session: 1, bye: Bye::Idle }]);
        assert!(!rig.away.waits(1));
    }

    #[test]
    fn a_second_touch_inside_5_s_is_dropped() {
        let mut rig = Rig::new();
        rig.opened(1);
        rig.later(100_000);
        rig.at(Event::Touch { session: 1 });
        let fed = rig.now.ms;
        rig.later(TOUCH_GAP_MS - 1);
        rig.at(Event::Touch { session: 1 });
        rig.now.ms = fed + Timing::REAL.idle_ms();
        assert_eq!(chain_why(&rig.tick()), Some(ChainWhy::Idle));
    }

    #[test]
    fn a_session_that_begins_while_unticked_is_ended() {
        let mut rig = Rig::with(Record::default());
        assert_eq!(rig.began(1), [Action::End { session: 1, bye: Bye::AwayOff }]);
        assert!(!rig.away.waits(1));
    }

    #[test]
    fn the_chain_keeps_its_sessions_control_and_bytes() {
        let mut rig = Rig::new();
        let pass = rig.opened(1);
        let began = rig.now.unix;
        rig.at(Event::Data { bytes: 1_500_000 });
        rig.at(Event::Control { session: 1 });
        rig.replaced(1, 2);
        rig.pass(2, &pass);
        rig.at(Event::Data { bytes: 500_000 });
        assert_eq!(rig.away.chain_bytes(), Some(2_000_000));
        rig.later(10_000);
        assert_eq!(
            rig.at(Event::Ended { session: 2, gone: Gone::Void(Void::Bye) }),
            [
                Action::ChainEnded(ChainEnd { why: ChainWhy::Bye, ctl: true, bytes: 2_000_000, sessions: 2, session: 2, began, ran_s: 12 }),
                // Part G: the last away session, written at the chain's end.
                Action::Save(Record { on: true, last: Last { at: began, s: 12, ctl: true }, ..Record::default() })
            ]
        );
        assert_eq!(rig.away.chain_bytes(), None);
    }

    #[test]
    fn the_words_are_the_logs_words() {
        assert_eq!([Bye::Idle.word(), Bye::AwayOff.word(), Bye::Unsaved.word()], ["idle", "away_off", "error"]);
        assert_eq!(
            [By::Menu, By::EndTime, By::Limit, By::Bond, By::Stop, By::Save].map(By::word),
            ["menu", "end_time", "limit", "bond", "stop", "save"]
        );
        assert_eq!([PassWhy::None, PassWhy::Late, PassWhy::Wrong].map(PassWhy::word), ["none", "late", "wrong"]);
        assert_eq!(
            [ChainWhy::Bye, ChainWhy::Silent, ChainWhy::Replaced, ChainWhy::Late, ChainWhy::Home, ChainWhy::Idle, ChainWhy::Off(By::Stop)]
                .map(ChainWhy::word),
            ["bye", "silent", "replaced", "late", "home", "idle", "stop"]
        );
        assert_eq!([ChainWhy::Void(Void::Locked), ChainWhy::Unsaved].map(ChainWhy::word), ["void", "void"]);
    }

    // ---- Part F: the lock owed (rule 12) ----

    fn owed(on: bool, owed: bool) -> Action {
        Action::Save(Record { on, owed, ..Record::default() })
    }

    /// Rule 12: the mark is written and flushed before the grant goes on; the grant hears of it
    /// only after the save.
    #[test]
    fn an_away_grant_waits_for_the_mark() {
        let mut rig = Rig::new();
        rig.opened(1);
        assert_eq!(rig.at(Event::OweLock { session: 1, g: 4 }), [owed(true, true)]);
        assert!(rig.away.record().owed);
        assert_eq!(rig.saved(), [Action::LockOwed { g: 4, owed: Owed::Saved }]);
        // While its chain lives the mark is not due: it is paid at the chain's end.
        assert!(!rig.away.lock_due());
        // A second grant in the same chain writes it again and waits again.
        assert_eq!(rig.at(Event::OweLock { session: 1, g: 5 }), [owed(true, true)]);
        assert_eq!(rig.saved(), [Action::LockOwed { g: 5, owed: Owed::Saved }]);
    }

    /// Rule 12: a mark that can't be saved refuses the ask, and leaves the mark as it was. The
    /// switch stays: nothing was counted.
    #[test]
    fn a_mark_that_cant_be_saved_refuses_the_ask() {
        let mut rig = Rig::new();
        rig.opened(1);
        rig.at(Event::OweLock { session: 1, g: 4 });
        assert_eq!(rig.at(Event::Saved { ok: false }), [Action::LockOwed { g: 4, owed: Owed::Failed }]);
        assert!(!rig.away.record().owed);
        assert!(rig.away.is_on());
        assert!(rig.away.in_chain(1));
        // A mark that stood before stays.
        let mut rig = Rig::with(Record { on: true, owed: true, ..Record::default() });
        rig.opened(1);
        rig.at(Event::OweLock { session: 1, g: 4 });
        assert_eq!(rig.at(Event::Saved { ok: false }), [Action::LockOwed { g: 4, owed: Owed::Failed }]);
        assert!(rig.away.record().owed);
    }

    /// Reading 13: the mark is due once its chain ended, not between two sessions of it; paid, it is
    /// cleared and saved. A paid mark with nothing owed writes nothing.
    #[test]
    fn the_mark_is_due_at_the_chains_end_and_cleared_when_paid() {
        let mut rig = Rig::new();
        let pass = rig.opened(1);
        rig.at(Event::OweLock { session: 1, g: 4 });
        rig.saved();
        // Between two sessions of the chain: not due.
        rig.at(Event::Ended { session: 1, gone: Gone::Silent { since: rig.now.ms } });
        assert!(!rig.away.lock_due());
        rig.began(2);
        rig.pass(2, &pass);
        assert!(!rig.away.lock_due());
        // Its end: due, and the end says it had the mark.
        let out = rig.at(Event::Ended { session: 2, gone: Gone::Void(Void::Bye) });
        assert_eq!(chain_why(&out), Some(ChainWhy::Bye));
        assert!(rig.away.lock_due());
        // Part G: the end wrote the last away session (with the mark still standing); the paid mark
        // keeps it.
        let last = rig.away.record().last;
        assert!(out.contains(&Action::Save(Record { on: true, owed: true, last, ..Record::default() })), "{out:?}");
        assert_eq!(rig.saved(), []);
        assert_eq!(rig.at(Event::LockPaid), [Action::Save(Record { on: true, owed: false, last, ..Record::default() })]);
        assert!(!rig.away.lock_due());
        assert_eq!(rig.saved(), []);
        assert_eq!(rig.at(Event::LockPaid), []);
        // A mark read from the file at the start is due at once.
        let rig = Rig::with(Record { owed: true, ..Record::default() });
        assert!(rig.away.lock_due());
    }

    // ---- The lock at the end as a setting (the unlock and end-lock plan, part H4) ----

    /// Away ticked, and Lock the PC after away control unticked.
    fn unlocked_end() -> Record {
        Record { on: true, no_lock: true, ..Record::default() }
    }

    fn end_lock(on: bool) -> Event {
        Event::EndLock { on, by: if on { "menu" } else { "ask" } }
    }

    fn end_lock_set(on: bool, by: &'static str, saved: bool) -> Action {
        Action::EndLockSet { on, by, saved }
    }

    /// Rule 3: ticked, as installed or ticked again, the mark is saved first and the grant hears
    /// of it only then.
    #[test]
    fn ticked_the_mark_is_saved_before_lock_owed() {
        assert!(!Record::default().no_lock, "as installed the PC locks at the end");
        for again in [false, true] {
            let mut rig = Rig::with(if again { unlocked_end() } else { ticked() });
            if again {
                assert_eq!(rig.at(end_lock(true)), [Action::Save(ticked())]);
                assert_eq!(rig.saved(), [end_lock_set(true, "menu", true)]);
            }
            rig.opened(1);
            assert_eq!(rig.at(Event::OweLock { session: 1, g: 4 }), [owed(true, true)]);
            assert_eq!(rig.saved(), [Action::LockOwed { g: 4, owed: Owed::Saved }]);
        }
    }

    /// Rule 4: unticked, no new mark is written: the answer comes at once, with no save, and the
    /// chain's end owes nothing.
    #[test]
    fn unticked_owe_lock_writes_nothing_and_says_off() {
        let mut rig = Rig::with(unlocked_end());
        rig.opened(1);
        assert_eq!(rig.at(Event::OweLock { session: 1, g: 4 }), [Action::LockOwed { g: 4, owed: Owed::Off }]);
        assert!(!rig.away.record().owed);
        rig.at(Event::Control { session: 1 });
        rig.at(Event::Ended { session: 1, gone: Gone::Void(Void::Bye) });
        assert!(!rig.away.lock_due());
        // While the untick's save is on its way the lock still stands, so the mark is written.
        let mut rig = Rig::new();
        rig.opened(1);
        assert_eq!(rig.at(end_lock(false)), [Action::Save(unlocked_end())]);
        assert_eq!(rig.at(Event::OweLock { session: 1, g: 4 }), [owed(true, true)]);
        assert_eq!(rig.saved(), [end_lock_set(false, "ask", true)]);
        assert_eq!(rig.saved(), [Action::LockOwed { g: 4, owed: Owed::Saved }]);
        // Once it is saved, none is.
        assert_eq!(rig.at(Event::OweLock { session: 1, g: 5 }), [Action::LockOwed { g: 5, owed: Owed::Off }]);
        assert!(rig.away.record().owed);
    }

    /// Rule 4: a mark already written is still paid after an untick, at its chain's end or at the
    /// core's start.
    #[test]
    fn a_mark_already_written_is_paid_after_an_untick() {
        let mut rig = Rig::new();
        rig.opened(1);
        rig.at(Event::OweLock { session: 1, g: 4 });
        rig.saved();
        assert_eq!(rig.at(end_lock(false)), [Action::Save(Record { owed: true, ..unlocked_end() })]);
        assert_eq!(rig.saved(), [end_lock_set(false, "ask", true)]);
        rig.at(Event::OweLock { session: 1, g: 5 });
        assert!(rig.away.record().owed);
        rig.at(Event::Ended { session: 1, gone: Gone::Void(Void::Bye) });
        rig.saved();
        assert!(rig.away.lock_due());
        assert!(matches!(rig.at(Event::LockPaid)[..], [Action::Save(Record { owed: false, no_lock: true, .. })]));
        let rig = Rig::with(Record { owed: true, ..unlocked_end() });
        assert!(rig.away.lock_due());
    }

    /// Rule 5: ticked again while a chain lives, the mark is written in the same save, between two
    /// sessions of it too. With no chain nothing is owed. The tick it has already is no change.
    #[test]
    fn ticked_again_in_a_chain_writes_the_mark_at_once() {
        for between in [false, true] {
            let mut rig = Rig::with(unlocked_end());
            rig.opened(1);
            rig.at(Event::OweLock { session: 1, g: 4 });
            if between {
                rig.at(Event::Ended { session: 1, gone: Gone::Replaced });
            }
            assert_eq!(rig.at(end_lock(true)), [owed(true, true)], "{between}");
            assert_eq!(rig.saved(), [end_lock_set(true, "menu", true)]);
            rig.later(Timing::REAL.idle_ms());
            rig.tick();
            assert!(rig.away.lock_due(), "{between}");
        }
        let mut rig = Rig::with(unlocked_end());
        assert_eq!(rig.at(end_lock(true)), [owed(true, false)]);
        rig.saved();
        assert!(!rig.away.lock_due());
        assert_eq!(rig.at(end_lock(true)), []);
        let mut rig = Rig::with(unlocked_end());
        assert_eq!(rig.at(end_lock(false)), []);
    }

    /// Rule 5: a tick that couldn't be saved while a chain lives leaves no mark in the file, so
    /// control doesn't go on without one: the session and its chain end, and the lock is paid from
    /// memory. Between two sessions the chain ends at once. Away stays ticked, as nothing was counted.
    #[test]
    fn a_failed_save_of_the_tick_ends_the_chain_that_lives() {
        for between in [false, true] {
            let mut rig = Rig::with(unlocked_end());
            rig.opened(1);
            assert_eq!(rig.at(Event::OweLock { session: 1, g: 4 }), [Action::LockOwed { g: 4, owed: Owed::Off }]);
            rig.at(Event::Control { session: 1 });
            if between {
                rig.at(Event::Ended { session: 1, gone: Gone::Replaced });
            }
            assert_eq!(rig.at(end_lock(true)), [owed(true, true)]);
            let out = rig.at(Event::Saved { ok: false });
            // The tick as it stands is said first, while the page can still hear it.
            assert_eq!(out[0], end_lock_set(true, "menu", false), "{between}");
            let ends = Action::End { session: 1, bye: Bye::Unsaved };
            assert_eq!(out.contains(&ends), !between, "{out:?}");
            assert_eq!(chain_why(&out), Some(ChainWhy::Unsaved), "{between}");
            // The chain's end is written as every end is, once, with the mark.
            let last = rig.away.record().last;
            assert!(last.ctl);
            assert_eq!(saves(&out), [Record { on: true, owed: true, last, ..Record::default() }]);
            assert!(rig.away.lock_due() && !rig.away.pass_lives() && rig.away.is_on(), "{between}");
        }
        // No chain lives: nothing more than what is said.
        let mut rig = Rig::with(unlocked_end());
        rig.at(end_lock(true));
        assert_eq!(rig.at(Event::Saved { ok: false }), [end_lock_set(true, "menu", false)]);
        assert_eq!(rig.away.record(), ticked());
        // A session that waits for its code is in no chain: it waits on.
        let mut rig = Rig::with(unlocked_end());
        rig.began(1);
        rig.at(end_lock(true));
        assert_eq!(rig.at(Event::Saved { ok: false }), [end_lock_set(true, "menu", false)]);
        assert!(rig.away.waits(1) && !rig.away.record().owed);
        // A chain that ended while the save was on its way ends once.
        let mut rig = Rig::with(unlocked_end());
        rig.opened(1);
        rig.at(end_lock(true));
        rig.at(Event::Ended { session: 1, gone: Gone::Void(Void::Bye) });
        assert_eq!(rig.at(Event::Saved { ok: false }), [end_lock_set(true, "menu", false)]);
        assert!(rig.away.lock_due());
    }

    /// The safe side of a save that fails: the untick is taken back, so the next grant writes its
    /// mark; the tick stays, with the mark of the chain that lived.
    #[test]
    fn a_failed_save_of_the_untick_leaves_the_lock_on() {
        let mut rig = Rig::new();
        rig.opened(1);
        rig.at(end_lock(false));
        // What is said is the tick as it stands.
        assert_eq!(rig.at(Event::Saved { ok: false }), [end_lock_set(true, "ask", false)]);
        assert!(!rig.away.record().no_lock);
        assert_eq!(rig.at(Event::OweLock { session: 1, g: 4 }), [owed(true, true)]);
        let mut rig = Rig::with(unlocked_end());
        rig.opened(1);
        rig.at(end_lock(true));
        rig.at(Event::Saved { ok: false });
        let last = rig.away.record().last;
        assert_eq!(rig.away.record(), Record { on: true, owed: true, last, ..Record::default() });
    }

    /// Neither way's failed save takes Allow away from home off: nothing was counted. The untick's
    /// ends nothing either; the tick's ends the chain.
    #[test]
    fn a_failed_save_never_switches_away_off() {
        for on in [false, true] {
            let mut rig = Rig::with(if on { unlocked_end() } else { ticked() });
            rig.opened(1);
            rig.at(end_lock(on));
            let out = rig.at(Event::Saved { ok: false });
            assert!(!out.iter().any(|action| matches!(action, Action::Off(_) | Action::ForgetCode)), "{out:?}");
            assert_eq!(out.len() == 1, !on, "{out:?}");
            assert!(rig.away.is_on(), "{on}");
            assert_eq!((rig.away.in_chain(1), rig.away.pass_lives()), (!on, !on));
        }
    }

    /// The tick is kept through everything else the machine writes: a new code, the switch off.
    #[test]
    fn the_end_lock_is_kept_by_every_other_save() {
        let mut rig = Rig::with(unlocked_end());
        rig.at(Event::On { until: Until::Day });
        rig.saved();
        assert!(rig.away.record().no_lock);
        rig.began(1);
        rig.wrong(1);
        assert!(rig.away.record().no_lock);
        rig.at(Event::Off { by: By::Menu });
        assert!(rig.away.record().no_lock && !rig.away.is_on());
    }

    // ---- Stage 3, build step 2, Part G: what stops an away session ----

    fn saves(actions: &[Action]) -> Vec<Record> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::Save(record) => Some(*record),
                _ => None,
            })
            .collect()
    }

    /// The last away session is kept in the away file's three values: when its chain began, how
    /// long it ran, and whether it had control. It is written at the chain's end, in one write with
    /// whatever else is saved then, and the next right code tells it.
    #[test]
    fn the_last_away_session_is_kept_in_three_values() {
        let mut rig = Rig::new();
        rig.opened(1);
        let began = rig.now.unix;
        rig.later(30_000);
        assert_eq!(rig.at(Event::Control { session: 1 }), []);
        rig.later(45_000);
        let out = rig.at(Event::Ended { session: 1, gone: Gone::Void(Void::Bye) });
        let last = Last { at: began, s: 75, ctl: true };
        assert!(matches!(out[..], [Action::ChainEnded(ChainEnd { why: ChainWhy::Bye, ctl: true, ran_s: 75, .. }), _]), "{out:?}");
        assert_eq!(saves(&out), [Record { on: true, last, ..Record::default() }]);
        assert_eq!(rig.away.record().last, last);
        assert_eq!(rig.saved(), []);
        // The next right code says it, with no wrong ones since.
        rig.began(2);
        let out = rig.right(2);
        assert!(out.contains(&Action::Answer { session: 2, answer: Answer::Right { wrong: 0, last } }), "{out:?}");
        // A chain with no control that its clock ended: the same three values, `ctl` false.
        let began = rig.now.unix;
        rig.later(Timing::REAL.idle_ms());
        let out = rig.tick();
        assert_eq!(chain_why(&out), Some(ChainWhy::Idle));
        let last = Last { at: began, s: Timing::REAL.idle_ms() / 1000, ctl: false };
        assert_eq!(saves(&out), [Record { on: true, last, ..Record::default() }]);
        rig.saved();
        // A wrong pass ends its chain and is counted: one write holds both.
        let pass = rig.opened(3);
        let began = rig.now.unix;
        assert_ne!(pass, OTHER_PASS);
        rig.later(10_000);
        rig.at(Event::Ended { session: 3, gone: Gone::Silent { since: rig.now.ms } });
        rig.began(4);
        let out = rig.pass(4, OTHER_PASS);
        assert_eq!(chain_why(&out), Some(ChainWhy::WrongPass));
        assert_eq!(saves(&out), [Record { on: true, row: 1, all: 1, last: Last { at: began, s: 12, ctl: false }, ..Record::default() }]);
        // Control in a session that is not the chain's changes nothing.
        let mut rig = Rig::new();
        rig.opened(1);
        rig.at(Event::Control { session: 9 });
        rig.later(5_000);
        rig.at(Event::Ended { session: 1, gone: Gone::Void(Void::Bye) });
        assert!(!rig.away.record().last.ctl);
    }

    /// Part G: the machine needs the clock while the switch is ticked, a session waits, or a chain
    /// lives: the end time, the 2 minutes, "Still there?" and the pass's 90 s.
    #[test]
    fn the_clock_is_needed_while_ticked() {
        assert!(!Away::new(Record::default(), counting()).ticking());
        let mut rig = Rig::new();
        assert!(rig.away.ticking());
        rig.opened(1);
        assert!(rig.away.ticking());
        rig.at(Event::Off { by: By::Menu });
        assert!(!rig.away.ticking());
    }

    // ---- Stage 3, build step 2, Part I: the development build's own commands ----

    /// Part I: a chain's end names its last session, for the log's `away_session`: the first one's
    /// when it ends in it, the one the pass carried it to after that, also between two sessions.
    #[test]
    fn a_chains_end_names_its_last_session() {
        let mut rig = Rig::new();
        rig.opened(1);
        let out = rig.at(Event::Ended { session: 1, gone: Gone::Void(Void::Bye) });
        assert!(matches!(out[..], [Action::ChainEnded(ChainEnd { session: 1, sessions: 1, .. }), _]), "{out:?}");
        let mut rig = Rig::new();
        let pass = rig.opened(1);
        rig.replaced(1, 2);
        rig.pass(2, &pass);
        rig.at(Event::Ended { session: 2, gone: Gone::Replaced });
        rig.later(Timing::REAL.pass_ms);
        let out = rig.tick();
        assert!(matches!(out[..], [Action::ChainEnded(ChainEnd { why: ChainWhy::Late, session: 2, sessions: 2, .. }), _]), "{out:?}");
    }

    /// `still soon`: "Still there?" in 10 s and 5 s in place of 10 minutes and 60 s, so the helper
    /// ends a silent chain 20 s after its last touch. The pass's 90 s stay as they are.
    #[cfg(feature = "dev")]
    #[test]
    fn still_soon_is_10_s_and_5_s_and_keeps_the_pass_s_90_s() {
        assert_eq!(Timing::SOON, Timing { ask_ms: 10_000, answer_ms: 5_000, pass_ms: Timing::REAL.pass_ms });
        assert_eq!(Timing::SOON.idle_ms(), 20_000);
        let mut rig = Rig::new();
        rig.away.set_timing(Timing::SOON);
        rig.opened(1);
        rig.later(19_999);
        assert!(rig.tick().is_empty());
        rig.later(1);
        let out = rig.tick();
        assert_eq!(out.first(), Some(&Action::End { session: 1, bye: Bye::Idle }));
        assert_eq!(chain_why(&out), Some(ChainWhy::Idle));
    }

    /// `pass late`: the pass's 90 s are over now. Given while the chain's session runs, the next
    /// session finds them over: the chain ends as at 90 s, and the old pass is wrong as late, and
    /// counted. Between two sessions the chain ends at once. With no chain it does nothing, and a
    /// new chain's pass is good again.
    #[cfg(feature = "dev")]
    #[test]
    fn pass_late_makes_the_pass_s_90_s_over_now() {
        // While the session runs.
        let mut rig = Rig::new();
        let pass = rig.opened(1);
        rig.away.pass_late();
        assert!(rig.tick().is_empty());
        rig.later(5_000);
        assert_eq!(rig.at(Event::Ended { session: 1, gone: Gone::Replaced }), []);
        let out = rig.began(2);
        assert_eq!(chain_why(&out), Some(ChainWhy::Late));
        rig.saved();
        let mut out = rig.pass(2, &pass);
        out.extend(rig.saved());
        assert!(!opens(&out), "{out:?}");
        assert!(out.contains(&wrong_answer(2, Tried::Pass(PassWhy::Late))), "{out:?}");
        assert_eq!(rig.away.record().row, 1);
        // Between two sessions.
        let mut rig = Rig::new();
        rig.opened(1);
        rig.at(Event::Ended { session: 1, gone: Gone::Replaced });
        rig.away.pass_late();
        assert_eq!(chain_why(&rig.tick()), Some(ChainWhy::Late));
        // With no chain: nothing, and the next chain's pass carries it on.
        let mut rig = Rig::new();
        rig.away.pass_late();
        let pass = rig.opened(1);
        rig.replaced(1, 2);
        assert!(opens(&rig.pass(2, &pass)));
    }
}
