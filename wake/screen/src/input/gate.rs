//! The gate: steps 1 to 9 of "How the helper handles a packet", the held set and the owed list,
//! release all and its order, and when `open` may be set.
//! Design: "The input channel", "Release all", "Rate caps" and "The kill switch" in
//! docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//! Pure: it owns a sink, a reader of the shared `stopped` mark and a clock, each handed in, and no
//! shared state, so its tests need no thread. Input is sent only while `open` is set and this
//! grant's number is above the mark, and the mark is read before every event and before each call
//! into the sink that presses, taps, types, scrolls or moves. So a stop that lands anywhere is
//! followed by ups only. The clock gives the time since the helper's time base, the one the
//! pictures' stamps count from.

use std::time::Duration;

use super::caps::{Cap, Caps};
#[cfg(any(feature = "dev", feature = "inject"))]
use super::keys::LockKey;
use super::keys::{LEFT_ALT, LEFT_CTRL, LEFT_SHIFT, LEFT_WIN};
use super::scale;
use super::sink::InputSink;
#[cfg(any(feature = "dev", feature = "inject"))]
use super::target::Found;
pub use super::target::Reach;
use super::target::{blocks, decide, readable_under, Readable, Target};
use super::wire::{
    read_packet, took_units, Answer, Button, Dropped, Event, Fault, KeyAction, Packet, Reason, Refusal, HELD_MOST,
    REFUSALS_MOST,
};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::desk::Desk;
use crate::video::worker::stamp_90khz;

/// Something held and no good packet for this long: release all. Proof 1 may change it.
pub const SILENCE: Duration = Duration::from_millis(500);
/// A release is read back this long after it was sent.
pub const READ_BACK: Duration = Duration::from_millis(50);
/// The owed list is tried at least this often.
pub const OWED_EVERY: Duration = Duration::from_millis(250);
/// The owed list is given up after the normal desktop has been showing this long since the grant
/// ended.
pub const OWED_FOR: Duration = Duration::from_secs(60);
/// The answers say a key may be stuck for this long after a stuck key was counted.
pub const STUCK_FOR: Duration = Duration::from_secs(8);
/// An owed release says nothing for this long while the normal desktop shows, then the answers
/// say a key may be stuck. Design: "The quieter stuck-key note", as "For the plan" has it.
pub const OWED_QUIET: Duration = Duration::from_secs(2);
/// Refusal records go out again in every answer for this long.
pub const REFUSALS_FOR: Duration = Duration::from_secs(1);
/// The bad packet of an epoch that ends control.
pub const BAD_MOST: u32 = 8;
/// The grants the late log line was written for, kept so none gets a second. An old grant's ups
/// come back on the list only from its last read-backs, so the newest few are enough.
const SAID_MOST: usize = 16;

/// Why an epoch didn't start. Control is off, and the grant is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoStart {
    /// The self-check failed: which of its three parts, 1 to 3, for the log.
    SelfCheck(u8),
    /// The numbers could bring old events back: grant 0, a grant below the one before, epoch 0,
    /// or the same grant with an epoch not above the one before. The phone's unconfirmed events
    /// would be applied a second time. A fault of the caller.
    Numbers,
    /// The thread's last move to another desktop failed: it doesn't stand on the one that shows.
    Place,
}

/// What a grant allows: its `can`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Can {
    /// Moves, buttons and the wheel.
    pub ptr: bool,
    /// Named keys and character keys.
    pub key: bool,
    /// Typed text.
    pub txt: bool,
}

impl Can {
    pub const ALL: Can = Can { ptr: true, key: true, txt: true };
}

/// Why everything held was released, counted for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Trigger {
    /// Something held and no good packet for `SILENCE`. Control stays on.
    Silence,
    /// A `rel` event from the phone. Control stays on.
    Rel,
    /// A new epoch, before it starts.
    Epoch,
    /// Control ends: the phone's `ctl_end` or `lock_pc`, an untick, a stop at the PC, the 8th bad
    /// packet, or the stopped mark seen by the gate itself.
    Ended,
    /// The PC stopped being Live: locked, Secure, no signal.
    NotLive,
    /// The page's `pause`.
    Pause,
    /// The link: `inp` closed, the link closed, a `bye`, the session's end.
    Link,
    /// The helper quits, or Windows signs out.
    Quit,
    /// The input thread failed, and its guard released what was held.
    Failure,
}

impl Trigger {
    pub const ALL: [Trigger; 9] = [
        Trigger::Silence,
        Trigger::Rel,
        Trigger::Epoch,
        Trigger::Ended,
        Trigger::NotLive,
        Trigger::Pause,
        Trigger::Link,
        Trigger::Quit,
        Trigger::Failure,
    ];

    /// Its name in the log.
    pub const fn name(self) -> &'static str {
        match self {
            Trigger::Silence => "silence",
            Trigger::Rel => "rel",
            Trigger::Epoch => "epoch",
            Trigger::Ended => "ended",
            Trigger::NotLive => "not_live",
            Trigger::Pause => "pause",
            Trigger::Link => "link",
            Trigger::Quit => "quit",
            Trigger::Failure => "failure",
        }
    }
}

/// Why a packet was dropped before it was handled. Each is counted; none is answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Discard {
    /// Over the packets' cap: dropped unread (step 1).
    Flood,
    /// Bad: its frame (step 2) or its shape (step 4).
    Bad(Fault),
    /// Another epoch's (step 3). Never bad.
    Stale,
    /// Control is not on, or is suspended (step 5).
    Off,
}

/// Why control has to end, as the gate found it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The 8th bad packet of an epoch: `protocol`.
    Protocol,
    /// The stopped mark was at or above this grant's number.
    Stopped,
}

/// What became of one packet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Dropped before it was handled, and counted. No answer.
    Discarded(Discard),
    /// Handled: this answer goes out on `inp`.
    Answered(Answer),
    /// Control has to end. Everything held is released already. The answer tells the phone, when
    /// a grant stood.
    Ends(Ending, Option<Answer>),
}

/// The owed list given up, or emptied, after its grant ended: the late log line, `owed_given_up`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GivenUp {
    pub grant: u64,
    /// Keys and buttons still owed when the 60 s were used up.
    pub count: u32,
    /// Those a try after the grant's end still read as down.
    pub stuck: u32,
}

/// What a tick did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ticked {
    /// An answer for the phone: the helper let go of something itself, or the stuck flag changed.
    pub answer: Option<Answer>,
    /// Control has to end: the stopped mark was raised.
    pub ending: Option<Ending>,
    /// The late log line, at most once a grant.
    pub given_up: Option<GivenUp>,
}

/// The input thread's counts for the log: `input_counters`, and what was applied for `ctl_ended`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Every packet handed in.
    pub packets: u64,
    pub bad: u64,
    pub stale: u64,
    pub off: u64,
    pub gap: u64,
    pub flood: u64,
    /// Refusals by reason, in the order of `Reason::ALL`.
    pub refused: [u64; 14],
    /// Pointer moves skipped by their cap.
    pub moves_skipped: u64,
    /// Releases by trigger, in the order of `Trigger::ALL`: every release all while a grant
    /// stood, whether or not it let go of something.
    pub releases: [u64; 9],
    /// Moves and clicks that didn't arrive where they were aimed.
    pub aim_off: u64,
    /// Keys and buttons still read as down after their up went twice.
    pub stuck: u64,
    /// Applied: pointer moves a packet's state asked for.
    pub moves: u64,
    /// Applied: button downs.
    pub buttons: u64,
    /// Applied: wheel events.
    pub wheel: u64,
    /// Applied: key downs, taps (a tap of 5 is 5) and character keys.
    pub keys: u64,
    /// Applied: typed characters.
    pub text_chars: u64,
}

impl Counters {
    /// The refusals with this reason.
    pub fn refused(&self, reason: Reason) -> u64 {
        Reason::ALL.iter().position(|&known| known == reason).map_or(0, |at| self.refused[at])
    }

    /// The releases with this trigger.
    pub fn releases(&self, trigger: Trigger) -> u64 {
        Trigger::ALL.iter().position(|&known| known == trigger).map_or(0, |at| self.releases[at])
    }
}

/// Ups that were sent and are read back `READ_BACK` later.
#[derive(Debug)]
struct ReadBack {
    at: Duration,
    buttons: u8,
    keys: Vec<u8>,
    /// The up has gone twice: a read that still finds one down counts it as stuck.
    again: bool,
    /// The grant they were let go under.
    grant: u64,
}

/// The ups owed under one grant: sent when no read of the keys could be believed. Each grant's
/// ups have their own 60 s and their own late log line.
#[derive(Debug)]
struct Owed {
    /// The grant they were let go under.
    grant: u64,
    buttons: u8,
    keys: Vec<u8>,
    /// When the 60 s were last looked at. None while their grant stands: they don't run then.
    looked: Option<Duration>,
    /// How long the normal desktop has shown since their grant ended.
    ran: Duration,
    /// When this entry was first owed: the stuck note waits `OWED_QUIET` from then.
    since: Duration,
}

impl Owed {
    fn is_empty(&self) -> bool {
        self.buttons == 0 && self.keys.is_empty()
    }
}

/// The stopped mark was read at or above the grant's number, a face was asked to close, or `open` was
/// clear: nothing more may be pressed, tapped, typed, scrolled or moved.
struct Halted;

/// Whether an event presses, taps, types or scrolls: what the quiet time refuses. A release, an up
/// and the state's move are never held back.
fn presses(event: &Event) -> bool {
    match event {
        Event::Button { down, .. } => *down,
        Event::Key { action, .. } => !matches!(action, KeyAction::Up),
        Event::Wheel { .. } | Event::Char(_) | Event::Text(_) => true,
        Event::Release => false,
    }
}

/// How many buttons and keys.
fn count(buttons: u8, keys: &[u8]) -> u32 {
    buttons.count_ones() + u32::try_from(keys.len()).unwrap_or(u32::MAX)
}

/// The gate of one input thread. `S` is the sink, `R` reads the shared `stopped` mark, `C` the
/// clock.
pub struct Gate<S, R, C> {
    sink: S,
    stopped: R,
    /// Reads the close mark: the newest face whose window was asked to close. 0 with no face.
    closed: Box<dyn FnMut() -> u64>,
    /// The newest face whose end the session has dealt with. A close mark above it holds input.
    faces_over: u64,
    clock: C,
    /// The grant's number. 0 before the first.
    grant: u64,
    can: Can,
    /// A grant stands, on or suspended.
    live: bool,
    /// An epoch runs, not suspended.
    on: bool,
    /// The input thread's half of the gate.
    open: bool,
    epoch: u16,
    /// The picture's size in desktop pixels.
    w: u32,
    h: u32,
    /// The highest packet number handled in this epoch.
    pkt: u32,
    /// The number of the last event handled.
    done: u32,
    /// The last answer's number.
    ans: u32,
    /// Bad packets in this epoch.
    bad: u32,
    /// When the last good packet arrived.
    heard: Duration,
    /// Where the pointer was last sent, in desktop pixels. None at an epoch's start.
    place: Option<(u16, u16)>,
    /// The buttons held, as bits.
    buttons: u8,
    /// The keys held, in the order pressed.
    keys: Vec<u8>,
    caps: Caps,
    /// The newest refusals, with when they were made.
    refusals: Vec<(Duration, Refusal)>,
    blocked: bool,
    read_backs: Vec<ReadBack>,
    /// The owed list: one entry for each grant with ups owed, oldest first. A key or a button is
    /// in one entry at most.
    owed: Vec<Owed>,
    /// When the owed list's next timed try is due.
    owed_next: Duration,
    /// The grants the late log line was written for, newest last.
    said: Vec<u64>,
    /// The answers say a key may be stuck until then.
    stuck_until: Option<Duration>,
    /// The stuck flag of the last answer, so a change is told.
    said_stuck: bool,
    /// Late log lines waiting for the next ticks, one a tick.
    late: Vec<GivenUp>,
    counters: Counters,
    /// What the gate lets through in this epoch.
    reach: Reach,
    /// The reach the next epoch starts with.
    reach_next: Reach,
    /// How long presses, keys, the wheel and text wait in this epoch, from its first good packet:
    /// none, or half a second after a return from the phone's `pause`.
    quiet: Duration,
    /// When that wait ends: set at the epoch's first good packet.
    quiet_until: Option<Duration>,
    /// The thread stands on the desktop that shows: its last move went through, or none was asked.
    stands: bool,
    /// It stands on the secure desktop for a permission prompt: each epoch there reads the lock
    /// again before its first press.
    at_prompt: bool,
    /// That read, in this epoch.
    again: Again,
    /// What it found, until it is taken for the session.
    lock_read: Option<bool>,
    /// The desktop its last move was to: the normal one before any. Whether it stands there is
    /// `stands`.
    #[cfg(any(feature = "dev", feature = "inject"))]
    stood: Desk,
}

/// What came of one press for the lock picture (`Gate::lock_open`). Only `Pressed` sent a key.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockPress {
    /// The key went down and up. What had the keyboard then, for the log.
    Pressed(Found),
    /// A grant stands, on or suspended, or something of one before is still to be let go of.
    Grant,
    /// The thread doesn't stand on the normal desktop.
    Desk,
    /// Windows gave no answer whether the PC is locked.
    Unread,
    /// The PC is not locked.
    NotLocked,
    /// Another desktop than the normal one takes input.
    OtherDesktop,
    /// A RigWake window has the keyboard.
    Own,
    /// Windows didn't take the whole press.
    Failed,
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl LockPress {
    /// Its word in the log: for a press, what had the keyboard.
    pub fn word(self) -> &'static str {
        match self {
            LockPress::Pressed(Found::Normal) => "normal",
            LockPress::Pressed(Found::Admin) => "admin",
            LockPress::Pressed(Found::Unknown) => "unknown",
            LockPress::Pressed(Found::Own) | LockPress::Own => "own",
            LockPress::Pressed(Found::NoWindow) => "no_window",
            LockPress::Pressed(Found::OtherDesktop | Found::Secure) | LockPress::OtherDesktop => "other_desktop",
            LockPress::Grant => "grant",
            LockPress::Desk => "desk",
            LockPress::Unread => "unread",
            LockPress::NotLocked => "not_locked",
            LockPress::Failed => "failed",
        }
    }
}

/// The second read of the lock at a prompt: a lock may show a moment before Windows says it is one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Again {
    /// None is needed, or it found no lock.
    Done,
    /// The first press asks for it.
    Wanted,
    /// It found the lock: no press goes in this epoch.
    Locked,
}

impl<S: InputSink, R: FnMut() -> u64, C: FnMut() -> Duration> Gate<S, R, C> {
    /// A gate with no grant, nothing held and every cap full.
    pub fn new(sink: S, stopped: R, mut clock: C) -> Self {
        let now = clock();
        Gate {
            sink,
            stopped,
            closed: Box::new(|| 0),
            faces_over: 0,
            clock,
            grant: 0,
            can: Can { ptr: false, key: false, txt: false },
            live: false,
            on: false,
            open: false,
            epoch: 0,
            w: 0,
            h: 0,
            pkt: 0,
            done: 0,
            ans: 0,
            bad: 0,
            heard: now,
            place: None,
            buttons: 0,
            keys: Vec::new(),
            caps: Caps::new(now),
            refusals: Vec::new(),
            blocked: false,
            read_backs: Vec::new(),
            owed: Vec::new(),
            owed_next: now,
            said: Vec::new(),
            stuck_until: None,
            said_stuck: false,
            late: Vec::new(),
            counters: Counters::default(),
            reach: Reach::Normal,
            reach_next: Reach::Normal,
            quiet: Duration::ZERO,
            quiet_until: None,
            stands: true,
            at_prompt: false,
            again: Again::Done,
            lock_read: None,
            #[cfg(any(feature = "dev", feature = "inject"))]
            stood: Desk::Normal,
        }
    }

    /// Where the close mark is read (`KillSwitch::closed_face`). Without this nothing is ever closed.
    pub fn read_closed(&mut self, closed: Box<dyn FnMut() -> u64>) {
        self.closed = closed;
    }

    /// The session has dealt with face `face`'s end: its close mark holds no epoch from here on. The
    /// suspend or the end it gave came first, so this opens nothing by itself.
    pub fn face_over(&mut self, face: u64) {
        self.faces_over = self.faces_over.max(face);
    }

    /// A face's window was asked to close, and the session has not dealt with it yet.
    fn face_closed(&mut self) -> bool {
        (self.closed)() > self.faces_over
    }

    /// The input desktop changed to `to`, one the thread may stand on. The order is the design's:
    /// the gate shuts, the thread moves, and release all goes out on the desktop it then stands on.
    /// Nothing goes until the next epoch, and none begins after a move that failed (Windows' number).
    /// The answer tells the phone when something was let go of.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn stand_on(&mut self, to: Desk) -> (Result<(), u32>, Option<Answer>) {
        self.open = false;
        self.on = false;
        let stood = self.sink.stand_on(to);
        self.stands = stood.is_ok();
        self.at_prompt = to == Desk::Prompt;
        self.stood = to;
        let now = (self.clock)();
        let sent = self.holds() && self.release_all(Trigger::NotLive, now);
        (stood, (sent && self.live).then(|| self.answer(now, 0)))
    }

    /// Unlock from the phone: presses `key` once, down and up in one call, so the lock picture opens
    /// to the PIN box. The only press outside a grant. It goes only with no grant and nothing of one
    /// left to let go of, on the normal desktop, and while Windows' own answers, read right here, say
    /// that the PC is locked and that this desktop takes input. A read with no answer is a no, and so
    /// is a RigWake window with the keyboard, as for every key of a grant. Nothing of a grant or an
    /// epoch changes, and the gate stays shut.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn lock_open(&mut self, key: LockKey) -> LockPress {
        if self.live || self.on || self.open || !self.owed.is_empty() || self.face_closed() {
            return LockPress::Grant;
        }
        if !self.stands || self.stood != Desk::Normal {
            return LockPress::Desk;
        }
        match self.sink.locked() {
            Some(true) => {}
            Some(false) => return LockPress::NotLocked,
            None => return LockPress::Unread,
        }
        let found = self.sink.check(Target::Keyboard);
        match found {
            Found::OtherDesktop | Found::Secure => return LockPress::OtherDesktop,
            Found::Own => return LockPress::Own,
            Found::Normal | Found::Admin | Found::Unknown | Found::NoWindow => {}
        }
        match self.sink.key_taps(key.code(), 1) {
            Ok(()) => LockPress::Pressed(found),
            Err(_) => {
                // Windows may have taken the down and not the up: read back, or owed, as a tap's is.
                let now = (self.clock)();
                self.after_up(0, vec![key.code()], now);
                LockPress::Failed
            }
        }
    }

    /// What the second read of the lock found, once: for the session.
    pub fn take_lock_read(&mut self) -> Option<bool> {
        self.lock_read.take()
    }

    /// The reach from the next epoch on. The one running keeps its own.
    pub fn set_reach(&mut self, reach: Reach) {
        self.reach_next = reach;
    }

    /// The reach of this epoch.
    pub fn reach(&self) -> Reach {
        self.reach
    }

    /// Starts an epoch of grant `grant` on a `w` by `h` picture: a new grant, control back after a
    /// suspension, or a new size. Releases all first, checks the numbers, tries the owed list,
    /// then runs the sink's self-check. On Err control doesn't start, and the grant is over.
    /// A new grant may start at any epoch but 0: epochs start at 1 in each session, and the gate
    /// outlives a session. Within a grant each epoch must be above the one before.
    pub fn begin(&mut self, grant: u64, can: Can, epoch: u16, w: u32, h: u32) -> Result<(), NoStart> {
        self.begin_with(grant, can, epoch, w, h, Duration::ZERO)
    }

    /// As `begin`, with a quiet time: presses, keys, the wheel and text are refused (`wait`) for
    /// `quiet` from the epoch's first good packet. Moves and ups pass. A new epoch of the same
    /// grant keeps what is left of the wait before it, if that is longer.
    pub fn begin_with(&mut self, grant: u64, can: Can, epoch: u16, w: u32, h: u32, quiet: Duration) -> Result<(), NoStart> {
        let now = (self.clock)();
        self.release_all(Trigger::Epoch, now);
        let same = grant == self.grant;
        if grant == 0 || epoch == 0 || grant < self.grant || (same && epoch <= self.epoch) {
            self.grant_ended(now);
            return Err(NoStart::Numbers);
        }
        if !self.stands {
            self.grant_ended(now);
            return Err(NoStart::Place);
        }
        self.again = if self.at_prompt { Again::Wanted } else { Again::Done };
        self.lock_read = None;
        let left = match self.quiet_until {
            _ if !same => Duration::ZERO,
            // No good packet came in the epoch before: its whole wait is still to come.
            None => self.quiet,
            Some(until) => until.saturating_sub(now),
        };
        self.quiet = quiet.max(left);
        self.quiet_until = None;
        if !same {
            // The grant before is over, whether or not its end was told: its owed ups' 60 s run.
            self.owed_run(self.grant, now);
            self.blocked = false;
        }
        self.grant = grant;
        self.can = can;
        self.reach = self.reach_next;
        self.epoch = epoch;
        self.w = w;
        self.h = h;
        self.pkt = 0;
        self.done = 0;
        self.ans = 0;
        self.bad = 0;
        self.place = None;
        self.refusals.clear();
        self.heard = now;
        // The phone starts clean: nothing is said in this epoch yet.
        self.said_stuck = false;
        self.live = true;
        self.try_owed(now);
        if let Err(part) = self.sink.self_check(w, h) {
            self.grant_ended(now);
            return Err(NoStart::SelfCheck(part));
        }
        // Begun before the session heard of a close: held from its start. Its suspend is on its way.
        let held = self.face_closed();
        self.on = !held;
        self.open = !held;
        Ok(())
    }

    /// Control is suspended (an admin prompt, no signal): releases all, and drops every packet
    /// until the next epoch begins. The grant stands. The answer is for the phone.
    pub fn suspend(&mut self, trigger: Trigger) -> Option<Answer> {
        if !self.live {
            return None;
        }
        let now = (self.clock)();
        self.release_all(trigger, now);
        self.on = false;
        Some(self.answer(now, 0))
    }

    /// The grant ends: releases all, and drops every packet until a new grant begins. The owed
    /// list's 60 s start. The answer is for the phone, when a grant stood.
    pub fn end(&mut self, trigger: Trigger) -> Option<Answer> {
        let now = (self.clock)();
        self.release_all(trigger, now);
        if !self.live {
            return None;
        }
        self.grant_ended(now);
        Some(self.answer(now, 0))
    }

    /// Handles one packet that arrived at `arrived`: steps 1 to 9.
    pub fn handle(&mut self, bytes: &[u8], arrived: Duration) -> Outcome {
        self.counters.packets += 1;
        // 1. Flood: dropped unread.
        if !self.caps.take(Cap::Packets, 1, arrived) {
            self.counters.flood += 1;
            return Outcome::Discarded(Discard::Flood);
        }
        // 2 to 4. The frame, the epoch, then the shape.
        let packet = match read_packet(bytes, self.epoch, self.w, self.h) {
            Ok(packet) => packet,
            Err(Dropped::Stale) => {
                self.counters.stale += 1;
                return Outcome::Discarded(Discard::Stale);
            }
            Err(Dropped::Bad(fault)) => return self.bad_packet(fault),
        };
        // 5. Control.
        if !self.on {
            self.counters.off += 1;
            return Outcome::Discarded(Discard::Off);
        }
        let now = (self.clock)();
        // 6. Heard. The epoch's first good packet starts its quiet time.
        self.heard = arrived;
        if self.quiet_until.is_none() {
            self.quiet_until = Some(now.saturating_add(self.quiet));
        }
        let newest = packet.pkt > self.pkt;
        self.pkt = self.pkt.max(packet.pkt);
        // 7. Events, oldest first, each once.
        let mut whole = true;
        for (number, event) in packet.numbered() {
            if number <= self.done {
                continue;
            }
            if number != self.done.wrapping_add(1) {
                self.counters.gap += 1;
                whole = false;
                break;
            }
            if self.event(number, event, now).is_err() {
                return self.stopped_during(arrived);
            }
            self.done = number;
        }
        // 8. State, from the newest packet only, once all its events are handled.
        if whole && newest && self.done.wrapping_add(1) == packet.next && self.state(&packet, now).is_err() {
            return self.stopped_during(arrived);
        }
        // 9. Answer.
        let end = (self.clock)();
        Outcome::Answered(self.answer(end, took_units(end.saturating_sub(arrived))))
    }

    /// The timers: the stopped mark while control is on, silence, the read-back of a release, the
    /// owed list's tries and its 60 s, and the end of the 8 s a stuck key is shown.
    pub fn tick(&mut self) -> Ticked {
        let now = (self.clock)();
        if self.stuck_until.is_some_and(|until| now >= until) {
            self.stuck_until = None;
        }
        let mut ticked = Ticked::default();
        if self.on && (self.stopped)() >= self.grant {
            self.release_all(Trigger::Ended, now);
            self.grant_ended(now);
            ticked.ending = Some(Ending::Stopped);
            ticked.answer = Some(self.answer(now, 0));
        } else if self.on && self.face_closed() {
            ticked.answer = self.suspend(Trigger::NotLive);
        }
        let mut sent = false;
        if self.on && self.holds() && now.saturating_sub(self.heard) >= SILENCE {
            sent |= self.release_all(Trigger::Silence, now);
            self.open = true;
        }
        sent |= self.read_back(now);
        if !self.owed.is_empty() && now >= self.owed_next {
            sent |= self.try_owed(now);
        }
        self.told(ticked, sent, now)
    }

    /// A try of the owed list now: at the unlock notice, and when Secure ends.
    pub fn try_now(&mut self) -> Ticked {
        let now = (self.clock)();
        let sent = self.try_owed(now);
        self.told(Ticked::default(), sent, now)
    }

    /// When `tick` is next due, if anything waits.
    pub fn next_tick(&self) -> Option<Duration> {
        let silence = (self.on && self.holds()).then(|| self.heard.saturating_add(SILENCE));
        let read_back = self.read_backs.iter().map(|read| read.at).min();
        let owed = (!self.owed.is_empty()).then_some(self.owed_next);
        let stuck = self.stuck_until.filter(|_| self.live);
        // The end of an owed release's quiet 2 s, until the answers have said stuck.
        let quiet = self.owed.iter().map(|entry| entry.since.saturating_add(OWED_QUIET)).min().filter(|_| self.live && !self.said_stuck);
        let late = (!self.late.is_empty()).then_some(Duration::ZERO);
        [silence, read_back, owed, stuck, quiet, late].into_iter().flatten().min()
    }

    pub fn sink(&self) -> &S {
        &self.sink
    }

    pub fn sink_mut(&mut self) -> &mut S {
        &mut self.sink
    }

    /// What the helper holds: the buttons' bits, and the keys in the order pressed.
    pub fn held(&self) -> (u8, &[u8]) {
        (self.buttons, &self.keys)
    }

    /// What the owed list holds, under any grant: the buttons' bits, and the keys, the oldest
    /// grant's first.
    pub fn owed(&self) -> (u8, Vec<u8>) {
        let buttons = self.owed.iter().fold(0, |bits, entry| bits | entry.buttons);
        let keys = self.owed.iter().flat_map(|entry| entry.keys.iter().copied()).collect();
        (buttons, keys)
    }

    /// Whether control is on: an epoch runs, not suspended.
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Whether a grant stands, on or suspended.
    pub fn is_live(&self) -> bool {
        self.live
    }

    /// The input thread's half of the gate.
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn counters(&self) -> &Counters {
        &self.counters
    }

    /// A packet from another grant's `inp`: dropped unread, and counted as a stale packet, so it
    /// can't add to the bad ones that end control.
    pub fn not_this_grants(&mut self) {
        self.counters.packets += 1;
        self.counters.stale += 1;
    }

    /// The counts so far, and a fresh start: for the log when a grant ends.
    pub fn take_counters(&mut self) -> Counters {
        std::mem::take(&mut self.counters)
    }

    /// Whether anything is held.
    fn holds(&self) -> bool {
        self.buttons != 0 || !self.keys.is_empty()
    }

    /// The answers' `stuck` flag. Design: "The quieter stuck-key note". A key read down twice
    /// sets it for 8 s. An owed release sets it once it has been owed for 2 s, or at once while
    /// the desktop is not the normal one: a release owed for a moment, as a click on an admin
    /// window brings, says nothing.
    fn stuck(&mut self, now: Duration) -> bool {
        if self.stuck_until.is_some_and(|until| now < until) {
            return true;
        }
        if self.owed.is_empty() {
            return false;
        }
        if self.owed.iter().any(|entry| now >= entry.since.saturating_add(OWED_QUIET)) {
            return true;
        }
        matches!(self.sink.can_read(), Readable::OtherDesktop | Readable::Secure)
    }

    /// Whether a read of the keys can be believed now, under this epoch's reach.
    fn readable(&mut self) -> Readable {
        readable_under(self.sink.can_read(), self.reach)
    }

    /// The reason a key, a wheel step or a secondary or middle button is refused while a release
    /// is owed: `owed` under full reach, and stage 2's `admin` under normal.
    fn owed_reason(&self) -> Reason {
        match self.reach {
            Reach::Normal => Reason::Admin,
            Reach::Full => Reason::Owed,
        }
    }

    /// Whether this epoch's quiet time runs now. It runs only once a good packet has come.
    fn waits(&self, now: Duration) -> bool {
        self.quiet_until.is_some_and(|until| now < until)
    }

    /// Whether a press may pass as far as the lock goes. At a prompt the first press of an epoch
    /// reads the lock again, right before it would go. With no answer from Windows the press waits,
    /// and the next one asks again. Once the lock is found no press goes: the session ends the grant.
    fn unlocked(&mut self) -> bool {
        if self.again == Again::Wanted
            && let Some(locked) = self.sink.locked()
        {
            self.again = if locked { Again::Locked } else { Again::Done };
            self.lock_read = Some(locked);
        }
        self.again == Again::Done
    }

    /// The grant is over: nothing is handled until a new one begins, and its owed ups' 60 s may
    /// run.
    fn grant_ended(&mut self, now: Duration) {
        self.live = false;
        self.on = false;
        self.open = false;
        self.owed_run(self.grant, now);
    }

    /// The 60 s of the ups owed under `grant` start now, if they haven't: the grant is over.
    fn owed_run(&mut self, grant: u64, now: Duration) {
        for entry in self.owed.iter_mut().filter(|entry| entry.grant == grant && entry.looked.is_none()) {
            entry.looked = Some(now);
            entry.ran = Duration::ZERO;
        }
    }

    /// The answer: one for each packet handled, and one when the helper let go of something
    /// itself.
    fn answer(&mut self, end: Duration, took: u16) -> Answer {
        self.ans = self.ans.wrapping_add(1);
        self.refusals.retain(|&(at, _)| end.saturating_sub(at) <= REFUSALS_FOR);
        let newest = self.refusals.len().saturating_sub(REFUSALS_MOST);
        let mut keys = self.keys.clone();
        keys.sort_unstable();
        self.said_stuck = self.stuck(end);
        Answer {
            epoch: self.epoch,
            ans: self.ans,
            pkt: self.pkt,
            done: self.done,
            // The low 32 bits, as the wire says.
            t: (stamp_90khz(end) & 0xffff_ffff) as u32,
            took,
            buttons: self.buttons,
            stuck: self.said_stuck,
            blocked: self.blocked,
            keys,
            refusals: self.refusals[newest..].iter().map(|&(_, refusal)| refusal).collect(),
        }
    }

    /// A tick's or a try's answer, when a grant stands and the helper let go of something itself
    /// or the stuck flag is not the one the last answer gave. And a late log line, if one waits.
    fn told(&mut self, mut ticked: Ticked, sent: bool, now: Duration) -> Ticked {
        if ticked.answer.is_none() && self.live && (sent || self.stuck(now) != self.said_stuck) {
            ticked.answer = Some(self.answer(now, 0));
        }
        if !self.late.is_empty() {
            ticked.given_up = Some(self.late.remove(0));
        }
        ticked
    }

    /// A bad packet: counted, and the 8th of an epoch ends control.
    fn bad_packet(&mut self, fault: Fault) -> Outcome {
        self.counters.bad += 1;
        self.bad = self.bad.saturating_add(1);
        if !self.live || self.bad < BAD_MOST {
            return Outcome::Discarded(Discard::Bad(fault));
        }
        let now = (self.clock)();
        self.release_all(Trigger::Ended, now);
        self.grant_ended(now);
        Outcome::Ends(Ending::Protocol, Some(self.answer(now, 0)))
    }

    /// The stopped mark was found raised while a packet was handled: let go of everything, and
    /// handle nothing more. With only the close mark up, the grant stands: it is suspended here, as
    /// the session will do once it hears.
    fn stopped_during(&mut self, arrived: Duration) -> Outcome {
        let now = (self.clock)();
        if self.face_closed() && (self.stopped)() < self.grant {
            self.release_all(Trigger::NotLive, now);
            self.on = false;
            return Outcome::Answered(self.answer(now, took_units(now.saturating_sub(arrived))));
        }
        self.release_all(Trigger::Ended, now);
        self.grant_ended(now);
        Outcome::Ends(Ending::Stopped, Some(self.answer(now, took_units(now.saturating_sub(arrived)))))
    }

    /// Reads the stopped mark and the close mark. Input goes only while `open` is set, this grant's
    /// number is above the mark, and no face was asked to close that the session hasn't dealt with.
    fn may_go(&mut self) -> Result<(), Halted> {
        if self.open && (self.stopped)() < self.grant && !self.face_closed() {
            Ok(())
        } else {
            Err(Halted)
        }
    }

    /// Keeps a refusal for the answers of the next second, and counts it.
    fn refuse(&mut self, number: u32, reason: Reason, now: Duration) {
        if let Some(at) = Reason::ALL.iter().position(|&known| known == reason) {
            self.counters.refused[at] += 1;
        }
        self.refusals.retain(|&(at, _)| now.saturating_sub(at) <= REFUSALS_FOR);
        self.refusals.push((now, Refusal { event: number, reason }));
        if self.refusals.len() > REFUSALS_MOST {
            self.refusals.remove(0);
        }
    }

    /// The target check before an event. A refusal is kept; the blocked flag follows what it found.
    fn check(&mut self, number: u32, target: Target, now: Duration) -> bool {
        let found = self.sink.check(target);
        if let Some(blocked) = blocks(found, target, self.reach) {
            self.blocked = blocked;
        }
        match decide(found, target, self.reach) {
            Ok(()) => true,
            Err(reason) => {
                self.refuse(number, reason, now);
                false
            }
        }
    }

    /// The checks an event that presses, taps, types or scrolls passes before its cap: the target,
    /// then a try of the owed list, as the checks let it through. A key or text never goes while
    /// something is still owed after that try: the keyboard's check passed, so the read should
    /// have counted, and here it didn't.
    fn checked(&mut self, number: u32, target: Target, now: Duration) -> bool {
        if !self.check(number, target, now) {
            return false;
        }
        self.try_owed(now);
        if matches!(target, Target::Keyboard) && !self.owed.is_empty() {
            let reason = self.owed_reason();
            self.refuse(number, reason, now);
            return false;
        }
        true
    }

    /// Takes the cap's tokens, or refuses the event.
    fn capped(&mut self, number: u32, cap: Cap, cost: u32, now: Duration) -> bool {
        if self.caps.take(cap, cost, now) {
            return false;
        }
        self.refuse(number, Reason::Cap, now);
        true
    }

    /// The presses' cap for `count` downs of `code`. Under full reach a down or tap of Left Ctrl
    /// or Left Alt takes the Ctrl and Alt cap's tokens too, and is refused (`cap`) without them.
    /// An up is never capped.
    fn capped_presses(&mut self, number: u32, code: u8, count: u32, now: Duration) -> bool {
        let ctrl_alt = self.reach == Reach::Full && (code == LEFT_CTRL || code == LEFT_ALT);
        if ctrl_alt && self.caps.left(Cap::CtrlAlt, now) < count {
            self.refuse(number, Reason::Cap, now);
            return true;
        }
        if self.capped(number, Cap::Presses, count, now) {
            return true;
        }
        if ctrl_alt {
            self.caps.take(Cap::CtrlAlt, count, now);
        }
        false
    }

    /// One event that is next in order.
    fn event(&mut self, number: u32, event: &Event, now: Duration) -> Result<(), Halted> {
        self.may_go()?;
        if presses(event) && (self.waits(now) || !self.unlocked()) {
            self.refuse(number, Reason::Wait, now);
            return Ok(());
        }
        match *event {
            Event::Release => {
                self.release_all(Trigger::Rel, now);
                self.open = true;
                Ok(())
            }
            Event::Button { button, down: false, x, y } => {
                self.button_up(button, x, y, now);
                Ok(())
            }
            Event::Key { code, action: KeyAction::Up } => {
                self.key_up(code, now);
                Ok(())
            }
            Event::Button { button, down: true, x, y } => self.button_down(number, button, x, y, now),
            Event::Wheel { dx, dy, x, y } => self.wheel(number, (dx, dy), x, y, now),
            Event::Key { code, action: KeyAction::Down } => self.key_down(number, code, now),
            Event::Key { code, action: KeyAction::Tap(count) } => self.taps(number, code, count, now),
            Event::Char(unit) => self.char_key(number, unit, now),
            Event::Text(ref text) => self.text(number, text, now),
        }
    }

    /// Sends the pointer to a click's or a wheel step's place, and checks it arrived. None when it
    /// didn't: the event is refused (`aim`).
    fn aim(&mut self, number: u32, x: u16, y: u16, now: Duration) -> Result<Option<(u16, u16)>, Halted> {
        let Some((nx, ny)) = scale::absolute_place(x.into(), y.into(), self.w, self.h) else {
            self.refuse(number, Reason::Aim, now);
            return Ok(None);
        };
        self.may_go()?;
        self.place = Some((x, y));
        if self.sink.move_to(nx, ny) {
            return Ok(Some((nx, ny)));
        }
        self.counters.aim_off += 1;
        self.refuse(number, Reason::Aim, now);
        Ok(None)
    }

    fn button_down(&mut self, number: u32, button: Button, x: u16, y: u16, now: Duration) -> Result<(), Halted> {
        if self.buttons & button.bit() != 0 {
            return Ok(());
        }
        if !self.can.ptr {
            self.refuse(number, Reason::Grant, now);
            return Ok(());
        }
        if !self.checked(number, Target::At { x, y }, now) {
            return Ok(());
        }
        // A click is checked against the window under the pointer, an owed key against the one
        // with the keyboard: only the primary click passes while one is owed.
        if !self.owed.is_empty() && button != Button::Primary {
            let reason = self.owed_reason();
            self.refuse(number, reason, now);
            return Ok(());
        }
        if self.capped(number, Cap::Presses, 1, now) {
            return Ok(());
        }
        let Some((nx, ny)) = self.aim(number, x, y, now)? else {
            return Ok(());
        };
        self.may_go()?;
        match self.sink.button(button, true, nx, ny) {
            Ok(()) => {
                self.buttons |= button.bit();
                self.not_owed(button.bit(), &[]);
                self.counters.buttons += 1;
            }
            Err(reason) => self.refuse(number, reason, now),
        }
        Ok(())
    }

    fn wheel(&mut self, number: u32, (dx, dy): (i16, i16), x: u16, y: u16, now: Duration) -> Result<(), Halted> {
        if !self.can.ptr {
            self.refuse(number, Reason::Grant, now);
            return Ok(());
        }
        if !self.checked(number, Target::At { x, y }, now) {
            return Ok(());
        }
        if !self.owed.is_empty() {
            let reason = self.owed_reason();
            self.refuse(number, reason, now);
            return Ok(());
        }
        if self.capped(number, Cap::Wheel, 1, now) {
            return Ok(());
        }
        let Some((nx, ny)) = self.aim(number, x, y, now)? else {
            return Ok(());
        };
        self.may_go()?;
        match self.sink.wheel(dx, dy, nx, ny) {
            Ok(()) => self.counters.wheel += 1,
            Err(reason) => self.refuse(number, reason, now),
        }
        Ok(())
    }

    fn key_down(&mut self, number: u32, code: u8, now: Duration) -> Result<(), Halted> {
        if self.keys.contains(&code) {
            return Ok(());
        }
        if !self.can.key {
            self.refuse(number, Reason::Grant, now);
            return Ok(());
        }
        if self.keys.len() >= HELD_MOST {
            self.refuse(number, Reason::Full, now);
            return Ok(());
        }
        if !self.checked(number, Target::Keyboard, now) || self.capped_presses(number, code, 1, now) {
            return Ok(());
        }
        self.may_go()?;
        match self.sink.key(code, true) {
            Ok(()) => {
                self.keys.push(code);
                self.not_owed(0, &[code]);
                self.counters.keys += 1;
            }
            Err(reason) => self.refuse(number, reason, now),
        }
        Ok(())
    }

    /// A tap, as the design's table says, held or not. A tap of a modifier the helper holds lets
    /// go of it with its last up.
    fn taps(&mut self, number: u32, code: u8, count: u8, now: Duration) -> Result<(), Halted> {
        if !self.can.key {
            self.refuse(number, Reason::Grant, now);
            return Ok(());
        }
        if !self.checked(number, Target::Keyboard, now) || self.capped_presses(number, code, count.into(), now) {
            return Ok(());
        }
        self.may_go()?;
        let held = self.keys.contains(&code);
        match self.sink.key_taps(code, count) {
            Ok(()) => {
                self.counters.keys += u64::from(count);
                if held {
                    self.keys.retain(|&key| key != code);
                    self.after_up(0, vec![code], now);
                }
            }
            Err(reason) => {
                self.refuse(number, reason, now);
                // Windows may have taken a down and not its up. A key the helper holds is let go
                // of later as it would be; any other is read back, or owed, as an up is.
                if !held {
                    self.after_up(0, vec![code], now);
                }
            }
        }
        Ok(())
    }

    fn char_key(&mut self, number: u32, unit: u16, now: Duration) -> Result<(), Halted> {
        if !self.can.key {
            self.refuse(number, Reason::Grant, now);
            return Ok(());
        }
        if self.keys.contains(&LEFT_WIN) && (unit == u16::from(b'l') || unit == u16::from(b'L')) {
            self.refuse(number, Reason::Lock, now);
            return Ok(());
        }
        if !self.checked(number, Target::Keyboard, now) || self.capped(number, Cap::Presses, 1, now) {
            return Ok(());
        }
        self.may_go()?;
        let shift_held = self.keys.contains(&LEFT_SHIFT);
        // The sink refuses Win with any other unit whose key is the one at L on the PC's layout.
        let win_held = self.keys.contains(&LEFT_WIN);
        match self.sink.char_key(unit, shift_held, win_held) {
            Ok(()) => self.counters.keys += 1,
            Err(reason) => self.refuse(number, reason, now),
        }
        Ok(())
    }

    fn text(&mut self, number: u32, text: &str, now: Duration) -> Result<(), Halted> {
        if !self.can.txt {
            self.refuse(number, Reason::Grant, now);
            return Ok(());
        }
        if [LEFT_CTRL, LEFT_ALT, LEFT_WIN].iter().any(|code| self.keys.contains(code)) {
            self.refuse(number, Reason::Mods, now);
            return Ok(());
        }
        let units: Vec<u16> = text.encode_utf16().collect();
        let cost = u32::try_from(units.len()).unwrap_or(u32::MAX);
        if !self.checked(number, Target::Keyboard, now) || self.capped(number, Cap::Text, cost, now) {
            return Ok(());
        }
        self.may_go()?;
        match self.sink.text(&units) {
            Ok(()) => self.counters.text_chars += u64::try_from(text.chars().count()).unwrap_or(u64::MAX),
            Err(reason) => self.refuse(number, reason, now),
        }
        Ok(())
    }

    /// A button up: sent if the button is held, never refused, never capped.
    fn button_up(&mut self, button: Button, x: u16, y: u16, now: Duration) {
        if self.buttons & button.bit() == 0 {
            return;
        }
        match scale::absolute_place(x.into(), y.into(), self.w, self.h) {
            Some((nx, ny)) => {
                // An up is never held back: what Windows took is read back later.
                let _ = self.sink.button(button, false, nx, ny);
                self.place = Some((x, y));
            }
            None => self.sink.release(button.bit(), &[]),
        }
        self.buttons &= !button.bit();
        self.after_up(button.bit(), Vec::new(), now);
    }

    /// A key up: sent if the key is held, never refused, never capped. One the phone doesn't hold is
    /// dropped: it must not lift a Ctrl or an Alt the owner holds at the PC, the stop chord's two
    /// keys. To lift one the phone has to press it first, and those presses are capped
    /// (`Cap::CtrlAlt`). What release all owes goes its own way (`try_owed`).
    fn key_up(&mut self, code: u8, now: Duration) {
        if !self.keys.contains(&code) {
            return;
        }
        // An up is never held back: what Windows took is read back later.
        let _ = self.sink.key(code, false);
        self.keys.retain(|&held| held != code);
        self.after_up(0, vec![code], now);
    }

    /// Step 8: the held sets matched one way, then the pointer.
    fn state(&mut self, packet: &Packet, now: Duration) -> Result<(), Halted> {
        let buttons = self.buttons & !packet.buttons;
        let keys: Vec<u8> = self.keys.iter().rev().copied().filter(|code| !packet.keys.contains(code)).collect();
        if buttons != 0 || !keys.is_empty() {
            self.sink.release(buttons, &keys);
            self.buttons &= !buttons;
            self.keys.retain(|code| !keys.contains(code));
            self.after_up(buttons, keys, now);
        }
        let Some((x, y)) = packet.place else {
            return Ok(());
        };
        if !self.can.ptr || self.place == Some((x, y)) {
            return Ok(());
        }
        if !self.caps.take(Cap::Moves, 1, now) {
            self.counters.moves_skipped += 1;
            return Ok(());
        }
        let Some((nx, ny)) = scale::absolute_place(x.into(), y.into(), self.w, self.h) else {
            return Ok(());
        };
        self.may_go()?;
        self.place = Some((x, y));
        self.counters.moves += 1;
        if !self.sink.move_to(nx, ny) {
            // A plain move is never refused. A miss is counted, and both windows are looked at
            // for the blocked flag.
            self.counters.aim_off += 1;
            let at = Target::At { x, y };
            let reach = self.reach;
            let found =
                [blocks(self.sink.check(at), at, reach), blocks(self.sink.check(Target::Keyboard), Target::Keyboard, reach)];
            if found.contains(&Some(true)) {
                self.blocked = true;
            } else if found.contains(&Some(false)) {
                self.blocked = false;
            }
        }
        Ok(())
    }

    /// Release all: `open` cleared, then every button and every key, newest press first, as one
    /// call. Its cause is counted while a grant stands, whether or not anything was held. Says
    /// whether anything was let go. The caller sets `open` again where control goes on.
    fn release_all(&mut self, trigger: Trigger, now: Duration) -> bool {
        self.open = false;
        if self.live || self.holds() {
            if let Some(at) = Trigger::ALL.iter().position(|&known| known == trigger) {
                self.counters.releases[at] += 1;
            }
        }
        if !self.holds() {
            return false;
        }
        let buttons = self.buttons;
        let keys: Vec<u8> = self.keys.iter().rev().copied().collect();
        self.sink.release(buttons, &keys);
        self.buttons = 0;
        self.keys.clear();
        self.after_up(buttons, keys, now);
        true
    }

    /// Every up, alone or in a release all, follows one rule: it is sent at once, and if a read
    /// can't count at that moment it also goes on the owed list. One whose read can count is
    /// read back `READ_BACK` later.
    fn after_up(&mut self, buttons: u8, keys: Vec<u8>, now: Duration) {
        if self.readable() != Readable::Yes {
            self.owe(buttons, &keys, self.grant, now);
            return;
        }
        let at = now.saturating_add(READ_BACK);
        self.read_backs.push(ReadBack { at, buttons, keys, again: false, grant: self.grant });
    }

    /// The read-backs that are due. A read that counts and finds one down sends its up once more,
    /// and a second such read counts it as stuck. A read that can't count puts them on the owed
    /// list. Says whether an up was sent.
    fn read_back(&mut self, now: Duration) -> bool {
        let (due, later) = std::mem::take(&mut self.read_backs).into_iter().partition(|read: &ReadBack| read.at <= now);
        self.read_backs = later;
        let mut sent = false;
        for read in due {
            // Pressed again since: the helper holds it, and lets go of it later.
            let buttons = read.buttons & !self.buttons;
            let keys: Vec<u8> = read.keys.iter().copied().filter(|code| !self.keys.contains(code)).collect();
            if buttons == 0 && keys.is_empty() {
                continue;
            }
            if self.readable() != Readable::Yes {
                self.owe(buttons, &keys, read.grant, now);
                continue;
            }
            let (buttons, keys) = self.sink.still_down(buttons, &keys);
            if buttons == 0 && keys.is_empty() {
                continue;
            }
            if read.again {
                self.counters.stuck += u64::from(count(buttons, &keys));
                self.stuck_until = Some(now.saturating_add(STUCK_FOR));
                continue;
            }
            self.sink.release(buttons, &keys);
            sent = true;
            let at = now.saturating_add(READ_BACK);
            self.read_backs.push(ReadBack { at, buttons, keys, again: true, grant: read.grant });
        }
        sent
    }

    /// Puts ups that couldn't be read back on the owed list, under the grant they were let go
    /// under. One owed already stays where it is.
    fn owe(&mut self, buttons: u8, keys: &[u8], grant: u64, now: Duration) {
        if self.owed.is_empty() {
            self.owed_next = now.saturating_add(OWED_EVERY);
        }
        let (owed_buttons, owed_keys) = self.owed();
        let buttons = buttons & !owed_buttons;
        let keys: Vec<u8> = keys.iter().copied().filter(|code| !owed_keys.contains(code)).collect();
        if buttons == 0 && keys.is_empty() {
            return;
        }
        let at = match self.owed.iter().position(|entry| entry.grant == grant) {
            Some(at) => at,
            None => {
                let ended = !(self.live && grant == self.grant);
                self.owed.push(Owed {
                    grant,
                    buttons: 0,
                    keys: Vec::new(),
                    looked: ended.then_some(now),
                    ran: Duration::ZERO,
                    since: now,
                });
                self.owed.len() - 1
            }
        };
        self.owed[at].buttons |= buttons;
        self.owed[at].keys.extend(keys);
    }

    /// Buttons and keys pressed again are no longer owed: the helper holds them, and lets go of
    /// them later.
    fn not_owed(&mut self, buttons: u8, keys: &[u8]) {
        for entry in &mut self.owed {
            entry.buttons &= !buttons;
            entry.keys.retain(|code| !keys.contains(code));
        }
        self.owed.retain(|entry| !entry.is_empty());
    }

    /// A try of the owed list. When a read can be believed, what still reads as down gets its up
    /// once more, in one call, and the list empties. Each grant's 60 s run only after that grant
    /// ended, and only while the normal desktop shows. Says whether an up was sent.
    fn try_owed(&mut self, now: Duration) -> bool {
        if self.owed.is_empty() {
            return false;
        }
        self.owed_next = now.saturating_add(OWED_EVERY);
        let readable = self.readable();
        for entry in &mut self.owed {
            if let Some(last) = entry.looked {
                if readable != Readable::OtherDesktop {
                    entry.ran = entry.ran.saturating_add(now.saturating_sub(last));
                }
                entry.looked = Some(now);
            }
        }
        if readable == Readable::Yes {
            let (owed_buttons, owed_keys) = self.owed();
            let (buttons, keys) = self.sink.still_down(owed_buttons, &owed_keys);
            let sent = buttons != 0 || !keys.is_empty();
            if sent {
                self.sink.release(buttons, &keys);
            }
            let at = now.saturating_add(READ_BACK);
            for entry in std::mem::take(&mut self.owed) {
                let down_buttons = entry.buttons & buttons;
                let down_keys: Vec<u8> = entry.keys.iter().copied().filter(|code| keys.contains(code)).collect();
                if !(self.live && entry.grant == self.grant) {
                    self.said_late(entry.grant, 0, count(down_buttons, &down_keys));
                }
                if down_buttons != 0 || !down_keys.is_empty() {
                    self.read_backs.push(ReadBack { at, buttons: down_buttons, keys: down_keys, again: true, grant: entry.grant });
                }
            }
            return sent;
        }
        let (given_up, kept): (Vec<Owed>, Vec<Owed>) =
            std::mem::take(&mut self.owed).into_iter().partition(|entry| entry.looked.is_some() && entry.ran >= OWED_FOR);
        self.owed = kept;
        for entry in given_up {
            self.said_late(entry.grant, count(entry.buttons, &entry.keys), 0);
        }
        false
    }

    /// The late log line, when a grant's owed ups empty after it ended: only when there is
    /// something to say, and at most once a grant.
    fn said_late(&mut self, grant: u64, count: u32, stuck: u32) {
        if (count > 0 || stuck > 0) && !self.said.contains(&grant) {
            self.late.push(GivenUp { grant, count, stuck });
            self.said.push(grant);
            if self.said.len() > SAID_MOST {
                self.said.remove(0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;
    #[cfg(feature = "dev")]
    use crate::input::keys::LockKey;
    use crate::input::keys::{BACKSPACE, LEFT_ALT, LEFT_CTRL, LEFT_SHIFT, LEFT_WIN};
    use crate::input::scale;
    use crate::input::sink::{Call, Recorder, StopScript};
    use crate::input::target::{Found, Readable, Target};
    use crate::input::wire::{write_answer, write_packet, Button, Event, KeyAction, Packet, Reason, Refusal};
    use crate::video::worker::stamp_90khz;

    const W: u32 = 1920;
    const H: u32 = 1080;
    const ENTER: u8 = 0x1c;
    const ESCAPE: u8 = 0x01;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Bytes from hex digits. Test data only.
    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
    }

    /// A clock the test moves by hand.
    #[derive(Clone, Default)]
    struct Hand(Rc<Cell<Duration>>);

    impl Hand {
        fn now(&self) -> Duration {
            self.0.get()
        }

        fn set(&self, at: Duration) {
            self.0.set(at);
        }

        fn pass(&self, by: Duration) {
            self.0.set(self.0.get() + by);
        }
    }

    type Reader = Box<dyn FnMut() -> u64>;
    type Clock = Box<dyn FnMut() -> Duration>;

    /// A gate on a recorder, with the hand clock and, when given, a stop script.
    struct Rig {
        gate: Gate<Recorder, Reader, Clock>,
        hand: Hand,
    }

    impl Rig {
        /// No grant yet, the clock at 1 s, never stopped.
        fn idle() -> Rig {
            Rig::with(None)
        }

        fn with(stop: Option<Rc<StopScript>>) -> Rig {
            let hand = Hand::default();
            hand.set(ms(1000));
            let reader: Reader = match stop.clone() {
                Some(script) => Box::new(move || script.read()),
                None => Box::new(|| 0),
            };
            let time = hand.clone();
            let clock: Clock = Box::new(move || time.now());
            let mut sink = Recorder::default();
            sink.stop = stop;
            Rig { gate: Gate::new(sink, reader, clock), hand }
        }

        /// Control on: grant 1 allows everything, epoch 1, a 1920 by 1080 picture.
        fn on() -> Rig {
            Rig::on_with(None)
        }

        fn on_with(stop: Option<Rc<StopScript>>) -> Rig {
            let mut rig = Rig::with(stop);
            rig.gate.begin(1, Can::ALL, 1, W, H).unwrap();
            rig
        }

        /// As `on`, with the epoch at `reach`.
        fn on_at(reach: Reach) -> Rig {
            let mut rig = Rig::with(None);
            rig.gate.set_reach(reach);
            rig.gate.begin(1, Can::ALL, 1, W, H).unwrap();
            rig
        }

        fn send(&mut self, packet: &Packet) -> Outcome {
            let now = self.hand.now();
            self.gate.handle(&write_packet(packet), now)
        }

        fn answer(&mut self, packet: &Packet) -> Answer {
            match self.send(packet) {
                Outcome::Answered(answer) => answer,
                other => panic!("not answered: {other:?}"),
            }
        }

        fn acts(&self) -> Vec<Call> {
            self.gate.sink().acts()
        }

        fn last(&self) -> Call {
            self.acts().pop().expect("a call")
        }

        fn tick_at(&mut self, at: Duration) -> Ticked {
            self.hand.set(at);
            self.gate.tick()
        }

        fn sink(&mut self) -> &mut Recorder {
            self.gate.sink_mut()
        }

        /// Left Ctrl held, then released with a read that can't count, so it is owed at once.
        /// Answers 1 and 2 of epoch 1, events 1 and 2, at 1 s; the owed list is first tried at
        /// 1,250 ms. The clock is left at 1,050 ms.
        fn owing_ctrl() -> Rig {
            let mut rig = Rig::on();
            rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
            rig.sink().readable = Readable::Admin;
            rig.answer(&packet(2, 2, vec![Event::Release]));
            rig.tick_at(ms(1050));
            assert_eq!(rig.gate.owed(), (0, vec![LEFT_CTRL]));
            rig
        }
    }

    /// A packet of epoch 1 with no place and nothing held, its events numbered from `first`.
    fn packet(pkt: u32, first: u32, events: Vec<Event>) -> Packet {
        let next = first + u32::try_from(events.len()).unwrap();
        Packet { epoch: 1, pkt, next, place: None, buttons: 0, keys: vec![], events }
    }

    /// A desktop pixel on Windows' scale, on the 1920 by 1080 picture.
    fn on_scale(x: u16, y: u16) -> (u16, u16) {
        scale::absolute_place(x.into(), y.into(), W, H).unwrap()
    }

    fn click(button: Button, down: bool, x: u16, y: u16) -> Event {
        Event::Button { button, down, x, y }
    }

    fn down(code: u8) -> Event {
        Event::Key { code, action: KeyAction::Down }
    }

    fn up(code: u8) -> Event {
        Event::Key { code, action: KeyAction::Up }
    }

    fn tap(code: u8, count: u8) -> Event {
        Event::Key { code, action: KeyAction::Tap(count) }
    }

    fn wheel(x: u16, y: u16) -> Event {
        Event::Wheel { dx: 0, dy: 120, x, y }
    }

    fn refusal(event: u32, reason: Reason) -> Refusal {
        Refusal { event, reason }
    }

    fn move_to((nx, ny): (u16, u16)) -> Call {
        Call::Move { nx, ny }
    }

    fn button(button: Button, down: bool, (nx, ny): (u16, u16)) -> Call {
        Call::Button { button, down, nx, ny }
    }

    fn release(buttons: u8, keys: &[u8]) -> Call {
        Call::Release { buttons, keys: keys.to_vec() }
    }

    const EXAMPLE_1: &str = "020101000700000003000000c0031c0200010002010001c0031c02010000c0031c02";
    const EXAMPLE_4: &str = "0301010007000000070000000200000040e2010012000004000100000100000004";

    #[test]
    fn worked_example_1_a_tap_is_a_move_then_one_call_for_each_button_and_one_answer() {
        let mut rig = Rig::on();
        let outcome = rig.gate.handle(&hex(EXAMPLE_1), rig.hand.now());
        let place = on_scale(960, 540);
        assert_eq!(place, (32_768, 32_768));
        assert_eq!(rig.acts(), [move_to(place), button(Button::Primary, true, place), button(Button::Primary, false, place)]);
        let held: Vec<u8> = rig.gate.sink().calls.iter().map(|recorded| recorded.buttons).collect();
        assert_eq!(held, [0, 1, 0]);
        let t = u32::try_from(stamp_90khz(ms(1000))).unwrap();
        assert_eq!(outcome, Outcome::Answered(Answer { epoch: 1, ans: 1, pkt: 7, done: 2, t, ..Answer::default() }));
        assert_eq!((rig.gate.counters().buttons, rig.gate.counters().moves), (1, 0));
    }

    #[test]
    fn worked_example_4_the_gates_answer_when_the_tap_was_on_an_admin_window() {
        let mut rig = Rig::on();
        rig.sink().at = Found::Admin;
        // Six heartbeats first, so the tap's answer is the seventh.
        for pkt in 1..=6 {
            rig.answer(&packet(pkt, 1, vec![]));
        }
        // The helper finished with the tap at 1,371,734 us on its clock, 180 us after it arrived.
        rig.hand.set(Duration::from_micros(1_371_734));
        let Outcome::Answered(answer) = rig.gate.handle(&hex(EXAMPLE_1), Duration::from_micros(1_371_554)) else {
            panic!("not answered");
        };
        assert_eq!(write_answer(&answer), hex(EXAMPLE_4));
        // The down was refused before its move; the up found nothing held; the state's place is new.
        assert_eq!(rig.acts(), [move_to(on_scale(960, 540))]);
        assert_eq!(rig.gate.counters().refused(Reason::Admin), 1);
    }

    #[test]
    fn events_apply_once_in_order_and_a_repeat_or_a_late_packet_changes_nothing() {
        let mut rig = Rig::on();
        let events = vec![tap(ENTER, 1), Event::Char(0x61), tap(ESCAPE, 2)];
        assert_eq!(rig.answer(&packet(1, 1, events.clone())).done, 3);
        let calls = rig.acts();
        assert_eq!(
            calls,
            [Call::Taps { code: ENTER, count: 1 }, Call::Char { unit: 0x61, shift_held: false }, Call::Taps { code: ESCAPE, count: 2 }]
        );
        let again = rig.answer(&packet(2, 1, events.clone()));
        let late = rig.answer(&packet(1, 1, events));
        assert_eq!(rig.acts(), calls);
        assert_eq!((again.done, late.done, late.pkt, late.ans), (3, 3, 2, 3));
        // Two old events and a new one: only the new one goes.
        rig.answer(&packet(3, 2, vec![Event::Char(0x61), tap(ESCAPE, 2), tap(BACKSPACE, 3)]));
        assert_eq!(rig.acts().len(), 4);
        assert_eq!(rig.last(), Call::Taps { code: BACKSPACE, count: 3 });
        assert_eq!(rig.gate.counters().keys, 1 + 1 + 2 + 3);
    }

    #[test]
    fn a_gap_drops_the_rest_of_the_packet_and_its_state() {
        let mut rig = Rig::on();
        let answer = rig.answer(&Packet { place: Some((5, 5)), ..packet(1, 2, vec![tap(ENTER, 1), tap(ENTER, 1)]) });
        assert_eq!((answer.pkt, answer.done), (1, 0));
        assert_eq!(rig.acts(), []);
        assert_eq!(rig.gate.counters().gap, 1);
        // Event 1 then fills the gap, and the later ones follow.
        let answer = rig.answer(&Packet { place: Some((5, 5)), ..packet(2, 1, vec![tap(ESCAPE, 1), tap(ENTER, 1), tap(ENTER, 1)]) });
        assert_eq!(answer.done, 3);
        assert_eq!(rig.acts().len(), 4);
        assert_eq!(rig.last(), move_to(on_scale(5, 5)));
    }

    #[test]
    fn the_state_comes_only_from_the_newest_packet_and_only_lets_go() {
        let mut rig = Rig::on();
        let holding = Packet {
            keys: vec![LEFT_CTRL],
            buttons: Button::Primary.bit(),
            place: Some((10, 10)),
            ..packet(1, 1, vec![down(LEFT_CTRL), click(Button::Primary, true, 10, 10)])
        };
        rig.answer(&holding);
        assert_eq!(rig.gate.held(), (1, &[LEFT_CTRL][..]));
        // A newer packet whose state lacks both: both are let go, in one call, with no event.
        rig.answer(&Packet { place: Some((10, 10)), ..packet(3, 3, vec![]) });
        assert_eq!(rig.last(), release(1, &[LEFT_CTRL]));
        assert_eq!(rig.gate.held(), (0, &[][..]));
        let count = rig.acts().len();
        // The older packet comes late, still naming both: nothing is pressed from a state.
        rig.answer(&Packet { keys: vec![LEFT_CTRL], buttons: 1, place: Some((10, 10)), ..packet(2, 3, vec![]) });
        // Nor from the newest packet's.
        rig.answer(&Packet { keys: vec![LEFT_SHIFT, LEFT_WIN], buttons: 7, place: Some((10, 10)), ..packet(4, 3, vec![]) });
        assert_eq!(rig.acts().len(), count);
        assert_eq!(rig.gate.held(), (0, &[][..]));
    }

    #[test]
    fn the_state_is_taken_only_once_every_event_is_handled() {
        let mut rig = Rig::on();
        rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
        // A newer packet that lacks Ctrl, but starts past a gap: its state is dropped too.
        rig.answer(&packet(2, 3, vec![tap(ENTER, 1)]));
        assert_eq!(rig.gate.held(), (0, &[LEFT_CTRL][..]));
    }

    #[test]
    fn the_pointer_goes_to_a_new_place_only_and_only_when_the_grant_allows_it() {
        let mut rig = Rig::on();
        rig.answer(&Packet { place: Some((100, 200)), ..packet(1, 1, vec![]) });
        rig.answer(&Packet { place: Some((100, 200)), ..packet(2, 1, vec![]) });
        rig.answer(&packet(3, 1, vec![]));
        rig.answer(&Packet { place: Some((1919, 1079)), ..packet(4, 1, vec![]) });
        assert_eq!(rig.acts(), [move_to(on_scale(100, 200)), move_to(on_scale(1919, 1079))]);
        assert_eq!(rig.gate.counters().moves, 2);

        let mut rig = Rig::idle();
        rig.gate.begin(1, Can { ptr: false, ..Can::ALL }, 1, W, H).unwrap();
        rig.answer(&Packet { place: Some((100, 200)), ..packet(1, 1, vec![]) });
        assert_eq!(rig.acts(), []);
    }

    #[test]
    fn a_missed_move_is_counted_and_looks_at_both_windows_for_the_blocked_flag() {
        let mut rig = Rig::on();
        rig.sink().arrives = false;
        rig.sink().at = Found::Admin;
        let answer = rig.answer(&Packet { place: Some((7, 7)), ..packet(1, 1, vec![]) });
        assert!(answer.blocked);
        assert_eq!(rig.gate.sink().looks, [Target::At { x: 7, y: 7 }, Target::Keyboard]);
        assert_eq!(rig.acts(), [move_to(on_scale(7, 7))]);
        assert_eq!(rig.gate.counters().aim_off, 1);
        // A move that arrives looks at nothing; a check that passes clears the flag.
        rig.sink().arrives = true;
        rig.answer(&Packet { place: Some((8, 8)), ..packet(2, 1, vec![]) });
        assert_eq!(rig.gate.sink().looks.len(), 2);
        rig.sink().at = Found::Normal;
        let answer = rig.answer(&packet(3, 1, vec![click(Button::Primary, true, 8, 8)]));
        assert!(!answer.blocked);
    }

    #[test]
    fn before_any_grant_and_after_its_end_every_packet_is_off_or_stale() {
        let mut rig = Rig::idle();
        assert_eq!(rig.send(&packet(1, 1, vec![tap(ENTER, 1)])), Outcome::Discarded(Discard::Stale));
        assert_eq!(rig.send(&Packet { epoch: 0, ..packet(1, 1, vec![tap(ENTER, 1)]) }), Outcome::Discarded(Discard::Off));
        assert!(!rig.gate.is_on() && !rig.gate.is_live() && !rig.gate.is_open());
        assert_eq!(rig.gate.end(Trigger::Ended), None);
        assert_eq!(rig.acts(), []);
        let counters = rig.gate.counters();
        assert_eq!((counters.packets, counters.stale, counters.off), (2, 1, 1));
    }

    #[test]
    fn an_old_epochs_packets_are_stale_never_bad_even_past_a_smaller_picture() {
        let mut rig = Rig::on();
        // The picture gets smaller in the middle of a drag: epoch 2 starts at 1280 by 720.
        rig.answer(&Packet { buttons: 1, place: Some((1900, 1000)), ..packet(1, 1, vec![click(Button::Primary, true, 1900, 1000)]) });
        rig.gate.begin(1, Can::ALL, 2, 1280, 720).unwrap();
        for pkt in 2..=21 {
            let old = Packet { buttons: 1, place: Some((1900 + (pkt % 20) as u16, 1000)), ..packet(pkt, 2, vec![]) };
            assert_eq!(rig.send(&old), Outcome::Discarded(Discard::Stale), "{pkt}");
        }
        assert!(rig.gate.is_on());
        assert_eq!((rig.gate.counters().stale, rig.gate.counters().bad), (20, 0));
        assert_eq!(rig.send(&Packet { epoch: 3, ..packet(1, 1, vec![]) }), Outcome::Discarded(Discard::Stale));
        // The new epoch's own packets are read against the new size.
        let answer = rig.answer(&Packet { epoch: 2, place: Some((1279, 719)), ..packet(1, 1, vec![]) });
        assert_eq!((answer.epoch, answer.ans, answer.pkt), (2, 1, 1));
        let past = Packet { epoch: 2, place: Some((1280, 0)), ..packet(2, 1, vec![]) };
        assert_eq!(rig.send(&past), Outcome::Discarded(Discard::Bad(Fault::Place)));
        assert_eq!(rig.last(), move_to(scale::absolute_place(1279, 719, 1280, 720).unwrap()));
    }

    #[test]
    fn a_new_epoch_releases_first_and_starts_clean() {
        let mut rig = Rig::on();
        rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL), tap(ENTER, 1)]) });
        rig.gate.begin(1, Can::ALL, 2, W, H).unwrap();
        assert_eq!(rig.last(), release(0, &[LEFT_CTRL]));
        assert_eq!(rig.gate.counters().releases(Trigger::Epoch), 1);
        // Numbers start again: event 1 of epoch 2 is a new event.
        let answer = rig.answer(&Packet { epoch: 2, ..packet(1, 1, vec![tap(ENTER, 1)]) });
        assert_eq!((answer.epoch, answer.ans, answer.pkt, answer.done), (2, 1, 1, 1));
        assert_eq!(rig.last(), Call::Taps { code: ENTER, count: 1 });
    }

    #[test]
    fn the_self_check_decides_whether_an_epoch_starts() {
        let mut rig = Rig::idle();
        rig.sink().self_check = Err(2);
        assert_eq!(rig.gate.begin(1, Can::ALL, 1, W, H), Err(NoStart::SelfCheck(2)));
        assert!(!rig.gate.is_on() && !rig.gate.is_open() && !rig.gate.is_live());
        assert_eq!(rig.send(&packet(1, 1, vec![tap(ENTER, 1)])), Outcome::Discarded(Discard::Off));
        rig.sink().self_check = Ok(());
        assert_eq!(rig.gate.begin(2, Can::ALL, 2, W, H), Ok(()));
        assert!(rig.gate.is_on() && rig.gate.is_open() && rig.gate.is_live());
        assert_eq!(rig.acts(), []);
    }

    #[test]
    fn suspended_control_drops_packets_until_a_new_epoch_and_the_end_until_a_new_grant() {
        let mut rig = Rig::on();
        rig.answer(&Packet { buttons: 1, keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL), click(Button::Primary, true, 3, 3)]) });
        let told = rig.gate.suspend(Trigger::NotLive).expect("an answer");
        assert_eq!((told.buttons, told.keys.len(), told.took), (0, 0, 0));
        assert_eq!(rig.last(), release(1, &[LEFT_CTRL]));
        assert!(!rig.gate.is_on() && rig.gate.is_live() && !rig.gate.is_open());
        assert_eq!(rig.send(&packet(2, 3, vec![tap(ENTER, 1)])), Outcome::Discarded(Discard::Off));
        rig.gate.begin(1, Can::ALL, 2, W, H).unwrap();
        assert!(rig.gate.is_on());
        assert!(rig.gate.end(Trigger::Ended).is_some());
        assert!(!rig.gate.is_on() && !rig.gate.is_live());
        assert_eq!(rig.send(&Packet { epoch: 2, ..packet(1, 1, vec![tap(ENTER, 1)]) }), Outcome::Discarded(Discard::Off));
        assert_eq!(rig.gate.end(Trigger::Ended), None);
        assert_eq!((rig.gate.counters().releases(Trigger::NotLive), rig.gate.counters().off), (1, 2));
    }

    #[test]
    fn silence_lets_go_after_500_ms_and_control_goes_on() {
        let mut rig = Rig::on();
        let dragging = |pkt, first, events| Packet { buttons: 1, place: Some((10, 10)), ..packet(pkt, first, events) };
        rig.answer(&dragging(1, 1, vec![click(Button::Primary, true, 10, 10)]));
        assert_eq!(rig.gate.next_tick(), Some(ms(1500)));
        // A heartbeat at 1,400 ms, still holding, starts the silence again.
        rig.hand.set(ms(1400));
        rig.answer(&dragging(2, 2, vec![]));
        assert_eq!(rig.gate.next_tick(), Some(ms(1900)));
        assert_eq!(rig.tick_at(ms(1899)), Ticked::default());
        assert_eq!(rig.gate.held().0, 1);
        let ticked = rig.tick_at(ms(1900));
        assert_eq!(rig.last(), release(1, &[]));
        let answer = ticked.answer.expect("an answer");
        assert_eq!((answer.buttons, answer.took, answer.pkt, answer.done), (0, 0, 2, 1));
        assert!(rig.gate.is_on() && rig.gate.is_open());
        assert_eq!(rig.gate.counters().releases(Trigger::Silence), 1);
        // Control stays on: the next packet's events go.
        rig.answer(&packet(3, 2, vec![tap(ENTER, 1)]));
        assert_eq!(rig.last(), Call::Taps { code: ENTER, count: 1 });
        // With nothing held, silence lets go of nothing.
        let count = rig.acts().len();
        rig.tick_at(ms(10_000));
        assert_eq!(rig.acts().len(), count);
        assert_eq!(rig.gate.next_tick(), None);
    }

    #[test]
    fn a_down_over_its_cap_is_refused_and_an_up_never_is() {
        let mut rig = Rig::on();
        let mut events = vec![down(LEFT_CTRL)];
        events.extend((0..59).map(|_| tap(ENTER, 1)));
        rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, events) });
        let answer = rig.answer(&packet(2, 61, vec![tap(ENTER, 1), up(LEFT_CTRL), down(LEFT_CTRL)]));
        assert_eq!(answer.refusals, [refusal(61, Reason::Cap), refusal(63, Reason::Cap)]);
        assert_eq!(rig.last(), Call::Key { code: LEFT_CTRL, down: false });
        // 60 a second: 17 ms later one more press may go.
        rig.hand.pass(ms(17));
        let answer = rig.answer(&packet(3, 64, vec![tap(ENTER, 1), tap(ENTER, 1)]));
        assert_eq!(answer.refusals.last(), Some(&refusal(65, Reason::Cap)));
        assert_eq!(rig.gate.counters().refused(Reason::Cap), 3);
        // A tap of 5 costs 5.
        rig.hand.pass(ms(4 * 17));
        let answer = rig.answer(&packet(4, 66, vec![tap(ENTER, 5), tap(ENTER, 4)]));
        assert_eq!(answer.refusals.last(), Some(&refusal(66, Reason::Cap)));
        assert_eq!(rig.last(), Call::Taps { code: ENTER, count: 4 });
    }

    #[test]
    fn the_wheel_has_a_cap_of_its_own_and_text_over_its_cap_is_refused_whole() {
        let mut rig = Rig::on();
        let answer = rig.answer(&packet(1, 1, (0..31).map(|_| wheel(5, 5)).collect()));
        assert_eq!(answer.refusals, [refusal(31, Reason::Cap)]);
        let (nx, ny) = on_scale(5, 5);
        assert_eq!(rig.last(), Call::Wheel { dx: 0, dy: 120, nx, ny });
        assert_eq!(rig.gate.counters().wheel, 30);
        // The clicks are untouched.
        rig.answer(&packet(2, 32, vec![click(Button::Primary, true, 5, 5), click(Button::Primary, false, 5, 5)]));
        assert_eq!(rig.last(), button(Button::Primary, false, (nx, ny)));
        // 1,920 units of text, then one of 81 units when 80 are left, then one of 80.
        let line = "a".repeat(120);
        rig.answer(&packet(3, 34, vec![Event::Text(line.clone()); 8]));
        rig.answer(&packet(4, 42, vec![Event::Text(line); 8]));
        let answer = rig.answer(&packet(5, 50, vec![Event::Text("b".repeat(81)), Event::Text("c".repeat(80))]));
        assert_eq!(answer.refusals.last(), Some(&refusal(50, Reason::Cap)));
        assert_eq!(rig.last(), Call::Text(vec![u16::from(b'c'); 80]));
        assert_eq!(rig.gate.counters().text_chars, 2000);
    }

    #[test]
    fn moves_over_their_cap_are_skipped_and_the_next_packet_brings_the_place() {
        let mut rig = Rig::on();
        for pkt in 1..=61u32 {
            rig.answer(&Packet { place: Some((pkt as u16, 1)), ..packet(pkt, 1, vec![]) });
        }
        assert_eq!(rig.acts().len(), 60);
        assert_eq!(rig.gate.counters().moves_skipped, 1);
        // 240 a second: 5 ms later the same place goes.
        rig.hand.pass(ms(5));
        rig.answer(&Packet { place: Some((61, 1)), ..packet(62, 1, vec![]) });
        assert_eq!(rig.last(), move_to(on_scale(61, 1)));
    }

    #[test]
    fn more_than_500_packets_in_a_second_are_dropped_unread() {
        let mut rig = Rig::on();
        for pkt in 1..=500 {
            rig.answer(&packet(pkt, 1, vec![]));
        }
        assert_eq!(rig.send(&packet(501, 1, vec![tap(ENTER, 1)])), Outcome::Discarded(Discard::Flood));
        // Unread: even a bad one is a flood, not a bad packet.
        assert_eq!(rig.gate.handle(&[9; 30], rig.hand.now()), Outcome::Discarded(Discard::Flood));
        assert_eq!((rig.gate.counters().flood, rig.gate.counters().bad, rig.gate.counters().packets), (2, 0, 502));
        assert_eq!(rig.acts(), []);
        rig.hand.pass(ms(2));
        assert_eq!(rig.answer(&packet(502, 1, vec![tap(ENTER, 1)])).done, 1);
    }

    #[test]
    fn release_all_lets_go_of_every_button_then_every_key_newest_first_in_one_call() {
        let mut rig = Rig::on();
        let events = vec![
            down(LEFT_SHIFT),
            down(LEFT_CTRL),
            down(LEFT_ALT),
            click(Button::Secondary, true, 5, 5),
            click(Button::Primary, true, 5, 5),
        ];
        rig.answer(&Packet { buttons: 3, keys: vec![LEFT_CTRL, LEFT_SHIFT, LEFT_ALT], ..packet(1, 1, events) });
        assert_eq!(rig.gate.held(), (3, &[LEFT_SHIFT, LEFT_CTRL, LEFT_ALT][..]));
        let count = rig.acts().len();
        let answer = rig.answer(&packet(2, 6, vec![Event::Release]));
        assert_eq!(rig.acts()[count..], [release(3, &[LEFT_ALT, LEFT_CTRL, LEFT_SHIFT])]);
        assert_eq!((answer.buttons, answer.keys.len(), answer.done), (0, 0, 6));
        assert!(rig.gate.is_open() && rig.gate.is_on());
        assert_eq!(rig.gate.counters().releases(Trigger::Rel), 1);
        // A rel with nothing held sends nothing, and is never refused. Its cause is counted all
        // the same.
        let answer = rig.answer(&packet(3, 7, vec![Event::Release]));
        assert_eq!((answer.done, answer.refusals.len(), rig.acts().len()), (7, 0, count + 1));
        assert_eq!(rig.gate.counters().releases(Trigger::Rel), 2);
    }

    #[test]
    fn the_8th_bad_packet_of_an_epoch_ends_control() {
        let mut rig = Rig::on();
        rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
        let bad_frame = vec![9u8; 30];
        let bad_place = write_packet(&Packet { keys: vec![LEFT_CTRL], place: Some((1920, 0)), ..packet(2, 2, vec![]) });
        for round in 0..7 {
            let (bytes, fault) = if round % 2 == 0 { (&bad_frame, Fault::Frame) } else { (&bad_place, Fault::Place) };
            assert_eq!(rig.gate.handle(bytes, rig.hand.now()), Outcome::Discarded(Discard::Bad(fault)), "{round}");
        }
        // A stale packet is never bad, and doesn't count.
        assert_eq!(rig.send(&Packet { epoch: 9, ..packet(2, 2, vec![]) }), Outcome::Discarded(Discard::Stale));
        assert!(rig.gate.is_on());
        let Outcome::Ends(Ending::Protocol, Some(answer)) = rig.gate.handle(&bad_place, rig.hand.now()) else {
            panic!("control goes on");
        };
        assert_eq!(answer.keys.len(), 0);
        assert_eq!(rig.last(), release(0, &[LEFT_CTRL]));
        assert!(!rig.gate.is_on() && !rig.gate.is_live());
        assert_eq!(rig.send(&packet(3, 2, vec![tap(ENTER, 1)])), Outcome::Discarded(Discard::Off));
        assert_eq!(rig.gate.counters().bad, 8);
        // A new grant's epoch counts from 0 again.
        rig.gate.begin(2, Can::ALL, 2, W, H).unwrap();
        for _ in 0..7 {
            assert_eq!(rig.gate.handle(&bad_frame, rig.hand.now()), Outcome::Discarded(Discard::Bad(Fault::Frame)));
        }
        assert!(rig.gate.is_on());
    }

    #[test]
    fn the_grant_decides_which_kinds_go_and_ups_always_do() {
        let events = vec![
            click(Button::Primary, true, 5, 5),
            click(Button::Primary, false, 5, 5),
            wheel(5, 5),
            down(LEFT_CTRL),
            up(LEFT_CTRL),
            tap(ENTER, 1),
            Event::Char(0x61),
            Event::Text("hi".to_string()),
        ];
        let rows = [
            (Can { ptr: false, ..Can::ALL }, vec![1, 3]),
            (Can { key: false, ..Can::ALL }, vec![4, 6, 7]),
            (Can { txt: false, ..Can::ALL }, vec![8]),
            (Can::ALL, vec![]),
        ];
        for (can, refused) in rows {
            let mut rig = Rig::idle();
            rig.gate.begin(1, can, 1, W, H).unwrap();
            let answer = rig.answer(&packet(1, 1, events.clone()));
            let expected: Vec<Refusal> = refused.iter().map(|&event| refusal(event, Reason::Grant)).collect();
            assert_eq!(answer.refusals, expected, "{can:?}");
            assert_eq!(answer.done, 8);
            rig.gate.sink().assert_released();
        }
    }

    #[test]
    fn the_checks_refuse_with_their_reasons_and_set_the_blocked_flag() {
        let at = |found| {
            let mut rig = Rig::on();
            rig.sink().at = found;
            let events = vec![click(Button::Primary, true, 5, 5), wheel(5, 5)];
            let answer = rig.answer(&Packet { buttons: 1, ..packet(1, 1, events) });
            (answer.refusals.iter().map(|r| r.reason).collect::<Vec<_>>(), answer.blocked, rig.acts().len())
        };
        assert_eq!(at(Found::OtherDesktop), (vec![Reason::Desktop, Reason::Desktop], true, 0));
        assert_eq!(at(Found::Admin), (vec![Reason::Admin, Reason::Admin], true, 0));
        assert_eq!(at(Found::Unknown), (vec![Reason::Admin, Reason::Admin], true, 0));
        assert_eq!(at(Found::Own), (vec![Reason::Own, Reason::Own], false, 0));
        // Nothing at the place can't be told from a window Windows would drop the click for.
        assert_eq!(at(Found::NoWindow), (vec![Reason::Admin, Reason::Admin], true, 0));
        assert_eq!(at(Found::Normal), (vec![], false, 4));

        let keyboard = |found| {
            let mut rig = Rig::on();
            rig.sink().keyboard = found;
            let events = vec![down(LEFT_SHIFT), tap(ENTER, 1), Event::Char(0x61), Event::Text("a".to_string())];
            let answer = rig.answer(&packet(1, 1, events));
            (answer.refusals.iter().map(|r| r.reason).collect::<Vec<_>>(), answer.blocked, rig.acts().len())
        };
        assert_eq!(keyboard(Found::OtherDesktop), (vec![Reason::Desktop; 4], true, 0));
        assert_eq!(keyboard(Found::Admin), (vec![Reason::Admin; 4], true, 0));
        assert_eq!(keyboard(Found::Own), (vec![Reason::Own; 4], false, 0));
        assert_eq!(keyboard(Found::NoWindow), (vec![Reason::NoFocus; 4], false, 0));
        // The state lets go of the Shift the packet doesn't name: one more call.
        assert_eq!(keyboard(Found::Normal), (vec![], false, 5));
    }

    #[test]
    fn a_click_or_a_wheel_step_that_misses_its_aim_is_refused_after_its_move() {
        let mut rig = Rig::on();
        rig.sink().arrives = false;
        let answer = rig.answer(&packet(1, 1, vec![click(Button::Secondary, true, 9, 9), wheel(9, 9)]));
        assert_eq!(answer.refusals, [refusal(1, Reason::Aim), refusal(2, Reason::Aim)]);
        assert_eq!(rig.acts(), [move_to(on_scale(9, 9)), move_to(on_scale(9, 9))]);
        assert_eq!(rig.gate.counters().aim_off, 2);
        rig.gate.sink().assert_released();
    }

    #[test]
    fn what_windows_refuses_and_what_the_layout_lacks() {
        let mut rig = Rig::on();
        rig.sink().no_key.push(0x20ac);
        let answer = rig.answer(&packet(1, 1, vec![Event::Char(0x20ac), Event::Char(0x61)]));
        assert_eq!(answer.refusals, [refusal(1, Reason::NoKey)]);
        rig.sink().failing = true;
        let answer = rig.answer(&packet(2, 3, vec![tap(ENTER, 1), down(LEFT_CTRL), click(Button::Primary, true, 1, 1)]));
        assert_eq!(answer.refusals[1..], [refusal(3, Reason::Failed), refusal(4, Reason::Failed), refusal(5, Reason::Failed)]);
        assert_eq!(rig.gate.held(), (0, &[][..]));
    }

    #[test]
    fn text_waits_while_ctrl_alt_or_win_is_held_but_not_shift() {
        for (modifier, refused) in [(LEFT_CTRL, true), (LEFT_ALT, true), (LEFT_WIN, true), (LEFT_SHIFT, false)] {
            let mut rig = Rig::on();
            let events = vec![down(modifier), Event::Text("x".to_string()), up(modifier), Event::Text("y".to_string())];
            let answer = rig.answer(&packet(1, 1, events));
            let expected = if refused { vec![refusal(2, Reason::Mods)] } else { vec![] };
            assert_eq!(answer.refusals, expected, "{modifier:#04x}");
            assert_eq!(rig.last(), Call::Text(vec![u16::from(b'y')]));
        }
    }

    #[test]
    fn win_with_l_is_refused_and_a_character_key_knows_whether_shift_is_held() {
        let mut rig = Rig::on();
        let events = vec![down(LEFT_WIN), Event::Char(0x6c), Event::Char(0x4c), Event::Char(0x6b), up(LEFT_WIN), Event::Char(0x6c)];
        let answer = rig.answer(&packet(1, 1, events));
        assert_eq!(answer.refusals, [refusal(2, Reason::Lock), refusal(3, Reason::Lock)]);
        let chars: Vec<Call> = rig.acts().into_iter().filter(|call| matches!(call, Call::Char { .. })).collect();
        assert_eq!(chars, [Call::Char { unit: 0x6b, shift_held: false }, Call::Char { unit: 0x6c, shift_held: false }]);
        rig.answer(&Packet { keys: vec![LEFT_SHIFT], ..packet(2, 7, vec![down(LEFT_SHIFT), Event::Char(0x31)]) });
        assert_eq!(rig.last(), Call::Char { unit: 0x31, shift_held: true });
    }

    #[test]
    fn a_down_held_already_does_nothing_and_a_tap_of_a_held_modifier_goes_and_lets_go_of_it() {
        let mut rig = Rig::on();
        let events = vec![down(LEFT_CTRL), down(LEFT_CTRL), click(Button::Middle, true, 2, 2), click(Button::Middle, true, 2, 2)];
        let answer = rig.answer(&Packet { buttons: 4, keys: vec![LEFT_CTRL], ..packet(1, 1, events) });
        assert_eq!((answer.done, answer.refusals.len()), (4, 0));
        let place = on_scale(2, 2);
        assert_eq!(rig.acts(), [Call::Key { code: LEFT_CTRL, down: true }, move_to(place), button(Button::Middle, true, place)]);
        // A tap is applied as the design's table says, held or not. Its up lets go of the key, the
        // answer says so, and the up is read back as any other.
        let answer = rig.answer(&Packet { buttons: 4, keys: vec![LEFT_CTRL], ..packet(2, 5, vec![tap(LEFT_CTRL, 1)]) });
        assert_eq!(rig.last(), Call::Taps { code: LEFT_CTRL, count: 1 });
        assert_eq!((answer.done, answer.refusals.len(), answer.keys.len()), (5, 0, 0));
        assert_eq!(rig.gate.held(), (4, &[][..]));
        assert_eq!(rig.gate.next_tick(), Some(ms(1050)));
        rig.tick_at(ms(1050));
        assert_eq!(rig.acts().len(), 4);
        // A tap of a modifier that isn't held goes as a tap.
        rig.answer(&Packet { buttons: 4, ..packet(3, 6, vec![tap(LEFT_ALT, 1)]) });
        assert_eq!(rig.last(), Call::Taps { code: LEFT_ALT, count: 1 });
    }

    #[test]
    fn answers_carry_the_newest_8_refusals_of_the_last_second() {
        let mut rig = Rig::on();
        rig.sink().keyboard = Found::Admin;
        let answer = rig.answer(&packet(1, 1, (0..10).map(|_| tap(ENTER, 1)).collect()));
        let events: Vec<u32> = answer.refusals.iter().map(|r| r.event).collect();
        assert_eq!(events, (3..=10).collect::<Vec<_>>());
        rig.hand.pass(ms(1000));
        assert_eq!(rig.answer(&packet(2, 11, vec![])).refusals.len(), 8);
        rig.hand.pass(ms(1));
        assert_eq!(rig.answer(&packet(3, 11, vec![])).refusals, []);
        assert_eq!(rig.gate.counters().refused(Reason::Admin), 10);
        // A new epoch forgets them, even one still inside its second: its event numbers start
        // again, and an old number would name another event.
        let answer = rig.answer(&packet(4, 11, vec![tap(ENTER, 1)]));
        assert_eq!(answer.refusals.last(), Some(&refusal(11, Reason::Admin)));
        rig.gate.begin(1, Can::ALL, 2, W, H).unwrap();
        assert_eq!(rig.answer(&Packet { epoch: 2, ..packet(1, 1, vec![]) }).refusals, []);
    }

    #[test]
    fn the_state_lets_go_of_the_newest_press_first() {
        for (first, second) in [(LEFT_CTRL, LEFT_SHIFT), (LEFT_SHIFT, LEFT_CTRL)] {
            let mut rig = Rig::on();
            rig.answer(&Packet { keys: vec![LEFT_CTRL, LEFT_SHIFT], ..packet(1, 1, vec![down(first), down(second)]) });
            rig.answer(&packet(2, 3, vec![]));
            assert_eq!(rig.last(), release(0, &[second, first]));
        }
    }

    #[test]
    fn silence_and_the_packets_cap_count_from_a_packets_arrival_not_its_handling() {
        let mut rig = Rig::on();
        // A drag's down arrived at 1,000 ms and waited in the inbox: it is handled at 1,400 ms.
        let holding = Packet { buttons: 1, place: Some((10, 10)), ..packet(1, 1, vec![click(Button::Primary, true, 10, 10)]) };
        rig.hand.set(ms(1400));
        assert!(matches!(rig.gate.handle(&write_packet(&holding), ms(1000)), Outcome::Answered(_)));
        assert_eq!(rig.gate.next_tick(), Some(ms(1500)));
        assert!(rig.tick_at(ms(1500)).answer.is_some());
        assert_eq!(rig.last(), release(1, &[]));
        // 500 packets arrived at 2,000 ms. The one that arrived 2 ms after them has its token,
        // though the clock still says 2,000 ms when it is handled.
        rig.hand.set(ms(2000));
        for pkt in 2..=501 {
            assert!(matches!(rig.gate.handle(&write_packet(&packet(pkt, 2, vec![])), ms(2000)), Outcome::Answered(_)), "{pkt}");
        }
        let late = write_packet(&packet(502, 2, vec![]));
        assert_eq!(rig.gate.handle(&late, ms(2000)), Outcome::Discarded(Discard::Flood));
        assert!(matches!(rig.gate.handle(&late, ms(2002)), Outcome::Answered(_)));
    }

    #[test]
    fn the_end_of_the_8_s_stuck_window_is_told_in_an_answer_of_its_own() {
        let mut rig = Rig::on();
        rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
        rig.sink().held_at_pc = (0, vec![LEFT_CTRL]);
        rig.answer(&packet(2, 2, vec![Event::Release]));
        rig.tick_at(ms(1050));
        assert!(rig.tick_at(ms(1100)).answer.expect("the flag is set").stuck);
        assert_eq!(rig.gate.next_tick(), Some(ms(9100)));
        assert_eq!(rig.tick_at(ms(9099)).answer, None);
        assert!(!rig.tick_at(ms(9100)).answer.expect("the flag is cleared").stuck);
        assert_eq!(rig.gate.next_tick(), None);
    }

    #[test]
    fn an_owed_release_sets_no_stuck_for_2_s_then_sets_it() {
        // Owed at 1 s, with an admin window in front.
        let mut rig = Rig::owing_ctrl();
        assert!(!rig.answer(&packet(3, 3, vec![])).stuck);
        // The tries every 250 ms send nothing and say nothing.
        for at in (1250..=2750).step_by(250) {
            assert_eq!(rig.tick_at(ms(at)).answer, None, "{at}");
        }
        assert_eq!(rig.gate.next_tick(), Some(ms(3000)));
        assert_eq!(rig.tick_at(ms(2999)).answer, None);
        assert!(rig.tick_at(ms(3000)).answer.expect("the note is told").stuck);
        assert!(rig.answer(&packet(4, 3, vec![])).stuck);
        // A try that counts clears it.
        rig.sink().readable = Readable::Yes;
        assert!(!rig.tick_at(ms(3250)).answer.expect("the note ends").stuck);
        assert_eq!(rig.gate.owed(), (0, vec![]));
    }

    #[test]
    fn an_owed_release_off_the_normal_desktop_sets_stuck_at_once() {
        for (reach, readable) in [
            (Reach::Normal, Readable::OtherDesktop),
            (Reach::Normal, Readable::Secure),
            (Reach::Full, Readable::OtherDesktop),
        ] {
            let mut rig = Rig::on_at(reach);
            rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
            rig.sink().readable = readable;
            // The state's release, with Windows locked or asking.
            assert!(rig.answer(&packet(2, 2, vec![])).stuck, "{reach:?} {readable:?}");
            assert_eq!(rig.gate.owed().1.to_vec(), [LEFT_CTRL], "{reach:?} {readable:?}");
        }
        // Owed quietly, then Windows locks: the next try tells it, before the 2 s.
        let mut rig = Rig::owing_ctrl();
        rig.sink().readable = Readable::OtherDesktop;
        assert!(rig.tick_at(ms(1250)).answer.expect("the note is told").stuck);
    }

    #[test]
    fn a_key_read_down_twice_still_sets_stuck_for_8_s() {
        for reach in [Reach::Normal, Reach::Full] {
            let mut rig = Rig::on_at(reach);
            rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
            rig.sink().held_at_pc = (0, vec![LEFT_CTRL]);
            rig.answer(&packet(2, 2, vec![Event::Release]));
            // Read down at 1,050 ms: the up goes again. Read down again at 1,100 ms: stuck.
            assert!(!rig.tick_at(ms(1050)).answer.expect("the up went again").stuck, "{reach:?}");
            assert!(rig.tick_at(ms(1100)).answer.expect("the flag is set").stuck, "{reach:?}");
            assert_eq!(rig.gate.counters().stuck, 1, "{reach:?}");
            rig.hand.set(ms(9099));
            assert!(rig.answer(&packet(3, 3, vec![])).stuck, "{reach:?}");
            assert!(!rig.tick_at(ms(9100)).answer.expect("the flag is cleared").stuck, "{reach:?}");
        }
    }

    #[test]
    fn under_full_an_admin_window_takes_clicks_and_keys() {
        let mut rig = Rig::on_at(Reach::Full);
        rig.sink().at = Found::Admin;
        rig.sink().keyboard = Found::Admin;
        rig.sink().readable = Readable::Admin;
        let place = on_scale(5, 5);
        let answer = rig.answer(&packet(
            1,
            1,
            vec![click(Button::Primary, true, 5, 5), click(Button::Primary, false, 5, 5), tap(ENTER, 1), wheel(5, 5)],
        ));
        assert_eq!(answer.refusals, []);
        assert!(!answer.blocked && !answer.stuck);
        assert_eq!(
            rig.acts(),
            [
                move_to(place),
                button(Button::Primary, true, place),
                button(Button::Primary, false, place),
                Call::Taps { code: ENTER, count: 1 },
                move_to(place),
                Call::Wheel { dx: 0, dy: 120, nx: place.0, ny: place.1 },
            ]
        );
        // The up is read back, as a read with an admin window in front is believed: nothing owed.
        assert_eq!(rig.gate.owed(), (0, vec![]));
        // An unknown level, and no window at a place, pass too.
        rig.sink().at = Found::Unknown;
        rig.sink().keyboard = Found::Unknown;
        assert_eq!(rig.answer(&packet(2, 5, vec![click(Button::Secondary, true, 9, 9), tap(ESCAPE, 1)])).refusals, []);
        // The same under normal is refused, as in stage 2.
        let mut rig = Rig::on();
        rig.sink().at = Found::Admin;
        rig.sink().keyboard = Found::Admin;
        let answer = rig.answer(&packet(1, 1, vec![click(Button::Primary, true, 5, 5), tap(ENTER, 1)]));
        assert_eq!(answer.refusals, [refusal(1, Reason::Admin), refusal(2, Reason::Admin)]);
        assert!(answer.blocked);
    }

    #[test]
    fn under_full_another_desktop_takes_input_only_where_the_thread_stands() {
        let mut rig = Rig::on_at(Reach::Full);
        rig.sink().at = Found::Secure;
        rig.sink().keyboard = Found::Secure;
        rig.sink().readable = Readable::Secure;
        let answer = rig.answer(&packet(1, 1, vec![click(Button::Primary, true, 5, 5), tap(ENTER, 1)]));
        assert_eq!(answer.refusals, []);
        rig.sink().at = Found::OtherDesktop;
        rig.sink().keyboard = Found::OtherDesktop;
        let answer = rig.answer(&packet(2, 3, vec![click(Button::Secondary, true, 5, 5), tap(ENTER, 1)]));
        assert_eq!(answer.refusals, [refusal(3, Reason::Desktop), refusal(4, Reason::Desktop)]);
        assert!(answer.blocked);
        // RigWake's own window stays `own`. The answer still carries the refusals of the last second.
        rig.sink().at = Found::Own;
        rig.sink().keyboard = Found::Own;
        let answer = rig.answer(&packet(3, 5, vec![click(Button::Secondary, true, 5, 5), tap(ENTER, 1)]));
        assert_eq!(answer.refusals[2..], [refusal(5, Reason::Own), refusal(6, Reason::Own)]);
    }

    #[test]
    fn under_full_the_refusal_while_owed_says_owed() {
        for (reach, reason) in [(Reach::Normal, Reason::Admin), (Reach::Full, Reason::Owed)] {
            let mut rig = Rig::on_at(reach);
            rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
            // The keyboard's check passes, but the read can't count: Windows is locked for it.
            rig.sink().readable = Readable::OtherDesktop;
            let events = vec![
                Event::Release,
                tap(ENTER, 1),
                wheel(5, 5),
                click(Button::Secondary, true, 5, 5),
                click(Button::Middle, true, 5, 5),
                Event::Char(u16::from(b'a')),
            ];
            let answer = rig.answer(&packet(2, 2, events));
            let refused: Vec<Refusal> = (3..=7).map(|event| refusal(event, reason)).collect();
            assert_eq!(answer.refusals, refused, "{reach:?}");
            assert_eq!(rig.gate.counters().refused(reason), 5, "{reach:?}");
        }
    }

    #[test]
    fn the_seventh_press_of_ctrl_or_alt_in_a_second_is_refused_and_a_release_never() {
        let events = || {
            vec![
                down(LEFT_CTRL),
                tap(LEFT_ALT, 1),
                tap(LEFT_ALT, 4),
                // The seventh.
                down(LEFT_ALT),
                // Ctrl's up goes; Alt's, never held, is not sent.
                up(LEFT_CTRL),
                up(LEFT_ALT),
                // Other keys keep the presses' cap only.
                down(LEFT_SHIFT),
            ]
        };
        let mut rig = Rig::on_at(Reach::Full);
        let answer = rig.answer(&Packet { keys: vec![LEFT_SHIFT], ..packet(1, 1, events()) });
        assert_eq!(answer.refusals, [refusal(4, Reason::Cap)]);
        assert_eq!(
            rig.acts(),
            [
                Call::Key { code: LEFT_CTRL, down: true },
                Call::Taps { code: LEFT_ALT, count: 1 },
                Call::Taps { code: LEFT_ALT, count: 4 },
                Call::Key { code: LEFT_CTRL, down: false },
                Call::Key { code: LEFT_SHIFT, down: true },
            ]
        );
        // A tap of two Ctrls wants two tokens; one comes back every 1/6 s.
        rig.hand.pass(ms(167));
        let answer = rig.answer(&Packet { keys: vec![LEFT_SHIFT], ..packet(2, 8, vec![tap(LEFT_CTRL, 2), tap(LEFT_CTRL, 1)]) });
        assert_eq!(answer.refusals, [refusal(4, Reason::Cap), refusal(8, Reason::Cap)]);
        assert_eq!(rig.last(), Call::Taps { code: LEFT_CTRL, count: 1 });
        // Under normal the same presses all go: only the presses' cap counts.
        let mut rig = Rig::on();
        let answer = rig.answer(&Packet { keys: vec![LEFT_SHIFT], ..packet(1, 1, events()) });
        assert_eq!(answer.refusals, []);
        assert_eq!(rig.acts().len(), 7);
    }

    #[test]
    fn a_reach_holds_from_the_next_epoch() {
        let mut rig = Rig::on();
        rig.sink().keyboard = Found::Admin;
        rig.gate.set_reach(Reach::Full);
        // This epoch keeps normal.
        assert_eq!(rig.gate.reach(), Reach::Normal);
        assert_eq!(rig.answer(&packet(1, 1, vec![tap(ENTER, 1)])).refusals, [refusal(1, Reason::Admin)]);
        rig.gate.begin(1, Can::ALL, 2, W, H).unwrap();
        assert_eq!(rig.gate.reach(), Reach::Full);
        let next = Packet { epoch: 2, ..packet(1, 1, vec![tap(ENTER, 1)]) };
        assert_eq!(rig.answer(&next).refusals, []);
        // And back, from the epoch after.
        rig.gate.set_reach(Reach::Normal);
        rig.gate.begin(2, Can::ALL, 1, W, H).unwrap();
        assert_eq!(rig.gate.reach(), Reach::Normal);
    }

    #[test]
    fn an_up_whose_read_cant_count_is_owed_at_once_so_the_owed_rule_holds_in_the_same_packet() {
        let rows = [(up(LEFT_CTRL), wheel(5, 5)), (Event::Release, click(Button::Secondary, true, 5, 5))];
        for (first, then) in rows {
            let mut rig = Rig::on();
            rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
            rig.sink().readable = Readable::Admin;
            let answer = rig.answer(&packet(2, 2, vec![first.clone(), then]));
            assert_eq!(answer.refusals, [refusal(3, Reason::Admin)], "{first:?}");
            // Owed for a moment on the normal desktop: the note waits 2 s.
            assert!(!answer.stuck, "{first:?}");
            assert_eq!(rig.gate.owed().1.to_vec(), [LEFT_CTRL], "{first:?}");
            assert_eq!(rig.acts().len(), 2, "{:?}", rig.acts());
        }
        // The state's release too, with Windows locked.
        let mut rig = Rig::on();
        rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
        rig.sink().readable = Readable::OtherDesktop;
        assert!(rig.answer(&packet(2, 2, vec![])).stuck);
        assert_eq!(rig.gate.owed().1.to_vec(), [LEFT_CTRL]);
    }

    #[test]
    fn keys_and_text_wait_while_a_key_is_owed_even_when_the_window_with_the_keyboard_passes() {
        // The keyboard's check finds an ordinary window, but the read still can't count: the two
        // reads disagree for a moment.
        let mut rig = Rig::owing_ctrl();
        let events = vec![Event::Text("x".to_string()), tap(ENTER, 1), Event::Char(0x61), down(LEFT_SHIFT)];
        let answer = rig.answer(&packet(3, 3, events));
        let refused: Vec<Refusal> = (3..=6).map(|event| refusal(event, Reason::Admin)).collect();
        assert_eq!(answer.refusals, refused);
        assert_eq!(rig.acts().len(), 2, "{:?}", rig.acts());
    }

    #[test]
    fn a_tap_that_fails_part_way_has_its_key_read_back_and_let_go() {
        let mut rig = Rig::on();
        rig.sink().half_taps = true;
        let answer = rig.answer(&packet(1, 1, vec![tap(ENTER, 3)]));
        assert_eq!(answer.refusals, [refusal(1, Reason::Failed)]);
        assert_eq!(rig.gate.sink().held(), (0, &[ENTER][..]));
        assert_eq!(rig.gate.next_tick(), Some(ms(1050)));
        rig.tick_at(ms(1050));
        assert_eq!(rig.last(), release(0, &[ENTER]));
        rig.gate.sink().assert_released();
    }

    #[test]
    fn an_epoch_starts_only_with_numbers_that_cant_bring_old_events_back() {
        let mut rig = Rig::on();
        rig.answer(&packet(1, 1, vec![tap(ENTER, 1)]));
        rig.gate.suspend(Trigger::Pause);
        // Control back with the epoch in force: the phone's resent events 1 on would go again.
        assert!(rig.gate.begin(1, Can::ALL, 1, W, H).is_err());
        assert!(!rig.gate.is_on() && !rig.gate.is_open() && !rig.gate.is_live());
        assert_eq!(rig.send(&packet(1, 1, vec![tap(ENTER, 1)])), Outcome::Discarded(Discard::Off));
        assert_eq!(rig.acts(), [Call::Taps { code: ENTER, count: 1 }]);
        // Epoch 0, and a grant below the one before.
        assert!(rig.gate.begin(2, Can::ALL, 0, W, H).is_err());
        assert!(rig.gate.begin(0, Can::ALL, 5, W, H).is_err());
        // A new grant may start at 1 again: epochs start at 1 in each session, and the gate
        // outlives a session. Within a grant each epoch is above the one before.
        assert!(rig.gate.begin(2, Can::ALL, 1, W, H).is_ok());
        assert!(rig.gate.begin(2, Can::ALL, 2, W, H).is_ok());
        assert!(rig.gate.begin(2, Can::ALL, 2, W, H).is_err());
        assert!(!rig.gate.is_on());
    }

    #[test]
    fn each_grants_owed_ups_keep_their_own_60_s_and_their_own_late_line() {
        // Grant 1 ends with Ctrl owed.
        let mut rig = Rig::owing_ctrl();
        rig.gate.end(Trigger::Ended);
        // Grant 2 owes the primary button too, while grant 1's 60 s run. Only that button passes
        // while a key is owed.
        rig.gate.begin(2, Can::ALL, 2, W, H).unwrap();
        rig.answer(&Packet { epoch: 2, buttons: 1, ..packet(1, 1, vec![click(Button::Primary, true, 5, 5)]) });
        rig.answer(&Packet { epoch: 2, ..packet(2, 2, vec![Event::Release]) });
        rig.tick_at(ms(1100));
        assert_eq!((rig.gate.owed().0, rig.gate.owed().1.to_vec()), (1, vec![LEFT_CTRL]));
        // Grant 1's key is given up 60 s after its grant ended; grant 2's button waits for its own.
        let mut at = 1100;
        let given_up = loop {
            at += 250;
            if let Some(given_up) = rig.tick_at(ms(at)).given_up {
                break given_up;
            }
            assert!(at < 70_000, "grant 1's key was never given up");
        };
        assert_eq!(given_up, GivenUp { grant: 1, count: 1, stuck: 0 });
        assert!(at - 1050 >= 60_000 && at - 1050 < 60_250, "{at}");
        assert_eq!((rig.gate.owed().0, rig.gate.owed().1.to_vec()), (1, vec![]));
        rig.gate.end(Trigger::Ended);
        let ended = at;
        let given_up = loop {
            at += 250;
            if let Some(given_up) = rig.tick_at(ms(at)).given_up {
                break given_up;
            }
            assert!(at < ended + 70_000, "grant 2's button was never given up");
        };
        assert_eq!(given_up, GivenUp { grant: 2, count: 1, stuck: 0 });
        assert_eq!((rig.gate.owed().0, rig.gate.owed().1.to_vec()), (0, vec![]));
    }

    #[test]
    fn win_with_the_key_at_l_is_refused_on_any_layout() {
        let mut rig = Rig::on();
        rig.sink().lock_units = vec![0x0434];
        let events = vec![down(LEFT_WIN), Event::Char(0x0434), up(LEFT_WIN), Event::Char(0x0434)];
        let answer = rig.answer(&packet(1, 1, events));
        assert_eq!(answer.refusals, [refusal(2, Reason::Lock)]);
        let chars: Vec<Call> = rig.acts().into_iter().filter(|call| matches!(call, Call::Char { .. })).collect();
        assert_eq!(chars, [Call::Char { unit: 0x0434, shift_held: false }]);
        assert_eq!(rig.gate.counters().refused(Reason::Lock), 1);
    }

    /// A packet that does a bit of everything, from holding Ctrl to letting it go.
    fn busy_packet() -> Packet {
        let events = vec![
            down(LEFT_CTRL),
            click(Button::Primary, true, 30, 40),
            tap(ENTER, 2),
            wheel(30, 40),
            Event::Char(0x7a),
            click(Button::Primary, false, 30, 40),
            up(LEFT_CTRL),
            Event::Text("ok".to_string()),
            down(LEFT_ALT),
        ];
        Packet { place: Some((31, 41)), keys: vec![LEFT_ALT], ..packet(1, 1, events) }
    }

    #[test]
    fn a_stop_anywhere_in_a_packet_is_followed_by_ups_only() {
        // The reads of the mark for the whole packet, with no stop.
        let count = StopScript::new(u64::MAX, 1);
        let mut free = Rig::on_with(Some(count.clone()));
        free.answer(&busy_packet());
        let reads = count.reads();
        // One before each of the 9 events, and one before each of the 10 calls that act: the
        // key down, the click's move and button, the tap, the wheel's move and step, the
        // character, the text, Alt's down and the state's move.
        assert_eq!(reads, 9 + 10);
        assert_eq!(free.acts().iter().filter(|call| !call.is_up()).count(), 10);
        assert!(free.gate.sink().a_read_before_each_act(), "{:?}", free.gate.sink().calls);
        for raise_at in 0..=reads {
            let stop = StopScript::new(raise_at, 1);
            let mut rig = Rig::on_with(Some(stop.clone()));
            let outcome = rig.send(&busy_packet());
            assert!(rig.gate.sink().ups_only_after_stop(), "stop at read {raise_at}: {:?}", rig.acts());
            if raise_at < reads {
                assert!(matches!(outcome, Outcome::Ends(Ending::Stopped, Some(_))), "stop at read {raise_at}: {outcome:?}");
                rig.gate.sink().assert_released();
                assert!(!rig.gate.is_on());
                // Nothing more is handled.
                assert_eq!(rig.send(&packet(2, 1, vec![tap(ENTER, 1)])), Outcome::Discarded(Discard::Off));
            }
        }
    }

    #[test]
    fn a_stop_during_a_silence_release_or_at_its_end_leaves_nothing_injected() {
        let holding = Packet { buttons: 1, keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL), click(Button::Primary, true, 3, 3)]) };
        let count = StopScript::new(u64::MAX, 1);
        let mut free = Rig::on_with(Some(count.clone()));
        free.answer(&holding);
        let before = count.reads();
        for raise_at in before..before + 6 {
            let stop = StopScript::new(raise_at, 1);
            let mut rig = Rig::on_with(Some(stop.clone()));
            rig.answer(&holding);
            rig.tick_at(ms(1500));
            rig.send(&packet(2, 3, vec![tap(ENTER, 1), click(Button::Primary, true, 3, 3)]));
            rig.tick_at(ms(3000));
            assert!(stop.seen(), "{raise_at}");
            assert!(rig.gate.sink().ups_only_after_stop(), "stop at read {raise_at}: {:?}", rig.acts());
            rig.gate.sink().assert_released();
        }
    }

    #[test]
    fn a_stop_while_control_is_on_is_seen_by_the_next_tick_which_lets_go() {
        // Raised by another thread from the third read on: the packet's two reads see nothing.
        let stop = StopScript::new(2, 1);
        let mut rig = Rig::on_with(Some(stop.clone()));
        rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
        assert_eq!(stop.reads(), 2);
        let ticked = rig.tick_at(ms(1100));
        assert_eq!(ticked.ending, Some(Ending::Stopped));
        assert!(ticked.answer.is_some());
        assert_eq!(rig.last(), release(0, &[LEFT_CTRL]));
        // A stopped grant never comes back: the gate ends it itself.
        assert!(!rig.gate.is_on() && !rig.gate.is_live());
        assert!(rig.gate.sink().ups_only_after_stop());
        // A grant numbered above the mark is not stopped by it.
        let mut later = Rig::with(Some(StopScript::new(0, 1)));
        later.gate.begin(2, Can::ALL, 1, W, H).unwrap();
        later.answer(&packet(1, 1, vec![tap(ENTER, 1)]));
        assert_eq!(later.last(), Call::Taps { code: ENTER, count: 1 });
        assert_eq!(later.tick_at(ms(1100)).ending, None);
        assert!(later.gate.is_on());
    }

    #[test]
    fn a_release_whose_read_cant_count_is_owed_and_a_try_that_counts_clears_it() {
        let mut rig = Rig::owing_ctrl();
        // Owed for less than 2 s on the normal desktop: the answers say nothing yet.
        assert!(!rig.answer(&packet(3, 3, vec![])).stuck);
        // Tried every 250 ms: while the read can't count, nothing is sent.
        rig.tick_at(ms(1300));
        assert_eq!(rig.acts(), [Call::Key { code: LEFT_CTRL, down: true }, release(0, &[LEFT_CTRL])]);
        // The read counts again and the key still reads as down: the up goes once more.
        rig.sink().readable = Readable::Yes;
        rig.sink().held_at_pc = (0, vec![LEFT_CTRL]);
        rig.tick_at(ms(1550));
        assert_eq!(rig.last(), release(0, &[LEFT_CTRL]));
        assert_eq!(rig.gate.owed(), (0, vec![]));
        // 50 ms later it still reads as down: one stuck key is counted, and shown for 8 s.
        rig.tick_at(ms(1600));
        assert_eq!(rig.gate.counters().stuck, 1);
        assert_eq!(rig.acts().len(), 3);
        rig.hand.set(ms(9599));
        assert!(rig.answer(&packet(4, 3, vec![])).stuck);
        rig.hand.set(ms(9600));
        assert!(!rig.answer(&packet(5, 3, vec![])).stuck);
    }

    #[test]
    fn a_release_read_back_as_up_is_done_with() {
        let mut rig = Rig::on();
        rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
        rig.answer(&packet(2, 2, vec![Event::Release]));
        rig.tick_at(ms(1050));
        assert_eq!(rig.gate.owed(), (0, vec![]));
        assert_eq!(rig.acts().len(), 2);
        assert_eq!(rig.gate.counters().stuck, 0);
        assert_eq!(rig.gate.next_tick(), None);
    }

    #[test]
    fn a_release_still_read_as_down_goes_once_more_then_counts_as_stuck() {
        let mut rig = Rig::on();
        rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
        rig.sink().held_at_pc = (0, vec![LEFT_CTRL]);
        rig.answer(&packet(2, 2, vec![Event::Release]));
        let ticked = rig.tick_at(ms(1050));
        assert_eq!(rig.acts()[1..], [release(0, &[LEFT_CTRL]), release(0, &[LEFT_CTRL])]);
        assert!(ticked.answer.is_some());
        rig.tick_at(ms(1100));
        assert_eq!((rig.gate.counters().stuck, rig.acts().len()), (1, 3));
        assert!(rig.answer(&packet(3, 3, vec![])).stuck);
    }

    #[test]
    fn a_key_event_tries_the_owed_list_first_so_its_up_goes_before_the_key() {
        let mut rig = Rig::owing_ctrl();
        rig.sink().readable = Readable::Yes;
        rig.sink().held_at_pc = (0, vec![LEFT_CTRL]);
        rig.answer(&packet(3, 3, vec![tap(ENTER, 1)]));
        let acts = rig.acts();
        assert_eq!(acts[acts.len() - 2..], [release(0, &[LEFT_CTRL]), Call::Taps { code: ENTER, count: 1 }]);
        assert_eq!(rig.gate.owed(), (0, vec![]));
    }

    #[test]
    fn with_a_key_owed_and_no_read_that_counts_only_the_primary_click_passes() {
        let mut rig = Rig::owing_ctrl();
        let events = vec![
            wheel(5, 5),
            click(Button::Secondary, true, 5, 5),
            click(Button::Middle, true, 5, 5),
            click(Button::Primary, true, 5, 5),
            click(Button::Primary, false, 5, 5),
        ];
        let answer = rig.answer(&packet(3, 3, events));
        assert_eq!(answer.refusals, [refusal(3, Reason::Admin), refusal(4, Reason::Admin), refusal(5, Reason::Admin)]);
        let place = on_scale(5, 5);
        assert_eq!(rig.acts()[2..], [move_to(place), button(Button::Primary, true, place), button(Button::Primary, false, place)]);
        // Owed for less than 2 s: no note yet.
        assert!(!answer.stuck);
    }

    #[test]
    fn a_button_pressed_again_is_no_longer_owed() {
        // A key can't be pressed again while it is owed: keys wait for a try that counts. The
        // primary button can.
        let mut rig = Rig::on();
        rig.answer(&Packet { buttons: 1, ..packet(1, 1, vec![click(Button::Primary, true, 5, 5)]) });
        rig.sink().readable = Readable::Admin;
        rig.answer(&packet(2, 2, vec![Event::Release]));
        assert_eq!(rig.gate.owed(), (1, vec![]));
        rig.answer(&Packet { buttons: 1, ..packet(3, 3, vec![click(Button::Primary, true, 5, 5)]) });
        assert_eq!(rig.gate.owed(), (0, vec![]));
        assert_eq!(rig.gate.held(), (1, &[][..]));
        // A read that counts later finds it down, but the helper holds it now: no up goes.
        rig.sink().readable = Readable::Yes;
        rig.tick_at(ms(1400));
        assert_eq!(rig.last(), button(Button::Primary, true, on_scale(5, 5)));
    }

    #[test]
    fn the_60_s_run_only_on_the_normal_desktop_after_the_grant_ends_then_the_rest_is_given_up() {
        let mut rig = Rig::owing_ctrl();
        // While the grant stands the list is kept, however long.
        let mut at = 1050;
        while at < 70_000 {
            at += 250;
            assert_eq!(rig.tick_at(ms(at)).given_up, None);
        }
        rig.gate.end(Trigger::Ended);
        // Windows is locked: the 60 s stand still for two minutes of tries.
        rig.sink().readable = Readable::OtherDesktop;
        let ended = at;
        while at < ended + 120_000 {
            at += 250;
            assert_eq!(rig.tick_at(ms(at)).given_up, None);
        }
        assert_eq!(rig.gate.owed(), (0, vec![LEFT_CTRL]));
        // Unlocked, with an admin window in front: the 60 s run.
        rig.sink().readable = Readable::Admin;
        let unlocked = at;
        let given_up = loop {
            at += 250;
            if let Some(given_up) = rig.tick_at(ms(at)).given_up {
                break given_up;
            }
            assert!(at < unlocked + 70_000, "never given up");
        };
        assert_eq!(at - unlocked, 60_000);
        assert_eq!(given_up, GivenUp { grant: 1, count: 1, stuck: 0 });
        assert_eq!(rig.gate.owed(), (0, vec![]));
        assert_eq!(rig.acts().len(), 2);
        // Said once only.
        assert_eq!(rig.tick_at(ms(at + 250)), Ticked::default());
        assert_eq!(rig.gate.next_tick(), None);
    }

    #[test]
    fn a_late_try_that_still_reads_a_key_down_is_counted_in_the_late_line() {
        let mut rig = Rig::owing_ctrl();
        rig.hand.set(ms(2000));
        rig.gate.end(Trigger::Ended);
        rig.sink().readable = Readable::Yes;
        rig.sink().held_at_pc = (0, vec![LEFT_CTRL]);
        let ticked = rig.tick_at(ms(2250));
        assert_eq!(rig.last(), release(0, &[LEFT_CTRL]));
        assert_eq!(ticked.given_up, Some(GivenUp { grant: 1, count: 0, stuck: 1 }));
        assert_eq!(ticked.answer, None, "no grant: nobody to tell");
        assert_eq!(rig.tick_at(ms(2300)).given_up, None);
        assert_eq!(rig.gate.counters().stuck, 1);
    }

    #[test]
    fn an_owed_list_emptied_late_with_nothing_to_say_writes_no_line() {
        let mut rig = Rig::owing_ctrl();
        rig.gate.end(Trigger::Ended);
        rig.sink().readable = Readable::Yes;
        assert_eq!(rig.gate.try_now(), Ticked::default());
        assert_eq!(rig.gate.owed(), (0, vec![]));
    }

    #[test]
    fn the_counters_are_taken_once() {
        let mut rig = Rig::on();
        rig.answer(&packet(1, 1, vec![tap(ENTER, 1), Event::Text("\u{e9}t\u{e9}".to_string())]));
        let counters = rig.gate.take_counters();
        assert_eq!((counters.packets, counters.keys, counters.text_chars), (1, 1, 3));
        assert_eq!(rig.gate.counters(), &Counters::default());
        assert_eq!(Trigger::ALL.map(Trigger::name), ["silence", "rel", "epoch", "ended", "not_live", "pause", "link", "quit", "failure"]);
    }

    /// Grant 1 suspended by the phone's `pause` at 1 s, then back at 5 s on epoch 2 with the
    /// return's half second.
    fn returned() -> Rig {
        let mut rig = Rig::on();
        rig.gate.suspend(Trigger::Pause);
        rig.hand.set(ms(5_000));
        rig.gate.begin_with(1, Can::ALL, 2, W, H, ms(500)).unwrap();
        rig
    }

    /// A packet of epoch 2, as `packet` makes them.
    fn packet_2(pkt: u32, first: u32, events: Vec<Event>) -> Packet {
        Packet { epoch: 2, ..packet(pkt, first, events) }
    }

    #[test]
    fn after_the_return_presses_and_keys_wait_half_a_second_and_moves_pass() {
        let mut rig = returned();
        let before = rig.acts().len();
        // The first good packet comes 300 ms after the epoch began: the half second runs from it.
        rig.hand.set(ms(5_300));
        let events = vec![
            click(Button::Primary, true, 10, 10),
            click(Button::Primary, false, 10, 10),
            down(LEFT_SHIFT),
            up(LEFT_SHIFT),
            tap(ENTER, 1),
            Event::Char(0x61),
            Event::Text("a".to_string()),
            wheel(10, 10),
        ];
        let answer = rig.answer(&Packet { place: Some((50, 60)), ..packet_2(1, 1, events) });
        let waited: Vec<Refusal> = [1, 3, 5, 6, 7, 8].into_iter().map(|event| refusal(event, Reason::Wait)).collect();
        assert_eq!(answer.refusals, waited);
        // Only the move went.
        assert_eq!(rig.acts()[before..], [move_to(on_scale(50, 60))]);
        // A move passes at once; a key is still refused 1 ms before the end.
        rig.hand.set(ms(5_799));
        let answer = rig.answer(&Packet { place: Some((70, 80)), ..packet_2(2, 9, vec![tap(ENTER, 1)]) });
        assert_eq!(answer.refusals.last(), Some(&refusal(9, Reason::Wait)));
        assert_eq!(rig.last(), move_to(on_scale(70, 80)));
        // From 500 ms after the first good packet, everything goes.
        rig.hand.set(ms(5_800));
        let answer = rig.answer(&Packet { buttons: 1, ..packet_2(3, 10, vec![tap(ENTER, 1), click(Button::Primary, true, 70, 80)]) });
        assert!(!answer.refusals.iter().any(|refusal| refusal.event >= 10), "{answer:?}");
        let place = on_scale(70, 80);
        let acts = rig.acts();
        assert_eq!(acts[acts.len() - 3..], [Call::Taps { code: ENTER, count: 1 }, move_to(place), button(Button::Primary, true, place)]);
        assert_eq!(rig.gate.counters().refused(Reason::Wait), 7);
        // An epoch begun with no wait has none: a size change, a prompt gone.
        let mut rig = Rig::on();
        assert_eq!(rig.answer(&packet(1, 1, vec![tap(ENTER, 1)])).refusals, []);
        assert_eq!(rig.last(), Call::Taps { code: ENTER, count: 1 });
    }

    #[test]
    fn the_wait_runs_from_the_first_good_packet_not_the_epochs_start() {
        let mut rig = returned();
        // Another epoch's packet and nothing else for 2 s: the wait has not started.
        assert_eq!(rig.send(&packet(9, 1, vec![tap(ENTER, 1)])), Outcome::Discarded(Discard::Stale));
        rig.hand.set(ms(7_000));
        assert_eq!(rig.answer(&packet_2(1, 1, vec![tap(ENTER, 1)])).refusals, [refusal(1, Reason::Wait)]);
        rig.hand.set(ms(7_499));
        assert_eq!(rig.answer(&packet_2(2, 2, vec![tap(ENTER, 1)])).refusals.last(), Some(&refusal(2, Reason::Wait)));
        rig.hand.set(ms(7_500));
        rig.answer(&packet_2(3, 3, vec![tap(ENTER, 1)]));
        assert_eq!(rig.last(), Call::Taps { code: ENTER, count: 1 });
    }

    #[test]
    fn a_new_epoch_inside_the_wait_keeps_what_is_left_of_it() {
        let mut rig = returned();
        rig.hand.set(ms(5_100));
        rig.answer(&packet_2(1, 1, vec![]));
        // A size change 200 ms in: its epoch has no wait of its own, and keeps the 300 ms left,
        // from its own first good packet.
        rig.hand.set(ms(5_300));
        rig.gate.begin(1, Can::ALL, 3, W, H).unwrap();
        rig.hand.set(ms(5_400));
        let epoch_3 = |pkt, first, events| Packet { epoch: 3, ..packet(pkt, first, events) };
        assert_eq!(rig.answer(&epoch_3(1, 1, vec![tap(ENTER, 1)])).refusals, [refusal(1, Reason::Wait)]);
        rig.hand.set(ms(5_699));
        assert_eq!(rig.answer(&epoch_3(2, 2, vec![tap(ENTER, 1)])).refusals.last(), Some(&refusal(2, Reason::Wait)));
        rig.hand.set(ms(5_700));
        rig.answer(&epoch_3(3, 3, vec![tap(ENTER, 1)]));
        assert_eq!(rig.last(), Call::Taps { code: ENTER, count: 1 });
        // Begun before any packet came: the whole half second is kept.
        let mut rig = returned();
        rig.gate.begin(1, Can::ALL, 3, W, H).unwrap();
        rig.hand.set(ms(6_000));
        assert_eq!(rig.answer(&epoch_3(1, 1, vec![tap(ENTER, 1)])).refusals, [refusal(1, Reason::Wait)]);
        // A new grant starts with no wait from the one before.
        let mut rig = returned();
        rig.gate.begin(2, Can::ALL, 3, W, H).unwrap();
        assert_eq!(rig.answer(&epoch_3(1, 1, vec![tap(ENTER, 1)])).refusals, []);
    }

    /// Full access, build step 1, the pane check's fault: the page answers a new epoch at once with
    /// one packet that holds no event and no place. It is a good packet: it starts the quiet time,
    /// and nothing is pressed, moved or released for it.
    #[test]
    fn a_packet_with_no_event_starts_the_quiet_time_and_injects_nothing() {
        let mut rig = returned();
        let before = rig.acts();
        rig.hand.set(ms(5_010));
        let empty = packet_2(1, 1, vec![]);
        assert_eq!((empty.place, empty.next, empty.events.len()), (None, 1, 0));
        let answer = rig.answer(&empty);
        assert_eq!(answer.refusals, []);
        assert_eq!((answer.pkt, answer.done), (1, 0));
        assert_eq!(rig.acts(), before, "nothing is injected for it");
        assert_eq!(rig.gate.held(), (0, &[][..]));
        // The wait runs from it: 500 ms later it is over, however late the first press comes.
        rig.hand.set(ms(20_000));
        let answer = rig.answer(&packet_2(2, 1, vec![tap(ENTER, 1)]));
        assert_eq!(answer.refusals, []);
        assert_eq!(rig.last(), Call::Taps { code: ENTER, count: 1 });
    }

    #[test]
    fn a_press_right_after_the_empty_packet_is_refused_and_one_after_the_wait_passes() {
        // The return's half second, and the secure desktop's 1 s.
        for quiet in [500, 1_000] {
            let mut rig = Rig::on();
            rig.gate.suspend(Trigger::Pause);
            rig.hand.set(ms(5_000));
            rig.gate.begin_with(1, Can::ALL, 2, W, H, ms(quiet)).unwrap();
            rig.answer(&packet_2(1, 1, vec![]));
            rig.hand.set(ms(5_050));
            assert_eq!(rig.answer(&packet_2(2, 1, vec![tap(ENTER, 1)])).refusals, [refusal(1, Reason::Wait)], "{quiet}");
            rig.hand.set(ms(5_000 + quiet - 1));
            assert_eq!(rig.answer(&packet_2(3, 2, vec![tap(ENTER, 1)])).refusals.last(), Some(&refusal(2, Reason::Wait)), "{quiet}");
            let before = rig.acts().len();
            rig.hand.set(ms(5_000 + quiet));
            rig.answer(&packet_2(4, 3, vec![tap(ENTER, 1)]));
            assert_eq!(rig.acts().len(), before + 1, "{quiet}");
            assert_eq!(rig.last(), Call::Taps { code: ENTER, count: 1 }, "{quiet}");
        }
    }

    #[test]
    fn after_the_return_nothing_held_before_the_pause_is_sent() {
        let mut rig = Rig::on();
        let holding = Packet { buttons: 1, keys: vec![LEFT_SHIFT], ..packet(1, 1, vec![down(LEFT_SHIFT), click(Button::Primary, true, 10, 10)]) };
        rig.answer(&holding);
        rig.gate.suspend(Trigger::Pause);
        assert_eq!(rig.last(), release(1, &[LEFT_SHIFT]));
        rig.gate.sink().assert_released();
        rig.hand.set(ms(5_000));
        rig.gate.begin_with(1, Can::ALL, 2, W, H, ms(500)).unwrap();
        let before = rig.acts().len();
        // The phone's packet of epoch 1, sent again: another epoch's, dropped unread.
        assert_eq!(rig.send(&Packet { pkt: 2, ..holding.clone() }), Outcome::Discarded(Discard::Stale));
        // A packet of the new epoch that still says Shift and the button are down presses
        // nothing, in the half second and after it.
        let still = |pkt| Packet { epoch: 2, buttons: 1, keys: vec![LEFT_SHIFT], ..packet(pkt, 1, vec![]) };
        rig.answer(&still(1));
        rig.hand.set(ms(6_000));
        rig.answer(&still(2));
        assert_eq!(rig.acts().len(), before, "{:?}", rig.acts());
        assert_eq!(rig.gate.held(), (0, &[][..]));
        rig.gate.sink().assert_released();
    }

    /// Grant 1 on at 1 s with a mark the test raises by hand, then suspended by `pause`, the mark
    /// raised (a stop at the PC while the phone is away), and the return's epoch begun before the
    /// session hears of the stop.
    fn stopped_while_away() -> Rig {
        let mark = Rc::new(Cell::new(0));
        let hand = Hand::default();
        hand.set(ms(1000));
        let (read, time) = (mark.clone(), hand.clone());
        let mut rig = Rig { gate: Gate::new(Recorder::default(), Box::new(move || read.get()), Box::new(move || time.now())), hand };
        rig.gate.begin(1, Can::ALL, 1, W, H).unwrap();
        rig.answer(&Packet { keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL)]) });
        rig.gate.suspend(Trigger::Pause);
        mark.set(1);
        rig.gate.begin_with(1, Can::ALL, 2, W, H, ms(500)).unwrap();
        rig
    }

    #[test]
    fn a_stop_raised_while_paused_wins_over_the_returns_epoch() {
        // The next tick ends it, with nothing sent.
        let mut rig = stopped_while_away();
        let before = rig.acts().len();
        let ticked = rig.tick_at(ms(1_100));
        assert_eq!(ticked.ending, Some(Ending::Stopped));
        assert!(!rig.gate.is_on() && !rig.gate.is_live());
        assert_eq!(rig.send(&packet_2(1, 2, vec![tap(ENTER, 1)])), Outcome::Discarded(Discard::Off));
        assert_eq!(rig.acts().len(), before, "{:?}", rig.acts());
        // A packet before any tick, past the half second: the mark is read before the event, and
        // control ends.
        let mut rig = stopped_while_away();
        rig.hand.set(ms(2_000));
        rig.answer(&packet_2(1, 1, vec![]));
        rig.hand.set(ms(2_600));
        let before = rig.acts().len();
        assert!(matches!(rig.send(&packet_2(2, 1, vec![tap(ENTER, 1), down(LEFT_ALT)])), Outcome::Ends(Ending::Stopped, Some(_))));
        assert!(rig.acts()[before..].iter().all(Call::is_up), "{:?}", rig.acts());
        assert!(!rig.gate.is_live());
        rig.gate.sink().assert_released();
    }

    /// Full access, build step 3, carried point 3.4: the phone can't lift a Ctrl or an Alt that only
    /// the owner holds at the PC, so it can't spoil the stop chord with a release alone. What the
    /// phone does hold, and what release all owes, is always let go of.
    #[test]
    fn a_release_of_ctrl_or_alt_the_phone_does_not_hold_is_dropped() {
        for reach in [Reach::Normal, Reach::Full] {
            for code in [LEFT_CTRL, LEFT_ALT] {
                // The owner holds it at the PC; the phone never pressed it. Nothing is sent, nothing
                // is owed or read back, and the packet is a good one: answered, with no refusal.
                let mut rig = Rig::on_at(reach);
                rig.sink().held_at_pc = (0, vec![code]);
                let answer = rig.answer(&packet(1, 1, vec![up(code), up(code)]));
                assert_eq!((answer.refusals.as_slice(), answer.done), (&[][..], 2), "{code:#x}");
                rig.tick_at(ms(1_300));
                assert_eq!(rig.acts(), [], "{code:#x}");
                assert_eq!(rig.gate.owed(), (0, vec![]));
                assert_eq!(rig.gate.counters().bad, 0);
                // Held by the phone: its up goes, once. A second up is harmless.
                let mut rig = Rig::on_at(reach);
                rig.answer(&Packet { keys: vec![code], ..packet(1, 1, vec![down(code)]) });
                rig.answer(&packet(2, 2, vec![up(code), up(code)]));
                assert_eq!(rig.acts(), [Call::Key { code, down: true }, Call::Key { code, down: false }], "{code:#x}");
                rig.gate.sink().assert_released();
                // Owed: a release all whose read could not count is sent again once it can, with the
                // phone holding nothing.
                let mut rig = Rig::on_at(reach);
                rig.answer(&Packet { keys: vec![code], ..packet(1, 1, vec![down(code)]) });
                rig.sink().readable = Readable::OtherDesktop;
                rig.answer(&packet(2, 2, vec![Event::Release]));
                assert_eq!(rig.gate.owed(), (0, vec![code]));
                rig.sink().held_at_pc = (0, vec![code]);
                rig.sink().readable = Readable::Yes;
                rig.hand.pass(ms(100));
                rig.gate.try_now();
                assert_eq!(rig.last(), release(0, &[code]), "{code:#x}");
            }
        }
        // The right-hand ones have no code on the wire at all: scan codes with the other prefix are
        // never among the keys a packet may press or let go of.
        assert_eq!(crate::input::keys::MODIFIERS, [LEFT_CTRL, LEFT_SHIFT, LEFT_ALT, LEFT_WIN]);
    }

    // ---- A move to another desktop (full access, build step 3) ------------------------------------

    /// Reading 6: the gate shuts, the thread moves, and release all goes out on the new desktop.
    #[cfg(feature = "dev")]
    #[test]
    fn the_gate_shuts_the_thread_moves_and_release_all_goes_out_there() {
        let mut rig = Rig::on_at(Reach::Full);
        rig.answer(&Packet { buttons: 1, keys: vec![LEFT_CTRL], ..packet(1, 1, vec![down(LEFT_CTRL), click(Button::Primary, true, 10, 10)]) });
        let before = rig.acts().len();
        let (stood, answer) = rig.gate.stand_on(Desk::Prompt);
        assert_eq!(stood, Ok(()));
        // The phone hears that the helper let go.
        assert_eq!(answer.map(|answer| (answer.buttons, answer.keys)), Some((0, vec![])));
        assert_eq!(rig.acts()[before..], [Call::Stand(Desk::Prompt), release(1, &[LEFT_CTRL])]);
        assert!(!rig.gate.is_on() && !rig.gate.is_open() && rig.gate.is_live());
        assert_eq!(rig.gate.counters().releases(Trigger::NotLive), 1);
        // Nothing goes until the next epoch: the old one's packets are dropped.
        assert_eq!(rig.send(&packet(2, 3, vec![tap(ENTER, 1)])), Outcome::Discarded(Discard::Off));
        // With nothing held only the thread moves, and there is nothing to say.
        let mut rig = Rig::on_at(Reach::Full);
        assert_eq!(rig.gate.stand_on(Desk::Lock), (Ok(()), None));
        assert_eq!(rig.acts(), [Call::Stand(Desk::Lock)]);
        // With no grant too: the next ask finds the thread there.
        let mut rig = Rig::idle();
        assert_eq!(rig.gate.stand_on(Desk::Lock), (Ok(()), None));
        assert!(!rig.gate.is_on());
    }

    /// A thread that could not move gets no epoch: control never begins on a desktop nothing stands
    /// on. What was held is let go of all the same.
    #[cfg(feature = "dev")]
    #[test]
    fn no_epoch_begins_after_a_move_that_failed() {
        let mut rig = Rig::on_at(Reach::Full);
        rig.answer(&Packet { keys: vec![LEFT_ALT], ..packet(1, 1, vec![down(LEFT_ALT)]) });
        rig.sink().stands = Err(5);
        let (stood, _) = rig.gate.stand_on(Desk::Prompt);
        assert_eq!(stood, Err(5));
        rig.gate.sink().assert_released();
        assert_eq!(rig.gate.begin(1, Can::ALL, 2, W, H), Err(NoStart::Place));
        assert!(!rig.gate.is_on() && !rig.gate.is_live());
        assert_eq!(rig.gate.begin(2, Can::ALL, 3, W, H), Err(NoStart::Place));
        // Once it stands on a desktop again, an epoch begins.
        rig.sink().stands = Ok(());
        assert_eq!(rig.gate.stand_on(Desk::Normal).0, Ok(()));
        assert_eq!(rig.gate.begin(3, Can::ALL, 4, W, H), Ok(()));
    }

    /// Reading 2: at a prompt the lock is read again before the first press may pass. A prompt that
    /// turns out to be a lock takes no press at all.
    #[cfg(feature = "dev")]
    #[test]
    fn the_lock_is_read_again_before_the_first_press_at_a_prompt() {
        let at_a_prompt = |locked: Option<bool>| {
            let mut rig = Rig::on_at(Reach::Full);
            rig.sink().locked = locked;
            assert_eq!(rig.gate.stand_on(Desk::Prompt).0, Ok(()));
            rig.gate.begin_with(1, Can::ALL, 2, W, H, ms(1_000)).unwrap();
            rig
        };
        // Not locked: no read inside the wait, one read at the first press after it, and the press
        // passes. Moves and ups ask for no read.
        let mut rig = at_a_prompt(Some(false));
        rig.answer(&Packet { place: Some((50, 60)), ..packet_2(1, 1, vec![tap(ENTER, 1), up(LEFT_CTRL)]) });
        assert_eq!((rig.gate.sink().lock_reads, rig.gate.take_lock_read()), (0, None));
        rig.hand.pass(ms(1_000));
        rig.answer(&packet_2(2, 3, vec![tap(ENTER, 1), tap(ENTER, 1)]));
        assert_eq!(rig.gate.counters().refused(Reason::Wait), 1);
        assert_eq!(rig.gate.counters().keys, 2);
        assert_eq!((rig.gate.sink().lock_reads, rig.gate.take_lock_read()), (1, Some(false)));
        assert_eq!(rig.gate.take_lock_read(), None, "told once");
        // A new epoch there reads it again.
        rig.gate.begin_with(1, Can::ALL, 3, W, H, Duration::ZERO).unwrap();
        rig.answer(&Packet { epoch: 3, ..packet(1, 1, vec![]) });
        rig.hand.pass(ms(1_000));
        rig.answer(&Packet { epoch: 3, ..packet(2, 1, vec![tap(ENTER, 1)]) });
        assert_eq!(rig.gate.sink().lock_reads, 2);
        // Locked: every press is refused, with one read and one word of it.
        let mut rig = at_a_prompt(Some(true));
        rig.answer(&packet_2(1, 1, vec![]));
        rig.hand.pass(ms(1_000));
        let before = rig.acts().len();
        let events = vec![tap(ENTER, 1), click(Button::Primary, true, 9, 9), down(LEFT_CTRL), Event::Char(0x61), Event::Text("a".to_string()), wheel(9, 9)];
        rig.answer(&packet_2(2, 1, events));
        assert_eq!(rig.acts().len(), before, "{:?}", rig.acts());
        assert_eq!(rig.gate.counters().refused(Reason::Wait), 6);
        assert_eq!((rig.gate.sink().lock_reads, rig.gate.take_lock_read()), (1, Some(true)));
        // Windows gives no answer: refused, and read again at the next press.
        let mut rig = at_a_prompt(None);
        rig.answer(&packet_2(1, 1, vec![]));
        rig.hand.pass(ms(1_000));
        rig.answer(&packet_2(2, 1, vec![tap(ENTER, 1), tap(ENTER, 1)]));
        assert_eq!(rig.gate.counters().refused(Reason::Wait), 2);
        assert_eq!((rig.gate.sink().lock_reads, rig.gate.take_lock_read()), (2, None));
        rig.sink().locked = Some(false);
        rig.answer(&packet_2(3, 3, vec![tap(ENTER, 1)]));
        assert_eq!(rig.gate.counters().keys, 1);
        // No such read on any other desktop: the lock screen is a lock already.
        for desk in [Desk::Normal, Desk::Lock, Desk::Signin] {
            let mut rig = Rig::on_at(Reach::Full);
            rig.sink().locked = Some(true);
            assert_eq!(rig.gate.stand_on(desk).0, Ok(()));
            rig.gate.begin_with(1, Can::ALL, 2, W, H, Duration::ZERO).unwrap();
            rig.answer(&packet_2(1, 1, vec![tap(ENTER, 1)]));
            assert_eq!((rig.gate.sink().lock_reads, rig.gate.counters().keys), (0, 1), "{desk:?}");
        }
    }

    // ---- The lock picture's press (unlock from the phone) ----------------------------------------

    /// No grant, and the PC reads as locked: the lock picture is up.
    #[cfg(feature = "dev")]
    fn locked_rig() -> Rig {
        let mut rig = Rig::idle();
        rig.sink().locked = Some(true);
        rig
    }

    /// Each key goes once, as one call, right after its own read of the lock and of the desktop that
    /// takes input.
    #[cfg(feature = "dev")]
    #[test]
    fn lock_open_presses_once_when_locked_on_the_normal_desktop() {
        for key in [LockKey::Ctrl, LockKey::Space] {
            let mut rig = locked_rig();
            assert_eq!(rig.gate.lock_open(key), LockPress::Pressed(Found::Normal), "{key:?}");
            assert_eq!(rig.acts(), [Call::Taps { code: key.code(), count: 1 }]);
            assert_eq!((rig.gate.sink().lock_reads, rig.gate.sink().looks.clone()), (1, vec![Target::Keyboard]));
            rig.gate.sink().assert_released();
            // The second key of a try reads both again.
            assert_eq!(rig.gate.lock_open(LockKey::Space), LockPress::Pressed(Found::Normal));
            assert_eq!((rig.acts().len(), rig.gate.sink().lock_reads), (2, 2));
        }
        // Back on the normal desktop after another one, and whatever window has the keyboard there,
        // but RigWake's own.
        let mut rig = locked_rig();
        assert_eq!(rig.gate.stand_on(Desk::Lock).0, Ok(()));
        assert_eq!(rig.gate.stand_on(Desk::Normal).0, Ok(()));
        for found in [Found::Normal, Found::Admin, Found::Unknown, Found::NoWindow] {
            rig.sink().keyboard = found;
            assert_eq!(rig.gate.lock_open(LockKey::Ctrl), LockPress::Pressed(found), "{found:?}");
        }
    }

    /// A grant's own keys are the only ones while it stands, on or suspended, and while anything of
    /// one before is still to be let go of.
    #[cfg(feature = "dev")]
    #[test]
    fn lock_open_never_while_a_grant_stands() {
        let refused = |rig: &mut Rig, what: &str| {
            rig.sink().locked = Some(true);
            let (before, reads) = (rig.acts().len(), rig.gate.sink().lock_reads);
            assert_eq!(rig.gate.lock_open(LockKey::Ctrl), LockPress::Grant, "{what}");
            assert_eq!((rig.acts().len(), rig.gate.sink().lock_reads), (before, reads), "{what}");
        };
        let mut rig = Rig::on();
        assert!(rig.gate.is_open() && rig.gate.is_on());
        refused(&mut rig, "open");
        assert!(rig.gate.is_open() && rig.gate.is_on(), "the grant is as it was");
        rig.gate.suspend(Trigger::NotLive);
        assert!(rig.gate.is_live() && !rig.gate.is_on());
        refused(&mut rig, "suspended");
        // Over, with nothing owed: the press is free again.
        rig.gate.end(Trigger::Ended);
        assert_eq!(rig.gate.lock_open(LockKey::Ctrl), LockPress::Pressed(Found::Normal));
        // Over, and an up is still owed.
        let mut rig = Rig::owing_ctrl();
        rig.gate.end(Trigger::Ended);
        assert_eq!(rig.gate.owed(), (0, vec![LEFT_CTRL]));
        refused(&mut rig, "owed");
        // A face was asked to close, and the session has not dealt with it.
        let mut rig = locked_rig();
        rig.gate.read_closed(Box::new(|| 3));
        refused(&mut rig, "a face's close mark");
        rig.gate.face_over(3);
        assert_eq!(rig.gate.lock_open(LockKey::Ctrl), LockPress::Pressed(Found::Normal));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn lock_open_never_when_the_lock_reads_open_or_unread() {
        for (locked, result) in [(Some(false), LockPress::NotLocked), (None, LockPress::Unread)] {
            let mut rig = Rig::idle();
            rig.sink().locked = locked;
            for key in [LockKey::Ctrl, LockKey::Space] {
                assert_eq!(rig.gate.lock_open(key), result);
            }
            assert_eq!(rig.acts(), []);
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn lock_open_never_when_the_input_desktop_is_another() {
        for found in [Found::OtherDesktop, Found::Secure] {
            let mut rig = locked_rig();
            rig.sink().keyboard = found;
            assert_eq!(rig.gate.lock_open(LockKey::Ctrl), LockPress::OtherDesktop, "{found:?}");
            assert_eq!(rig.acts(), []);
        }
    }

    /// A RigWake window has the keyboard: no key, as for every key of a grant.
    #[cfg(feature = "dev")]
    #[test]
    fn lock_open_never_when_a_rigwake_window_has_the_keyboard() {
        for key in [LockKey::Ctrl, LockKey::Space] {
            let mut rig = locked_rig();
            rig.sink().keyboard = Found::Own;
            assert_eq!(rig.gate.lock_open(key), LockPress::Own, "{key:?}");
            assert_eq!(rig.acts(), []);
        }
    }

    /// The thread stands elsewhere, or doesn't know where it stands: no key.
    #[cfg(feature = "dev")]
    #[test]
    fn lock_open_never_after_a_move_to_lock_prompt_signin_or_a_failed_move() {
        for desk in [Desk::Lock, Desk::Prompt, Desk::Signin, Desk::Unreachable] {
            let mut rig = locked_rig();
            assert_eq!(rig.gate.stand_on(desk).0, Ok(()));
            assert_eq!(rig.gate.lock_open(LockKey::Ctrl), LockPress::Desk, "{desk:?}");
            assert_eq!((rig.acts(), rig.gate.sink().lock_reads), (vec![Call::Stand(desk)], 0));
        }
        let mut rig = locked_rig();
        rig.sink().stands = Err(5);
        assert_eq!(rig.gate.stand_on(Desk::Normal).0, Err(5));
        assert_eq!(rig.gate.lock_open(LockKey::Ctrl), LockPress::Desk);
        assert_eq!(rig.acts(), [Call::Stand(Desk::Normal)]);
    }

    /// The press is no control: nothing of a grant changes, and a packet after it goes nowhere.
    #[cfg(feature = "dev")]
    #[test]
    fn lock_open_leaves_the_gate_shut() {
        let mut rig = locked_rig();
        assert_eq!(rig.gate.lock_open(LockKey::Ctrl), LockPress::Pressed(Found::Normal));
        assert!(!rig.gate.is_open() && !rig.gate.is_on() && !rig.gate.is_live());
        rig.gate.sink().assert_released();
        // No epoch ever ran here.
        assert_eq!(rig.send(&packet(1, 1, vec![tap(ENTER, 1)])), Outcome::Discarded(Discard::Stale));
        assert_eq!(rig.acts().len(), 1);
        // The next grant is as any first one.
        rig.gate.begin(1, Can::ALL, 1, W, H).unwrap();
        rig.answer(&packet(1, 1, vec![tap(ENTER, 1)]));
        assert_eq!(rig.last(), Call::Taps { code: ENTER, count: 1 });
        assert_eq!(rig.gate.counters().keys, 1);
        // After a grant that ended, its own epoch stays over.
        rig.gate.end(Trigger::NotLive);
        assert_eq!(rig.gate.lock_open(LockKey::Space), LockPress::Pressed(Found::Normal));
        assert!(!rig.gate.is_open() && !rig.gate.is_on() && !rig.gate.is_live());
        let before = rig.acts().len();
        assert_eq!(rig.send(&packet(2, 2, vec![tap(ENTER, 1)])), Outcome::Discarded(Discard::Off));
        assert_eq!(rig.acts().len(), before);
    }

    /// Windows took the down and not the up: the press failed, and the key is read back and let go of
    /// as any other is. Only ups follow.
    #[cfg(feature = "dev")]
    #[test]
    fn a_lock_press_that_fails_part_way_is_let_go_of() {
        let mut rig = locked_rig();
        rig.sink().half_taps = true;
        assert_eq!(rig.gate.lock_open(LockKey::Space), LockPress::Failed);
        assert_eq!(rig.gate.sink().held(), (0, &[LockKey::Space.code()][..]));
        rig.hand.pass(READ_BACK);
        rig.gate.tick();
        assert_eq!(rig.last(), release(0, &[LockKey::Space.code()]));
        rig.gate.sink().assert_released();
        // Where no read can be believed it is owed, and no other key goes until it is let go of.
        let mut rig = locked_rig();
        rig.sink().failing = true;
        rig.sink().readable = Readable::OtherDesktop;
        assert_eq!(rig.gate.lock_open(LockKey::Ctrl), LockPress::Failed);
        assert_eq!(rig.gate.owed(), (0, vec![LEFT_CTRL]));
        assert_eq!(rig.gate.lock_open(LockKey::Space), LockPress::Grant);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn each_result_of_a_lock_press_has_its_word() {
        let words = [
            (LockPress::Pressed(Found::Normal), "normal"),
            (LockPress::Pressed(Found::Admin), "admin"),
            (LockPress::Pressed(Found::Unknown), "unknown"),
            (LockPress::Pressed(Found::NoWindow), "no_window"),
            (LockPress::Own, "own"),
            (LockPress::Grant, "grant"),
            (LockPress::Desk, "desk"),
            (LockPress::Unread, "unread"),
            (LockPress::NotLocked, "not_locked"),
            (LockPress::OtherDesktop, "other_desktop"),
            (LockPress::Failed, "failed"),
        ];
        for (press, word) in words {
            assert_eq!(press.word(), word);
        }
    }
}
