//! The grant: control asked for, set up, given, suspended and ended, as a pure state machine that
//! the session holds. The session hands it what happened, with what its link shows, and it puts
//! the session's actions in order. Nothing here starts a thread, opens a channel or calls Windows:
//! the executor does what the actions say. The time comes in with each call, so the tests run on
//! a made-up clock.
//!
//! An ask is checked, then set up in three steps that other threads do (the sink's self-check,
//! the stop hotkey, `inp`), each answered by a result event, then granted. A grant is on, or
//! suspended while the PC shows a permission prompt or no picture, until something ends it.
//!
//! Design: "The grant", "`hello`, `ctl_state` and who can do control", "Allow control at the PC",
//! "The kill switch", "Epochs", "Limits", "Logging" and "State changes" in
//! docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.

use std::collections::VecDeque;
use std::mem;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::SeqCst;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::away::Owed;
use crate::channel::{self, ControlNow, CtlNo, HelperMessage, LockWord, OffReason, OnReason, Showing};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::desk::{self, Desk, Does, SECURE_WAIT};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::input::gate::{LockPress, Reach};
use crate::input::gate::{Can, Trigger};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::input::keys::LockKey;
use crate::log::LogLine;
use crate::session::{Action, Now};
use crate::stopkey::{KeySets, Stand, StopDesk};

/// A build with a core: its stop keys stand on both desktops. A build with neither feature has no
/// stop thread and no secure desktop.
const TWO_DESKTOPS: bool = cfg!(any(feature = "dev", feature = "inject"));
/// The set for the first press, refused by Windows, is asked for again this much later: the set on
/// the normal desktop may have been given back a moment too late. At most `FIRST_TRIES` in all.
#[cfg(any(feature = "dev", feature = "inject"))]
const FIRST_AGAIN: Duration = Duration::from_secs(1);
#[cfg(any(feature = "dev", feature = "inject"))]
const FIRST_TRIES: u8 = 5;
/// How long an ask has, from its arrival, for all three results of setting up. One clock: it is
/// not started again for each result.
pub const SET_UP_WAIT: Duration = Duration::from_secs(2);
/// At most this many asks in `ASK_WINDOW`; more are refused `too_many`. Every ask counts, the
/// refused ones too.
pub const ASKS_MOST: usize = 5;
pub const ASK_WINDOW: Duration = Duration::from_secs(60);
/// One `lock_open` in this long at most. `ASKS_MOST` in `ASK_WINDOW` holds for them too, counted on
/// their own, the refused ones too.
const LOCK_ASK_GAP: Duration = Duration::from_secs(2);
/// The lock picture is still up this long after a `lock_open`: Space, once. And this long after it
/// the try is over.
#[cfg(any(feature = "dev", feature = "inject"))]
const LOCK_SPACE: Duration = Duration::from_secs(1);
#[cfg(any(feature = "dev", feature = "inject"))]
const LOCK_ENDS: Duration = Duration::from_secs(2);
/// After the phone's app was away and back, presses, keys, the wheel and text wait this long, from
/// the new epoch's first good packet: a phone coming out of a pocket should not click. Design:
/// "Control comes back after the app was away".
pub const RETURN_QUIET: Duration = Duration::from_millis(500);

/// What this build's sinks can do: all three. A grant gives what was asked of these.
const BUILD_CAN: Can = Can::ALL;

/// The kill switch's shared numbers. `stopped` only ever goes up, and any thread may raise
/// it; `granted` is the newest grant number the session picked, and only the session writes it.
/// `closed` is the stopped mark of a close asked of a face's window, or of Windows' session end told to
/// it: the newest face that said one. It only goes up too. It holds input until the session has dealt
/// with that face's end, and ends no grant. Made once in app.rs; each clone shares the same three.
#[derive(Clone, Debug, Default)]
pub struct KillSwitch {
    stopped: Arc<AtomicU64>,
    granted: Arc<AtomicU64>,
    closed: Arc<AtomicU64>,
}

impl KillSwitch {
    /// The session picked grant `g`: it is published before the ask's checks.
    pub fn publish(&self, g: u64) {
        self.granted.fetch_max(g, SeqCst);
    }

    /// A stop: `stopped` goes up to the newest grant. From then on nothing is injected for it.
    pub fn raise(&self) {
        self.stopped.fetch_max(self.granted.load(SeqCst), SeqCst);
    }

    /// What `stopped` holds now: the gate's reader of the mark.
    pub fn stopped(&self) -> u64 {
        self.stopped.load(SeqCst)
    }

    /// Something outside asked face `face`'s window to close. From then on nothing is injected until
    /// the input thread hears that the session has dealt with that face's end (`ToInput::FaceOver`).
    pub fn close_face(&self, face: u64) {
        self.closed.fetch_max(face, SeqCst);
    }

    /// The newest face whose window was asked to close: the gate's reader of that mark.
    pub fn closed_face(&self) -> u64 {
        self.closed.load(SeqCst)
    }
}

/// What the helper's side of control starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlSetup {
    /// The helper was started as administrator, or its token couldn't be read: every ask is refused.
    pub elevated: bool,
    /// A bond exists, and the sessions start under its keys.
    pub bonded: bool,
    /// Allow control is ticked.
    pub allow: bool,
}

/// What the session knows of its link when control acts: the link's number, the picture's size,
/// and what the page is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scene {
    pub number: u64,
    pub w: u32,
    pub h: u32,
    /// The PC is locked.
    pub locked: bool,
    /// Windows' own lock picture is up: the core's read says locked, the watcher sees the normal
    /// desktop, and nobody else is signed in. Stricter than `locked`, and for `lock_open` alone.
    pub lock_picture: bool,
    /// What the capture shows.
    pub capture: Showing,
    /// The page said `pause`.
    pub paused: bool,
    /// The session's `start` was opened under a bond's keys. One opened under the QR key is the
    /// bond's own session, and is never granted, before or after Matches.
    pub under_bond: bool,
    /// Stage 3, step 2, Part F: an away session, after its right code or good pass. Its grant needs
    /// the mark of the lock owed saved before anything of the input (rule 12).
    pub away: bool,
}

impl Scene {
    /// The PC shows the page its desktop: unlocked, the capture live, and a picture of some size.
    fn desktop(&self) -> bool {
        !self.locked && self.capture == Showing::Live && self.w > 0 && self.h > 0
    }
}

/// Who stopped control at the PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopBy {
    /// The stop hotkey: the real one, or `control stop` in the development build.
    Hotkey,
    /// Stop control in the tray.
    Tray,
}

impl StopBy {
    fn off(self) -> OffReason {
        match self {
            StopBy::Hotkey => OffReason::Hotkey,
            StopBy::Tray => OffReason::Tray,
        }
    }

    /// Its word in `allow_control`'s `by`.
    fn word(self) -> &'static str {
        match self {
            StopBy::Hotkey => "hotkey",
            StopBy::Tray => "stop",
        }
    }
}

/// Who changed the Allow control tick, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllowBy {
    /// The tray's item, or `allow on` and `allow off` in the development build.
    Tray,
    /// The pairing went: a new pairing, or none.
    Pairing,
    /// The bond, at `bond_kept`.
    Bond,
}

impl AllowBy {
    fn word(self) -> &'static str {
        match self {
            AllowBy::Tray => "tray",
            AllowBy::Pairing => "pairing",
            AllowBy::Bond => "bond",
        }
    }
}

/// The stop hotkey's four forms: Ctrl+Alt+Backspace alone, with Shift, with Win, with both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Forms {
    pub plain: bool,
    pub shift: bool,
    pub win: bool,
    pub shift_win: bool,
}

impl Forms {
    pub const NONE: Forms = Forms { plain: false, shift: false, win: false, shift_win: false };
    pub const ALL: Forms = Forms { plain: true, shift: true, win: true, shift_win: true };

    /// Whether any form is set.
    pub fn any(self) -> bool {
        self != Forms::NONE
    }

    /// The forms set, by their names in the log.
    pub fn words(self) -> Value {
        let words: Vec<&str> = [(self.plain, "plain"), (self.shift, "shift"), (self.win, "win"), (self.shift_win, "shift_win")]
            .into_iter()
            .filter(|(set, _)| *set)
            .map(|(_, word)| word)
            .collect();
        words.into()
    }
}

/// An order for the stop threads, one on each desktop. Each names its grant, so a give-back that
/// comes late can't take a newer grant's hotkey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyOrder {
    /// Register the four forms on `desk` for grant `g`. The result comes back as `HotkeyRegistered`.
    /// `again`: the set was refused, or gave way, before.
    Register { g: u64, desk: StopDesk, again: bool },
    /// Give back whatever is registered for grant `g`, on both desktops.
    GiveBack { g: u64 },
    /// Give back grant `g`'s set on `desk` and say so (`HotkeyRoom`): the other desktop's is asked
    /// for after that, as Windows may give only one of the two.
    MakeRoom { g: u64, desk: StopDesk },
    /// Register the four forms on the secure desktop with no grant, so the first press there can be
    /// heard. The result comes back as `FirstHeld`.
    HoldFirst { again: bool },
    /// Give back what `HoldFirst` registered.
    DropFirst,
}

impl HotkeyOrder {
    /// Whether the stop thread of `desk` carries it out.
    pub fn is_for(self, desk: StopDesk) -> bool {
        match self {
            HotkeyOrder::Register { desk: own, .. } | HotkeyOrder::MakeRoom { desk: own, .. } => own == desk,
            HotkeyOrder::HoldFirst { .. } | HotkeyOrder::DropFirst => desk == StopDesk::Secure,
            HotkeyOrder::GiveBack { .. } => true,
        }
    }
}

/// An order for the input thread, which owns the sink and the gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputOrder {
    /// Run the sink's self-check for grant `g` on a `w` by `h` picture. The result comes back as
    /// `SelfChecked`.
    SelfCheck { g: u64, w: u32, h: u32 },
    /// Start an epoch of grant `g`: the gate's `begin`, which releases all first. `quiet`: how long
    /// presses, keys, the wheel and text wait from the epoch's first good packet. None, or
    /// `RETURN_QUIET` when control comes back after the phone's `pause`, or (the development build)
    /// the secure desktop's wait, whichever is longer.
    Begin { g: u64, can: Can, epoch: u16, w: u32, h: u32, quiet: Duration },
    /// The grant is suspended: release all, and drop every packet until the next epoch.
    Suspend(Trigger),
    /// The grant ends: release all.
    End(Trigger),
    /// The input desktop changed to `to`: shut the gate, move the thread there, and release all on
    /// it. Nothing goes until the next epoch. The result comes back as `Moved` with the same `n`.
    #[cfg(any(feature = "dev", feature = "inject"))]
    Move { n: u64, to: Desk },
    /// Unlock from the phone: press `key` once so the lock picture opens, if the gate's own reads
    /// allow it (`Gate::lock_open`). It is of no grant. The result comes back as `LockPressed` with
    /// the same `n`.
    #[cfg(any(feature = "dev", feature = "inject"))]
    LockOpen { n: u64, key: LockKey },
}

/// Why the input thread ended a grant itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEnd {
    /// The 8th bad packet of an epoch.
    Protocol,
    /// A new epoch's self-check failed, with the part that failed.
    SelfCheck(u8),
    /// The sink or the input thread failed.
    Failed,
}

impl InputEnd {
    fn off(self) -> OffReason {
        match self {
            InputEnd::Protocol => OffReason::Protocol,
            InputEnd::SelfCheck(_) => OffReason::Dpi,
            InputEnd::Failed => OffReason::Error,
        }
    }
}

/// What the PC should show about control: the tray's facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlView {
    /// When the live grant started, in unix seconds: Some while a grant stands, suspended too.
    pub since: Option<u64>,
    pub allow: bool,
    pub bonded: bool,
    pub elevated: bool,
    /// The stop hotkey was taken at the last ask. It stays until the next grant or the session's end.
    pub hotkey_taken: bool,
}

/// What an ask that is setting up waits for: the result of one of its three steps, and in an away
/// session the mark of the lock owed first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wait {
    /// Stage 3, step 2, Part F: the mark written and flushed (rule 12).
    Owed,
    SelfCheck,
    /// The stop keys on the normal desktop.
    Hotkey,
    /// On the lock screen or the sign-in screen: the stop keys there too.
    Secure,
    Inp,
}

/// An ask between its checks and its `grant`.
struct SettingUp {
    a: u16,
    g: u64,
    can: Can,
    /// The link it was asked on.
    number: u64,
    asked: Instant,
    waits: Wait,
    /// The stop hotkey is registered for it on the normal desktop: its result came in with all four
    /// forms.
    hotkey: bool,
    /// The four forms on both desktops.
    keys: KeySets,
    /// The PC's double-click time, from the self-check, when the sink could say.
    dbl: Option<u32>,
}

enum Ask {
    Idle,
    SettingUp(SettingUp),
    /// An ask was abandoned while it waited for this result: busy until the result is in or the
    /// ask's 2 s are over.
    CleaningUp { g: u64, waits: Wait, until: Instant },
}

/// A grant that stands: on, or suspended.
struct Grant {
    g: u64,
    can: Can,
    number: u64,
    since: Instant,
    since_unix: u64,
    /// Suspended, and why: control comes back by itself when the desktop shows again.
    suspended: Option<OffReason>,
    /// The page said `pause` during this suspension: the epoch that brings control back has the
    /// return's quiet time.
    away: bool,
    /// The four forms on both desktops. Control is on only where the set is held.
    keys: KeySets,
}

/// The set on the secure desktop with no grant, held there until the first press was heard.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum First {
    /// Not wanted: the normal desktop shows, a grant's own set hears a press, or one was heard.
    Off,
    /// Asked for, with this many tries left.
    Asked(u8),
    Held,
    /// Windows refused it, with this many tries left and when the next one is due.
    Refused(u8, Instant),
}

/// The link whose `ctl` is open.
struct LinkNow {
    number: u64,
    /// The newest epoch the link used: 0 before the first.
    epoch: u16,
}

/// How a grant ends.
#[derive(Clone, Copy)]
enum End {
    /// `control` off with this reason, after the input thread releases all with this trigger.
    Off(OffReason, Trigger),
    /// The input thread ended it itself and released all already: `control` off with this reason.
    ByInput(OffReason),
    /// The link or the session ends: no word to the page.
    Silent(Trigger),
}

/// A refusal's details for the log.
#[derive(Clone, Copy)]
enum Detail {
    None,
    /// For `dpi`: the part of the self-check that failed.
    Step(u8),
    /// For `error`: `channel`, `late` or `epochs`.
    What(&'static str),
}

/// The helper's side of control, for all its sessions.
pub struct Control {
    elevated: bool,
    bonded: bool,
    allow: bool,
    /// The newest grant number picked: 0 before the first ask. Numbers only grow.
    newest: u64,
    /// When the newest asks came: at most `ASKS_MOST + 1`, all inside `ASK_WINDOW`.
    asks: VecDeque<Instant>,
    link: Option<LinkNow>,
    ask: Ask,
    grant: Option<Grant>,
    hotkey_taken: bool,
    /// Development only, `pause old`: `pause` ends the grant, as helper 0.2.0 does.
    #[cfg(feature = "dev")]
    pause_old: bool,
    /// The split build: what the face has reported. None: no face rule, until the core sets it.
    #[cfg(any(feature = "dev", feature = "inject"))]
    face: Option<Face>,
    /// What the gate lets through, and so which rows of the table for a change of desktop apply.
    /// Normal until the core sets full at start.
    #[cfg(any(feature = "dev", feature = "inject"))]
    reach: Reach,
    /// The desktop the threads stand on. With no watcher the core stays on the normal one.
    #[cfg(any(feature = "dev", feature = "inject"))]
    desk: Desk,
    /// The threads are on their way to another desktop.
    #[cfg(any(feature = "dev", feature = "inject"))]
    moving: bool,
    /// The lock screen, the sign-in screen or a desktop the thread couldn't reach came since the
    /// normal desktop last showed. At the next move to the normal desktop the face's red icon
    /// reported before it doesn't count.
    #[cfg(any(feature = "dev", feature = "inject"))]
    face_stale: bool,
    /// The mark of the first press: the stop keys were heard once while the secure desktop showed,
    /// and that is saved. Without it no control is given there. No pairing change takes it.
    #[cfg(any(feature = "dev", feature = "inject"))]
    heard: bool,
    /// The first press was heard, and its mark is being saved.
    #[cfg(any(feature = "dev", feature = "inject"))]
    saving: bool,
    #[cfg(any(feature = "dev", feature = "inject"))]
    first: First,
    /// When the newest `lock_open`s came, as `asks`.
    lock_asks: VecDeque<Instant>,
    /// The `lock_open`s that pressed, counted: each try's number.
    #[cfg(any(feature = "dev", feature = "inject"))]
    lock_tries: u64,
    /// The `lock_open` under way. Never while a grant stands or is set up.
    #[cfg(any(feature = "dev", feature = "inject"))]
    lock_try: Option<LockTry>,
}

/// A `lock_open` that pressed, and is not answered yet.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LockTry {
    n: u64,
    /// The link it came on.
    number: u64,
    /// The last key sent. Ctrl again when the input thread refused Space and the try goes on.
    key: LockKey,
    /// The input thread's word on that key, once it came.
    found: Option<&'static str>,
    /// Its word on Ctrl, kept while Space is the last key sent.
    ctrl_found: Option<&'static str>,
    /// When Space is due. None once it went out.
    space_at: Option<Instant>,
    ends: Instant,
}

/// The split build's face, as control knows it.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Face {
    /// No face runs: it ended, or none has started yet.
    Missing,
    /// A face runs, and has not reported the red icon since the grant began.
    Up,
    /// A face reported the red icon shown.
    Red,
}

impl Control {
    /// Control as the helper starts. Without a bond the tick reads as off.
    pub fn new(setup: ControlSetup) -> Control {
        Control {
            elevated: setup.elevated,
            bonded: setup.bonded,
            allow: setup.allow && setup.bonded,
            newest: 0,
            asks: VecDeque::new(),
            link: None,
            ask: Ask::Idle,
            grant: None,
            hotkey_taken: false,
            #[cfg(feature = "dev")]
            pause_old: false,
            #[cfg(any(feature = "dev", feature = "inject"))]
            face: None,
            #[cfg(any(feature = "dev", feature = "inject"))]
            reach: Reach::Normal,
            #[cfg(any(feature = "dev", feature = "inject"))]
            desk: Desk::Normal,
            #[cfg(any(feature = "dev", feature = "inject"))]
            moving: false,
            #[cfg(any(feature = "dev", feature = "inject"))]
            face_stale: false,
            #[cfg(any(feature = "dev", feature = "inject"))]
            heard: false,
            #[cfg(any(feature = "dev", feature = "inject"))]
            saving: false,
            #[cfg(any(feature = "dev", feature = "inject"))]
            first: First::Off,
            lock_asks: VecDeque::new(),
            #[cfg(any(feature = "dev", feature = "inject"))]
            lock_tries: 0,
            #[cfg(any(feature = "dev", feature = "inject"))]
            lock_try: None,
        }
    }

    /// The mark of the first press was read at start. Called once, before any event.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn stop_keys_heard(&mut self) {
        self.heard = true;
    }

    /// The reach the table applies under, from the next change of desktop, ask or return on. The
    /// epoch in force keeps the reach it began with, as the gate's does. Nothing moves under normal,
    /// so a move under way is waited for no more.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn set_reach(&mut self, reach: Reach) {
        self.reach = reach;
        self.moving &= reach == Reach::Full;
    }

    /// The desktop reads as `to`, under full, and the threads are on their way there: the order that
    /// shuts the gate went out just before this. Until `desktop` says where they stand no epoch
    /// begins and no ask is taken. An ask being set up is dropped: it was for the desktop before. A
    /// lock ends the grant here, at its first read, not once the threads stand on it.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn moves(&mut self, to: Desk, now: Now, out: &mut Vec<Action>) {
        self.moving = true;
        if desk::change(self.desk, to, self.reach).map_or(desk::stay(to), |change| change.does) == Does::Ends {
            self.locked(now, out);
        } else {
            self.abandon(Some(CtlNo::State), CtlNo::State.word(), now, out);
        }
    }

    /// The threads stand on `to`, or it is out of reach. The design's table (`desk::change`) says
    /// what control does. Every change releases all once and clears the gate's `open`: a grant that
    /// is on gets a begin in a new epoch, a suspend or an end; a grant suspended already is shut and
    /// holds nothing, and gets a begin or nothing. An ask being set up is dropped: it was for the
    /// desktop before. A move that ended where it began counts too (`desk::stay`): the gate was shut
    /// for it. Under normal every row is stage 2's: `secure on`'s capture for a prompt, `lock on`'s
    /// lock for the lock screen and the sign-in screen, the capture back for the normal desktop.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn desktop(&mut self, to: Desk, scene: Option<Scene>, now: Now, out: &mut Vec<Action>) {
        let from = self.desk;
        let moved = mem::take(&mut self.moving) && self.reach == Reach::Full;
        let does = match desk::change(from, to, self.reach) {
            Some(change) => {
                let reach = match self.reach {
                    Reach::Normal => "normal",
                    Reach::Full => "full",
                };
                out.push(log("desk_change", vec![("from", from.word().into()), ("to", to.word().into()), ("reach", reach.into())]));
                change.does
            }
            None if moved => desk::stay(to),
            None => return,
        };
        self.desk = to;
        if self.reach == Reach::Normal {
            match (to, scene) {
                (Desk::Prompt | Desk::Unreachable, Some(scene)) => self.capture(Scene { capture: Showing::Secure, ..scene }, now, out),
                (Desk::Prompt | Desk::Unreachable, None) => {
                    self.abandon(Some(CtlNo::State), CtlNo::State.word(), now, out);
                    self.suspend(OffReason::Secure, Trigger::NotLive, out);
                }
                (Desk::Lock | Desk::Signin, _) => self.locked(now, out),
                (Desk::Normal, Some(scene)) => self.capture(scene, now, out),
                (Desk::Normal, None) => {}
            }
            return self.settle_first(out);
        }
        match does {
            // Row 3: as a lock in stage 2. Allow control stays ticked.
            Does::Ends => {
                self.abandon(Some(CtlNo::Locked), CtlNo::Locked.word(), now, out);
                self.end_grant(End::Off(OffReason::Locked, Trigger::NotLive), now, out);
            }
            // Row 6: suspended until a desktop the thread can reach.
            Does::Suspended => {
                self.abandon(Some(CtlNo::State), CtlNo::State.word(), now, out);
                self.suspend(OffReason::Secure, Trigger::NotLive, out);
            }
            // Rows 1, 2 and 5.
            Does::GoesOn { face_again, .. } => {
                self.abandon(Some(CtlNo::State), CtlNo::State.word(), now, out);
                if to == Desk::Normal && (mem::take(&mut self.face_stale) || face_again) && self.face == Some(Face::Red) {
                    self.face = Some(Face::Up);
                }
                // The stop keys of this desktop, if the grant hasn't got them: sought once at each
                // change. The gate is shut for control that waits for them before the order goes.
                if to != from && let Some(grant) = self.grant.as_mut() {
                    grant.keys.arrived();
                }
                let order = self.seek_keys();
                self.go_on(scene, now, out);
                out.extend(order.map(Action::Hotkey));
            }
        }
        if matches!(to, Desk::Lock | Desk::Signin | Desk::Unreachable) {
            self.face_stale = true;
        }
        self.settle_first(out);
    }

    /// The capture was lost and opened again by itself, with no word of it between. On the secure
    /// desktop a grant that is on gets a new epoch with its wait: another prompt may have followed
    /// the one before faster than the watcher looks. Elsewhere, and during a move, nothing.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn capture_again(&mut self, scene: Scene, now: Now, out: &mut Vec<Action>) {
        let on = self.grant.as_ref().is_some_and(|grant| grant.number == scene.number && grant.suspended.is_none());
        if on && !self.moving && self.on_secure() {
            self.go_on(Some(scene), now, out);
        }
    }

    /// Control goes on after a change, in a new epoch, if the picture is one where it may be. On the
    /// normal desktop only with the face's red icon; else it waits for it.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn go_on(&mut self, scene: Option<Scene>, now: Now, out: &mut Vec<Action>) {
        let Some(grant) = &self.grant else { return };
        let (number, suspended) = (grant.number, grant.suspended.is_some());
        let fits = scene.filter(|scene| scene.number == number && scene.desktop() && !scene.paused);
        match (suspended, fits) {
            (true, Some(scene)) => self.back_or_hold(scene, now, out),
            (true, None) => {}
            (false, Some(scene)) => match self.keys_refuse() {
                Some(reason) => self.suspend(reason, Trigger::NotLive, out),
                None if self.needs_face() && !self.face_lets() => self.suspend(OffReason::Face, Trigger::NotLive, out),
                None => self.come_back(scene, now, out),
            },
            // No picture to give control on: a guard, since each way away from the picture
            // suspends as it happens.
            (false, None) => self.suspend(OffReason::NoSignal, Trigger::NotLive, out),
        }
    }

    /// Development only, `pause old` and `pause new`: whether the page's `pause` ends the grant
    /// with keep false, as helper 0.2.0 answers it, or holds it.
    #[cfg(feature = "dev")]
    pub fn pause_as_old(&mut self, old: bool) {
        self.pause_old = old;
    }

    /// The split build: control is on the normal desktop only while a face the core started has
    /// reported the red icon shown. Called once, at start, before any face runs.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn need_face(&mut self) {
        self.face = Some(Face::Missing);
    }

    /// The split build: the face reports what it shows, the red icon or another. A grant held for
    /// the face comes back on a new epoch once the red icon is shown on the normal desktop. Another
    /// icon brings nothing back, and takes nothing away.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn face_shown(&mut self, red: bool, scene: Option<Scene>, now: Now, out: &mut Vec<Action>) {
        if self.face.is_none() {
            return;
        }
        self.face = Some(if red { Face::Red } else { Face::Up });
        let Some(grant) = &self.grant else { return };
        let (number, held) = (grant.number, grant.suspended == Some(OffReason::Face));
        if red
            && held
            && let Some(scene) = scene.filter(|scene| scene.number == number && scene.desktop() && !scene.paused)
        {
            // Not where control can't be: a desktop the thread can't reach, or the secure desktop
            // under normal.
            self.back_or_hold(scene, now, out);
        }
    }

    /// The split build: the face ended. A grant that is on is suspended until a new face reports
    /// the red icon; the third end inside a minute (`third`) ends it.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn face_gone(&mut self, third: bool, now: Now, out: &mut Vec<Action>) {
        if self.face.is_none() {
            return;
        }
        self.face = Some(Face::Missing);
        if third {
            self.end_grant(End::Off(OffReason::FaceGone, Trigger::NotLive), now, out);
        } else {
            self.suspend(OffReason::Face, Trigger::NotLive, out);
        }
    }

    /// Whether a face lets control be on: one reported the red icon, or there is no face rule.
    fn face_lets(&self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        return self.face.is_none_or(|face| face == Face::Red);
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        true
    }

    /// A grant that would come back now, but for `reason`: it has no face to show it, or the stop
    /// keys aren't there. It stays suspended, and the page hears why. Said once.
    fn hold(&mut self, reason: OffReason, out: &mut Vec<Action>) {
        let epoch = self.link.as_ref().map_or(0, |link| link.epoch);
        let Some(grant) = self.grant.as_mut() else { return };
        if grant.suspended == Some(reason) {
            return;
        }
        grant.suspended = Some(reason);
        let (number, g) = (grant.number, grant.g);
        self.tell(number, HelperMessage::Control(ControlNow::Off { g, r: reason }), out);
        out.push(control_line(number, g, false, epoch, reason.word(), true));
    }

    /// Comes back now if the stop keys and a face let it, else waits for them. Where control can't
    /// be, it stays suspended. On the secure desktop under full no face is needed: nothing at the PC
    /// shows there.
    fn back_or_hold(&mut self, scene: Scene, now: Now, out: &mut Vec<Action>) {
        if self.shut() {
            return;
        }
        match self.keys_refuse() {
            // The stop thread's answer is on its way, and brings this here again.
            Some(OffReason::Secure) => {}
            Some(reason) => self.hold(reason, out),
            None if !self.needs_face() || self.face_lets() => self.come_back(scene, now, out),
            None => self.hold(held_reason(), out),
        }
    }

    /// The desktop whose stop keys control needs now. None where control can't be.
    fn stop_need(&self) -> Option<StopDesk> {
        match (self.shut(), self.on_secure()) {
            (true, _) => None,
            (false, true) => Some(StopDesk::Secure),
            (false, false) => Some(StopDesk::Normal),
        }
    }

    /// Why the stop keys keep control off here, with these sets: `nostop` when Windows refused this
    /// desktop's, `secure` while an answer is awaited, and `stop_first` on the secure desktop until
    /// a press was heard there once.
    fn keys_keep_off(&self, keys: &KeySets) -> Option<OffReason> {
        match keys.stands(self.stop_need()?) {
            Stand::Refused => Some(OffReason::NoStop),
            Stand::Waiting => Some(OffReason::Secure),
            Stand::Held if self.unheard() => Some(OffReason::StopFirst),
            Stand::Held => None,
        }
    }

    /// Why the stop keys keep the grant off here, if they do.
    fn keys_refuse(&self) -> Option<OffReason> {
        self.grant.as_ref().and_then(|grant| self.keys_keep_off(&grant.keys))
    }

    /// The order that fetches this desktop's stop keys for the grant, when it hasn't got them and
    /// they weren't sought since the desktop came.
    fn seek_keys(&mut self) -> Option<HotkeyOrder> {
        let need = self.stop_need()?;
        let grant = self.grant.as_mut()?;
        grant.keys.seek(grant.g, need)
    }

    /// The secure desktop shows, and the stop keys were never heard there.
    fn unheard(&self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        return self.on_secure() && !self.heard;
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        false
    }

    /// Why the first press refuses a new ask on the lock screen or the sign-in screen: `nostop` when
    /// the keys can't even be set there, else `stop_first`.
    fn unheard_refusal(&self) -> Option<CtlNo> {
        #[cfg(any(feature = "dev", feature = "inject"))]
        if self.unheard() && matches!(self.first, First::Refused(..)) {
            return Some(CtlNo::NoStop);
        }
        self.unheard().then_some(CtlNo::StopFirst)
    }

    /// Holds the stop keys on the secure desktop with no grant, while it shows and no press was heard
    /// there yet: so the first press needs no grant. Given back as soon as any of that ends. A grant
    /// has its own set. No ask is being set up here then: without the mark it is refused.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn settle_first(&mut self, out: &mut Vec<Action>) {
        if self.moving {
            return;
        }
        let wanted = self.unheard() && !self.saving && self.grant.is_none();
        if wanted && self.first == First::Off {
            self.first = First::Asked(FIRST_TRIES - 1);
            out.push(Action::Hotkey(HotkeyOrder::HoldFirst { again: false }));
        } else if !wanted && self.first != First::Off {
            self.first = First::Off;
            out.push(Action::Hotkey(HotkeyOrder::DropFirst));
        }
    }

    /// The stop thread's answer about the set for the first press.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn first_held(&mut self, missing: Forms, now: Now) {
        let left = match self.first {
            First::Off => return,
            First::Asked(left) | First::Refused(left, _) => left,
            First::Held => FIRST_TRIES - 1,
        };
        self.first = if missing.any() { First::Refused(left, now.at + FIRST_AGAIN) } else { First::Held };
    }

    /// The stop hotkey was pressed on the secure desktop. With a grant, an ask or a clean-up it is
    /// the full stop, as on the normal desktop. While the secure desktop shows it is also the first
    /// press, if none was heard: its mark goes to be saved, and counts once it is. With nothing
    /// standing it is that alone: no stop lasts, and Allow control stays ticked.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn secure_stop(&mut self, now: Now, out: &mut Vec<Action>) {
        let first = self.unheard() && !self.moving && !self.saving;
        self.saving |= first;
        self.stop_on(StopBy::Hotkey, StopDesk::Secure, now, out);
        if first {
            out.push(Action::SaveStopHeard);
        }
    }

    /// The mark of the first press was saved, or couldn't be. Not saved, it isn't set: the secure
    /// desktop stays without control, the keys are held again, and the next press tries again.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn heard_saved(&mut self, saved: bool, out: &mut Vec<Action>) {
        if !mem::take(&mut self.saving) {
            return;
        }
        if saved {
            self.heard = true;
            out.push(log("stop_first", vec![("heard", true.into())]));
        }
        self.settle_first(out);
    }

    /// The stop thread of `desk` ended by itself, so no key is heard on that desktop any more. The
    /// grant ends and an ask is dropped, whichever desktop shows: the sets they count on are not what
    /// they were. Allow control stays ticked, as the owner stopped nothing. From then on every form on
    /// that desktop counts as refused, as with a thread that never ran. So with the normal desktop's
    /// gone no new grant is made, and with the secure desktop's gone control stays off there. The set
    /// for the first press went with the secure desktop's thread, and is not tried again.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn stop_thread_ended(&mut self, desk: StopDesk, now: Now, out: &mut Vec<Action>) {
        self.abandon(Some(CtlNo::Error), CtlNo::Error.word(), now, out);
        self.end_grant(End::Off(OffReason::Error, Trigger::Ended), now, out);
        if desk == StopDesk::Secure && self.first != First::Off {
            self.first = First::Refused(0, now.at);
        }
    }

    /// Control stands on the secure desktop under full: each new epoch waits `SECURE_WAIT`.
    fn on_secure(&self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        return desk::place(self.desk, self.reach) == desk::Place::Secure;
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        false
    }

    /// Control can't be on: the thread can't reach the desktop or is on its way to another, or
    /// normal keeps off the secure one.
    fn shut(&self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        return self.moving || desk::place(self.desk, self.reach) == desk::Place::Shut;
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        false
    }

    /// The face rule holds here: the normal desktop, where the face shows the red icon.
    fn needs_face(&self) -> bool {
        !self.on_secure()
    }

    /// The wait the desktop gives each new epoch: `SECURE_WAIT` on the secure desktop, else none.
    fn desk_wait(&self) -> Duration {
        #[cfg(any(feature = "dev", feature = "inject"))]
        if self.on_secure() {
            return SECURE_WAIT;
        }
        Duration::ZERO
    }

    /// Why the desktop refuses a new ask, if it does: under full, a prompt, a desktop the thread
    /// can't reach, or a move still under way; under normal, any but the normal desktop.
    fn desk_refusal(&self) -> Option<CtlNo> {
        #[cfg(any(feature = "dev", feature = "inject"))]
        if self.moving {
            return Some(CtlNo::State);
        }
        #[cfg(any(feature = "dev", feature = "inject"))]
        return desk::ask(self.desk, self.reach).err();
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        None
    }

    /// What the PC should show about control now.
    pub fn view(&self) -> ControlView {
        ControlView {
            since: self.grant.as_ref().map(|grant| grant.since_unix),
            allow: self.allow,
            bonded: self.bonded,
            elevated: self.elevated,
            hotkey_taken: self.hotkey_taken,
        }
    }

    /// The grant that stands, on or suspended.
    pub fn granted(&self) -> Option<u64> {
        self.grant.as_ref().map(|grant| grant.g)
    }

    /// A grant is live or being set up, a clean-up included: the bond refuses `bond_ask` then.
    pub fn granting(&self) -> bool {
        self.grant.is_some() || !matches!(self.ask, Ask::Idle)
    }

    /// When control next needs a tick: the end of an ask's 2 s, the next try for the set for the
    /// first press, or the lock picture's Space or the end of its try.
    pub fn next_deadline(&self) -> Option<Instant> {
        let ask = match &self.ask {
            Ask::Idle => None,
            Ask::SettingUp(setting) => Some(setting.asked + SET_UP_WAIT),
            Ask::CleaningUp { until, .. } => Some(*until),
        };
        #[cfg(any(feature = "dev", feature = "inject"))]
        {
            let first = if let First::Refused(1.., at) = self.first { Some(at) } else { None };
            // Space waits for the input thread's word on Ctrl, so it is due only once that came.
            let lock = self.lock_try.as_ref().map(|tried| tried.space_at.filter(|_| tried.found.is_some()).unwrap_or(tried.ends));
            [ask, first, lock].into_iter().flatten().min()
        }
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        ask
    }

    /// `ctl` opened on link `number`, and `hello` went out: `ctl_state` follows it.
    pub fn ctl_opened(&mut self, number: u64, out: &mut Vec<Action>) {
        self.link = Some(LinkNow { number, epoch: 0 });
        out.push(send(number, self.state_message()));
    }

    /// The page's `ctl_ask`: a grant of the same session ends, the number is picked and published,
    /// then the checks, in the design's order, then the first step of setting up. Another
    /// session's grant, or an ask setting up or cleaning up, is `busy`.
    pub fn ask(&mut self, a: u16, want: Can, scene: Scene, now: Now, out: &mut Vec<Action>) {
        let number = scene.number;
        out.push(log("ctl_asked", vec![("session", number.into()), ("ask", a.into()), ("want", channel::can_words(want))]));
        // The helper holds a grant only for a page that will take it back. A page never asks while
        // it holds its grant, so an ask from the grant's own session ends it first, as `ctl_end`
        // does, whether it is on or suspended for any reason. Then the ask is judged as a new one.
        if self.grant.as_ref().is_some_and(|grant| grant.number == number) {
            self.end_grant(End::Off(OffReason::Ended, Trigger::Ended), now, out);
        }
        // Published before the checks: a stop from here on shuts this grant's gate before it opens.
        self.newest += 1;
        let g = self.newest;
        out.push(Action::PublishGrant(g));
        while self.asks.front().is_some_and(|at| now.at.saturating_duration_since(*at) >= ASK_WINDOW) {
            self.asks.pop_front();
        }
        self.asks.push_back(now.at);
        if self.asks.len() > ASKS_MOST + 1 {
            self.asks.pop_front();
        }
        let refusal = if self.elevated {
            Some(CtlNo::Elevated)
        } else if !self.bonded || !scene.under_bond {
            Some(CtlNo::NotBonded)
        } else if !self.allow {
            Some(CtlNo::Off)
        } else if scene.locked {
            Some(CtlNo::Locked)
        } else if let Some(reason) = self.desk_refusal() {
            Some(reason)
        } else if !scene.desktop() || scene.paused {
            Some(CtlNo::State)
        } else if let Some(reason) = self.unheard_refusal() {
            Some(reason)
        } else if !matches!(self.ask, Ask::Idle) || self.grant.is_some() {
            Some(CtlNo::Busy)
        } else if self.asks.len() > ASKS_MOST {
            Some(CtlNo::TooMany)
        } else {
            None
        };
        if let Some(reason) = refusal {
            self.tell(number, HelperMessage::CtlNo { a, r: reason }, out);
            out.push(refused_line(number, a, reason.word(), Detail::None, false));
            return;
        }
        let can = Can { ptr: want.ptr && BUILD_CAN.ptr, key: want.key && BUILD_CAN.key, txt: want.txt && BUILD_CAN.txt };
        let keys = KeySets::default();
        // Stage 3, step 2, rule 12: in an away session the mark of the lock owed is written and
        // flushed before anything of the input; the self-check follows its save (`lock_owed`).
        let waits = if scene.away { Wait::Owed } else { Wait::SelfCheck };
        self.ask = Ask::SettingUp(SettingUp { a, g, can, number, asked: now.at, waits, hotkey: false, keys, dbl: None });
        if scene.away {
            out.push(Action::OweLock { number, g });
        } else {
            out.push(Action::Input { number, order: InputOrder::SelfCheck { g, w: scene.w, h: scene.h } });
        }
    }

    /// The page's `lock_open`: the helper makes the one press that takes Windows' lock picture away,
    /// so the PIN box shows. The checks come in the design's order, and every one past the first
    /// three counts. It is not control: no grant number is picked, no epoch begins, no lock is owed,
    /// and the gate stays shut. Ctrl goes out now. `lock_tick` sends Space, and the try ends with one
    /// answer, whatever comes.
    pub fn lock_open(&mut self, scene: Option<Scene>, now: Now, out: &mut Vec<Action>) {
        let Some(number) = self.link.as_ref().map(|link| link.number) else { return };
        let refusal = if self.elevated {
            Some(LockWord::Elevated)
        } else if !self.bonded || scene.is_some_and(|scene| !scene.under_bond) {
            Some(LockWord::NotBonded)
        } else if !self.allow {
            Some(LockWord::Off)
        } else if self.lock_too_many(now) {
            Some(LockWord::TooMany)
        } else if self.granting() || self.lock_trying() {
            Some(LockWord::Busy)
        } else if !self.on_lock_picture(scene) {
            Some(LockWord::State)
        } else {
            None
        };
        if let Some(r) = refusal {
            return self.lock_answer(number, false, r, None, None, out);
        }
        #[cfg(any(feature = "dev", feature = "inject"))]
        {
            self.lock_tries += 1;
            let (n, key) = (self.lock_tries, LockKey::Ctrl);
            let (space_at, ends) = (Some(now.at + LOCK_SPACE), now.at + LOCK_ENDS);
            self.lock_try = Some(LockTry { n, number, key, found: None, ctrl_found: None, space_at, ends });
            out.push(Action::Input { number, order: InputOrder::LockOpen { n, key } });
        }
    }

    /// Counts a `lock_open`, the refused ones too, as an ask is. Whether it came under 2 s after the
    /// last one, or is over five in a minute.
    fn lock_too_many(&mut self, now: Now) -> bool {
        let soon = self.lock_asks.back().is_some_and(|at| now.at.saturating_duration_since(*at) < LOCK_ASK_GAP);
        while self.lock_asks.front().is_some_and(|at| now.at.saturating_duration_since(*at) >= ASK_WINDOW) {
            self.lock_asks.pop_front();
        }
        self.lock_asks.push_back(now.at);
        if self.lock_asks.len() > ASKS_MOST + 1 {
            self.lock_asks.pop_front();
        }
        soon || self.lock_asks.len() > ASKS_MOST
    }

    /// Windows' lock picture is up, on the normal desktop, where the input thread stands too, and the
    /// page is there to see it. A build with no core has no watcher, so it never knows.
    fn on_lock_picture(&self, scene: Option<Scene>) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        return self.reach == Reach::Full
            && !self.moving
            && self.desk == Desk::Normal
            && scene.is_some_and(|scene| scene.lock_picture && !scene.paused);
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        {
            let _ = scene;
            false
        }
    }

    /// A try is under way.
    fn lock_trying(&self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        return self.lock_try.is_some();
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        false
    }

    /// The clock for a try. At 2 s it is over: neither key opened the box. At 1 s Space goes out, once,
    /// if Windows took Ctrl and the lock picture is still up; with the picture gone the try is
    /// dropped. A clock that comes only after the 2 s sends no Space.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn lock_tick(&mut self, scene: Option<Scene>, now: Now, out: &mut Vec<Action>) {
        let up = self.on_lock_picture(scene);
        let Some(tried) = self.lock_try.as_mut() else { return };
        if now.at >= tried.ends {
            return self.lock_ends(false, LockWord::None, out);
        }
        if tried.space_at.is_some_and(|at| now.at >= at) {
            if !up {
                return self.lock_dropped(out);
            }
            if tried.found.is_some() {
                tried.space_at = None;
                tried.key = LockKey::Space;
                tried.ctrl_found = tried.found.take();
                out.push(Action::Input { number: tried.number, order: InputOrder::LockOpen { n: tried.n, key: LockKey::Space } });
            }
        }
    }

    /// The input thread's word on try `n`'s `key`. A press keeps the try going, and what had the
    /// keyboard then is kept for the log; a no ends it. But a Space refused because the lock picture
    /// is gone there does not: Ctrl may have opened the box with the watcher's read still to come. No
    /// Space went out then, so Ctrl is the last key again, and the desk's read or the 2 s end the try.
    /// A word on an older try or key is nothing.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn lock_pressed(&mut self, n: u64, key: LockKey, result: LockPress, out: &mut Vec<Action>) {
        let Some(tried) = self.lock_try.as_mut().filter(|tried| tried.n == n && tried.key == key) else { return };
        if key == LockKey::Space && matches!(result, LockPress::OtherDesktop | LockPress::NotLocked) {
            tried.key = LockKey::Ctrl;
            tried.found = tried.ctrl_found;
            return;
        }
        tried.found = Some(result.word());
        match result {
            LockPress::Pressed(_) => {}
            LockPress::Failed => self.lock_ends(false, LockWord::Error, out),
            LockPress::Grant | LockPress::Desk | LockPress::Unread | LockPress::NotLocked | LockPress::OtherDesktop | LockPress::Own => {
                self.lock_ends(false, LockWord::State, out);
            }
        }
    }

    /// The input desktop reads as `to`, before any thread moves there. The lock screen's own desktop
    /// is the PIN box: the try is over, and the last key pressed opened it. Any other ends it too.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn lock_desk(&mut self, to: Desk, out: &mut Vec<Action>) {
        let Some(tried) = &self.lock_try else { return };
        let word = match tried.key {
            LockKey::Ctrl => LockWord::Ctrl,
            LockKey::Space => LockWord::Space,
        };
        if to == Desk::Lock { self.lock_ends(true, word, out) } else { self.lock_dropped(out) }
    }

    /// Something else happened: an unlock at the PC, an untick, a stop, an ask, the session's end. A
    /// try under way is over, and no other key goes out for it.
    pub fn lock_dropped(&mut self, out: &mut Vec<Action>) {
        #[cfg(any(feature = "dev", feature = "inject"))]
        self.lock_ends(false, LockWord::State, out);
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        let _ = out;
    }

    /// The try under way, if there is one, ends with its answer.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn lock_ends(&mut self, ok: bool, r: LockWord, out: &mut Vec<Action>) {
        if let Some(tried) = self.lock_try.take() {
            self.lock_answer(tried.number, ok, r, Some(tried.key.word()), tried.found, out);
        }
    }

    /// The answer to a `lock_open`, on the link that is open, and its line: the last key sent and
    /// what the input thread said of it, where there was one.
    fn lock_answer(&self, number: u64, ok: bool, r: LockWord, key: Option<&'static str>, found: Option<&'static str>, out: &mut Vec<Action>) {
        self.tell(number, HelperMessage::LockOpen { ok, r }, out);
        let mut fields = vec![("session", number.into()), ("ok", ok.into()), ("r", r.word().into())];
        fields.extend(key.map(|key| ("key", key.into())));
        fields.extend(found.map(|found| ("found", found.into())));
        out.push(log("lock_open", fields));
    }

    /// Stage 3, step 2, Part F: the mark of the lock owed for grant `g` was saved, or not. Saved, the
    /// self-check is next; not saved, the ask is refused `error`. With Lock the PC after away control
    /// unticked there is none, and the self-check is next. Logged as `lock_owed`, where `saved` is
    /// true only for a mark that was saved, and `end_lock` false only for the untick.
    pub fn lock_owed(&mut self, g: u64, owed: Owed, scene: Option<Scene>, out: &mut Vec<Action>) {
        let current = matches!(&self.ask, Ask::SettingUp(setting) if setting.g == g && setting.waits == Wait::Owed);
        if !current {
            return self.came_late(g, Wait::Owed);
        }
        let Ask::SettingUp(setting) = mem::replace(&mut self.ask, Ask::Idle) else { return };
        let (saved, end_lock) = (owed == Owed::Saved, owed != Owed::Off);
        out.push(log("lock_owed", vec![("session", setting.number.into()), ("grant", g.into()), ("saved", saved.into()), ("end_lock", end_lock.into())]));
        if owed == Owed::Failed {
            return self.failed(&setting, CtlNo::Error, Detail::What("owed"), out);
        }
        let Some(scene) = scene.filter(|scene| scene.number == setting.number) else {
            // The link went without telling control: nothing goes out, as at `inp_added`.
            out.push(refused_line(setting.number, setting.a, Trigger::Link.name(), Detail::None, true));
            return;
        };
        let number = setting.number;
        self.ask = Ask::SettingUp(SettingUp { waits: Wait::SelfCheck, ..setting });
        out.push(Action::Input { number, order: InputOrder::SelfCheck { g, w: scene.w, h: scene.h } });
    }

    /// The newest grant number picked: 0 before the first ask.
    pub fn newest_grant(&self) -> u64 {
        self.newest
    }

    /// Stage 3, step 2, Part F (rule 13): the lock an away chain owes is to be paid now. A grant that
    /// still stands is ended first, released, as at Lock PC, and an ask setting up is dropped, so
    /// every key is let go before the lock.
    pub fn end_for_lock(&mut self, now: Now, out: &mut Vec<Action>) {
        self.abandon(None, Trigger::Ended.name(), now, out);
        if self.grant.is_some() {
            out.push(Action::RaiseStop);
            self.end_grant(End::Off(OffReason::Locked, Trigger::Ended), now, out);
        }
    }

    /// Stage 3, step 2, Part G (rule 9): Allow away from home was unticked, a stop at the PC. An ask
    /// setting up is refused (`off`) and a grant ends, as at Stop control; Allow control stays as it
    /// is, so a home session's control can be asked for again.
    pub fn away_off(&mut self, now: Now, out: &mut Vec<Action>) {
        self.abandon(Some(CtlNo::Off), CtlNo::Off.word(), now, out);
        self.end_grant(End::Off(OffReason::Tray, Trigger::Ended), now, out);
    }

    /// The sink's self-check for grant `g`. Passed: the stop hotkey is next.
    pub fn self_checked(&mut self, g: u64, result: Result<Option<u32>, u8>, out: &mut Vec<Action>) {
        let Ask::SettingUp(setting) = &mut self.ask else {
            return self.came_late(g, Wait::SelfCheck);
        };
        if setting.g != g || setting.waits != Wait::SelfCheck {
            return self.came_late(g, Wait::SelfCheck);
        }
        match result {
            Ok(dbl) => {
                setting.dbl = dbl;
                setting.waits = Wait::Hotkey;
                // The normal desktop's set first, alone: if Windows gives only one, it is this one.
                out.push(Action::Hotkey(setting.keys.first(g, StopDesk::Normal)));
            }
            Err(part) => {
                let Ask::SettingUp(setting) = mem::replace(&mut self.ask, Ask::Idle) else { return };
                self.failed(&setting, CtlNo::Dpi, Detail::Step(part), out);
            }
        }
    }

    /// A stop thread's result for grant `g` on `desk`: the forms Windows refused, none when all four
    /// were given. No hotkey on the normal desktop, no grant: any form missing gives the rest back,
    /// and the ask is refused. The secure desktop's set is asked for after it. Refused, it keeps no
    /// grant from the normal desktop; it is taken again once its own desktop shows.
    pub fn hotkey_registered(&mut self, g: u64, desk: StopDesk, missing: Forms, scene: Option<Scene>, now: Now, out: &mut Vec<Action>) {
        if let Some(grant) = self.grant.as_mut().filter(|grant| grant.g == g) {
            grant.keys.answered(desk, !missing.any());
            return self.keys_answered(scene, now, out);
        }
        match &mut self.ask {
            Ask::SettingUp(setting) if setting.g == g && setting.hotkey => {
                setting.keys.answered(desk, !missing.any());
                return self.secure_set_up(out);
            }
            Ask::SettingUp(setting) if setting.g == g && setting.waits == Wait::Hotkey && desk == StopDesk::Normal => {}
            _ => {
                // An ask that was abandoned or ran out: its hotkey goes back as soon as the result is in.
                out.push(Action::Hotkey(HotkeyOrder::GiveBack { g }));
                return self.came_late(g, if desk == StopDesk::Normal { Wait::Hotkey } else { Wait::Secure });
            }
        }
        if missing.any() {
            let Ask::SettingUp(setting) = mem::replace(&mut self.ask, Ask::Idle) else { return };
            out.push(Action::Hotkey(HotkeyOrder::GiveBack { g }));
            out.push(log("hotkey", vec![("what", "taken".into()), ("missing", missing.words())]));
            self.hotkey_taken = true;
            self.failed(&setting, CtlNo::NoHotkey, Detail::None, out);
            return;
        }
        let on_secure = self.on_secure();
        if let Ask::SettingUp(setting) = &mut self.ask {
            setting.hotkey = true;
            setting.keys.answered(desk, true);
            if TWO_DESKTOPS {
                out.push(Action::Hotkey(setting.keys.first(g, StopDesk::Secure)));
            }
            if on_secure {
                // The lock screen or the sign-in screen: no grant there without its own set.
                setting.waits = Wait::Secure;
                return;
            }
            setting.waits = Wait::Inp;
            out.push(Action::AddInp { number: setting.number, g });
        }
    }

    /// The stop keys' set on `desk` was given back for grant `g`, so the other desktop's can be taken.
    pub fn hotkey_room(&mut self, g: u64, desk: StopDesk, scene: Option<Scene>, now: Now, out: &mut Vec<Action>) {
        let need = self.stop_need();
        if let Some(grant) = self.grant.as_mut().filter(|grant| grant.g == g) {
            let order = grant.keys.room_made(g, desk, need);
            out.extend(order.map(Action::Hotkey));
            return self.keys_answered(scene, now, out);
        }
        match &mut self.ask {
            Ask::SettingUp(setting) if setting.g == g => {
                let order = setting.keys.room_made(g, desk, need);
                out.extend(order.map(Action::Hotkey));
            }
            _ => self.came_late(g, Wait::Secure),
        }
    }

    /// A stop thread answered for the grant: the next order, if this desktop's set needs one, and
    /// control back if it waited for this, or the word that it can't come.
    fn keys_answered(&mut self, scene: Option<Scene>, now: Now, out: &mut Vec<Action>) {
        let order = self.seek_keys();
        out.extend(order.map(Action::Hotkey));
        let Some(grant) = &self.grant else { return };
        let (number, suspended) = (grant.number, grant.suspended.is_some());
        if suspended && let Some(scene) = scene.filter(|scene| scene.number == number && scene.desktop() && !scene.paused) {
            self.back_or_hold(scene, now, out);
        }
    }

    /// An ask on the lock screen or the sign-in screen waits for the secure desktop's set: held,
    /// `inp` is next. Refused, it is taken again once the normal desktop's made room. Refused still,
    /// the ask is refused `nostop`.
    fn secure_set_up(&mut self, out: &mut Vec<Action>) {
        let Ask::SettingUp(setting) = &mut self.ask else { return };
        if setting.waits != Wait::Secure {
            return;
        }
        let g = setting.g;
        match setting.keys.stands(StopDesk::Secure) {
            Stand::Waiting => {}
            Stand::Held => {
                setting.waits = Wait::Inp;
                out.push(Action::AddInp { number: setting.number, g });
            }
            Stand::Refused => {
                if let Some(order) = setting.keys.seek(g, StopDesk::Secure) {
                    return out.push(Action::Hotkey(order));
                }
                let Ask::SettingUp(setting) = mem::replace(&mut self.ask, Ask::Idle) else { return };
                out.push(Action::Hotkey(HotkeyOrder::GiveBack { g }));
                self.failed(&setting, CtlNo::NoStop, Detail::None, out);
            }
        }
    }

    /// The link's result for grant `g`'s `inp`. Added: the grant is given, and its first epoch
    /// begins. Not added (`apply()` gave an offer, which was dropped): the hotkey goes back and the
    /// ask is refused `error`.
    pub fn inp_added(&mut self, number: u64, g: u64, added: bool, scene: Option<Scene>, now: Now, out: &mut Vec<Action>) {
        let current = matches!(&self.ask, Ask::SettingUp(setting) if setting.g == g && setting.waits == Wait::Inp);
        if !current {
            if added {
                out.push(Action::CloseInp { number, g });
            }
            return self.came_late(g, Wait::Inp);
        }
        let Ask::SettingUp(setting) = mem::replace(&mut self.ask, Ask::Idle) else { return };
        if !added {
            out.push(Action::Hotkey(HotkeyOrder::GiveBack { g }));
            return self.failed(&setting, CtlNo::Error, Detail::What("channel"), out);
        }
        let Some(scene) = scene.filter(|scene| scene.number == setting.number) else {
            // The link went without telling control: nothing is shown, everything goes back, and
            // the log says the ask was dropped with the link, as `link_gone` would.
            out.push(Action::CloseInp { number, g });
            out.push(Action::Hotkey(HotkeyOrder::GiveBack { g }));
            out.push(refused_line(setting.number, setting.a, Trigger::Link.name(), Detail::None, true));
            return;
        };
        if !scene.desktop() || scene.paused || self.desk_refusal().is_some() || self.keys_keep_off(&setting.keys).is_some() {
            // Each way away from the desktop abandons the ask as it happens, and `inp` is asked for
            // only with this desktop's stop keys held, so this is only a guard: nothing is given
            // without the desktop to give, or the keys to stop it.
            out.push(Action::CloseInp { number, g });
            out.push(Action::Hotkey(HotkeyOrder::GiveBack { g }));
            return self.failed(&setting, CtlNo::State, Detail::None, out);
        }
        // The split build: each grant waits for the face to report its own red icon, so one
        // reported before it doesn't count.
        #[cfg(any(feature = "dev", feature = "inject"))]
        if self.face == Some(Face::Red) {
            self.face = Some(Face::Up);
        }
        let held = self.needs_face() && !self.face_lets();
        let epoch = if held { None } else { self.next_epoch() };
        if !held && epoch.is_none() {
            out.push(Action::CloseInp { number, g });
            out.push(Action::Hotkey(HotkeyOrder::GiveBack { g }));
            return self.failed(&setting, CtlNo::Error, Detail::What("epochs"), out);
        }
        let SettingUp { a, can, dbl, keys, .. } = setting;
        out.push(Action::NotifyControl);
        out.push(send(number, HelperMessage::Grant { a, g, can, dbl }));
        let granted = log(
            "ctl_granted",
            vec![("session", number.into()), ("ask", a.into()), ("grant", g.into()), ("can", channel::can_words(can))],
        );
        let suspended = match epoch {
            Some(epoch) => {
                // A grant begun on the lock screen or the sign-in screen waits as a move there does.
                let quiet = self.desk_wait();
                out.push(Action::Input { number, order: InputOrder::Begin { g, can, epoch, w: scene.w, h: scene.h, quiet } });
                out.push(send(number, HelperMessage::Control(ControlNow::On { g, e: epoch, r: OnReason::Granted })));
                out.push(granted);
                out.push(control_line(number, g, true, epoch, OnReason::Granted.word(), true));
                None
            }
            // Held for the face: no epoch begins until it reports the red icon.
            None => {
                let reason = held_reason();
                let epoch = self.link.as_ref().map_or(0, |link| link.epoch);
                out.push(send(number, HelperMessage::Control(ControlNow::Off { g, r: reason })));
                out.push(granted);
                out.push(control_line(number, g, false, epoch, reason.word(), true));
                Some(reason)
            }
        };
        self.grant = Some(Grant { g, can, number, since: now.at, since_unix: now.unix, suspended, away: false, keys });
        self.hotkey_taken = false;
    }

    /// The page's `ctl_end`: ends the live grant, whichever it is, and drops an ask that is setting
    /// up. With neither, nothing.
    pub fn ctl_end(&mut self, now: Now, out: &mut Vec<Action>) {
        self.abandon(None, Trigger::Ended.name(), now, out);
        self.end_grant(End::Off(OffReason::Ended, Trigger::Ended), now, out);
    }

    /// The page's `lock_pc`: taken only while a grant stands. The stopped mark is raised, the grant
    /// ends, then the PC is locked.
    pub fn lock_pc(&mut self, now: Now, out: &mut Vec<Action>) {
        let Some(grant) = &self.grant else { return };
        let (number, g) = (grant.number, grant.g);
        out.push(Action::RaiseStop);
        self.end_grant(End::Off(OffReason::LockPc, Trigger::Ended), now, out);
        out.push(Action::LockPc { number, g });
    }

    /// The core's own read of the lock, 2 s after Lock PC for grant `g` of session `number` asked
    /// the face (`asked`: the face took the message). Logged as `lock_pc`. A PC that did not lock is
    /// told to the page that asked, once: this read is the only one for that Lock PC.
    pub fn lock_checked(&mut self, number: u64, g: u64, asked: bool, locked: bool, out: &mut Vec<Action>) {
        out.push(log(
            "lock_pc",
            vec![("session", number.into()), ("grant", g.into()), ("asked", asked.into()), ("locked", locked.into())],
        ));
        if !locked {
            self.tell(number, HelperMessage::NotLocked, out);
        }
    }

    /// The page's `pause`, the phone's app gone to the background: an ask is abandoned, and a grant
    /// is held. It is suspended as at a prompt, with `control` off / `paused` and keep true; `inp`,
    /// the hotkey and the red icon stay. Every stop and a lock still end it, and the session's end
    /// after stage 1's 60 s does too. A grant suspended already stays so, with nothing more said.
    pub fn pause(&mut self, now: Now, out: &mut Vec<Action>) {
        self.abandon(Some(CtlNo::State), CtlNo::State.word(), now, out);
        #[cfg(feature = "dev")]
        if self.pause_old {
            self.end_grant(End::Off(OffReason::PausedOld, Trigger::Pause), now, out);
            return;
        }
        let Some(grant) = self.grant.as_mut() else { return };
        grant.away = true;
        self.suspend(OffReason::Paused, Trigger::Pause, out);
    }

    /// The page's `resume`, inside stage 1's 60 s: a held grant comes back on a new epoch, with the
    /// return's quiet time, if the picture is one where control may be (the desktop, unlocked).
    /// Else it stays suspended, and comes back when the desktop shows.
    pub fn resume(&mut self, scene: Scene, now: Now, out: &mut Vec<Action>) {
        let Some(grant) = &self.grant else { return };
        if grant.number == scene.number && grant.suspended.is_some() && scene.desktop() && !scene.paused {
            self.back_or_hold(scene, now, out);
        }
    }

    /// The PC locked, or Windows' session went away (one of the four session codes): ends a grant,
    /// abandons an ask.
    pub fn locked(&mut self, now: Now, out: &mut Vec<Action>) {
        self.lock_dropped(out);
        self.abandon(Some(CtlNo::Locked), CtlNo::Locked.word(), now, out);
        self.end_grant(End::Off(OffReason::Locked, Trigger::NotLive), now, out);
    }

    /// What the capture shows changed. Away from the desktop: an ask is abandoned and a grant is
    /// suspended. Back: a suspended grant comes back on a new epoch.
    pub fn capture(&mut self, scene: Scene, now: Now, out: &mut Vec<Action>) {
        if !scene.desktop() {
            self.abandon(Some(CtlNo::State), CtlNo::State.word(), now, out);
        }
        let Some(grant) = &self.grant else { return };
        if grant.number != scene.number {
            return;
        }
        match grant.suspended {
            None if !scene.desktop() => self.suspend(suspension(scene.capture), Trigger::NotLive, out),
            Some(_) if scene.desktop() && !scene.paused => self.back_or_hold(scene, now, out),
            _ => {}
        }
    }

    /// The picture's size changed, and `hello` is to say it. With control on: release all and a new
    /// epoch first, then `hello`, then `control` on / `back`. The new epoch's `begin` comes before
    /// `hello`, so no packet of the old epoch is applied at the new size.
    pub fn resize(&mut self, scene: Scene, hello: HelperMessage, now: Now, out: &mut Vec<Action>) {
        let on = self.grant.as_ref().is_some_and(|grant| grant.number == scene.number && grant.suspended.is_none());
        if !scene.desktop() {
            // No picture: an ask is abandoned, and a grant that is on is suspended.
            out.push(send(scene.number, hello));
            self.abandon(Some(CtlNo::State), CtlNo::State.word(), now, out);
            if on {
                self.suspend(suspension(scene.capture), Trigger::NotLive, out);
            }
            return;
        }
        // During a move to another desktop the new epoch begins at its end, at the new size.
        if !on || self.shut() {
            return out.push(send(scene.number, hello));
        }
        match self.next_epoch() {
            Some(epoch) => {
                let Some(grant) = &self.grant else { return };
                let (g, can) = (grant.g, grant.can);
                // No wait of its own but the desktop's: the gate keeps what is left of the epoch's
                // before, if that is longer.
                let quiet = self.desk_wait();
                let order = InputOrder::Begin { g, can, epoch, w: scene.w, h: scene.h, quiet };
                out.push(Action::Input { number: scene.number, order });
                out.push(send(scene.number, hello));
                out.push(send(scene.number, HelperMessage::Control(ControlNow::On { g, e: epoch, r: OnReason::Back })));
                out.push(control_line(scene.number, g, true, epoch, OnReason::Back.word(), true));
            }
            None => {
                self.end_grant(End::Off(OffReason::Error, Trigger::Ended), now, out);
                out.push(send(scene.number, hello));
            }
        }
    }

    /// Allow control ticked or unticked at the PC. Unticked: a grant ends and an ask is abandoned.
    /// The page hears the new tick in `ctl_state`. Without a bond it can't be ticked: the tray's
    /// item is greyed then.
    pub fn allow(&mut self, on: bool, by: AllowBy, now: Now, out: &mut Vec<Action>) {
        if on == self.allow || (on && !self.bonded) {
            return;
        }
        if !on {
            self.lock_dropped(out);
            self.abandon(Some(CtlNo::Off), CtlNo::Off.word(), now, out);
            self.end_grant(End::Off(OffReason::AllowOff, Trigger::Ended), now, out);
        }
        self.set_allow(on, by.word(), out);
    }

    /// Control stopped at the PC: the stop hotkey, or Stop control. It always counts: an ask that is
    /// setting up is abandoned (`off`), a grant ends, and Allow control is unticked, so the stop
    /// lasts. An ask dropped while its hotkey result is still out counts too: the hotkey may stand
    /// for that moment. With none of these, nothing: the hotkey isn't registered then, and the
    /// tray's item is greyed. A press on the secure desktop comes as `secure_stop`.
    pub fn stop(&mut self, by: StopBy, now: Now, out: &mut Vec<Action>) {
        self.stop_on(by, StopDesk::Normal, now, out);
    }

    /// The stop itself. `desk`: where the hotkey was pressed, for the log.
    fn stop_on(&mut self, by: StopBy, desk: StopDesk, now: Now, out: &mut Vec<Action>) {
        // A `lock_open` under way ends too. It is no control, so with nothing else to stop Allow
        // control stays ticked.
        self.lock_dropped(out);
        let cleaning = matches!(self.ask, Ask::CleaningUp { .. });
        let abandoned = self.abandon(Some(CtlNo::Off), CtlNo::Off.word(), now, out);
        let ended = self.end_grant(End::Off(by.off(), Trigger::Ended), now, out);
        if !abandoned && !ended && !cleaning {
            return;
        }
        if by == StopBy::Hotkey {
            out.push(log("hotkey", vec![("what", "pressed".into()), ("desk", desk.word().into())]));
        }
        if self.allow {
            self.set_allow(false, by.word(), out);
        }
    }

    /// The input thread ended grant `g` itself: the 8th bad packet, a failed self-check at a new
    /// epoch, or a failure. It has released all already.
    pub fn input_ended(&mut self, g: u64, why: InputEnd, now: Now, out: &mut Vec<Action>) {
        if self.granted() == Some(g) {
            self.end_grant(End::ByInput(why.off()), now, out);
        }
    }

    /// The link or the session ends, for any reason: no word to the page. The trigger is `quit`
    /// when the helper quits, else `link`.
    pub fn link_gone(&mut self, trigger: Trigger, now: Now, out: &mut Vec<Action>) {
        self.abandon(None, trigger.name(), now, out);
        self.end_grant(End::Silent(trigger), now, out);
        self.link = None;
        // With no link its answer is the line alone.
        self.lock_dropped(out);
        self.hotkey_taken = false;
    }

    /// The pairing changed or went: the bond goes with it, and Allow control is unticked. The
    /// session has ended first.
    pub fn pairing_changed(&mut self, out: &mut Vec<Action>) {
        self.bonded = false;
        if self.allow {
            self.set_allow(false, AllowBy::Pairing.word(), out);
        }
    }

    /// A new pairing's bond and tick as they were kept, read after `pairing_changed`, as at a
    /// restart: nothing is said, and no link is open. Without a bond the tick reads as off.
    pub fn kept(&mut self, bonded: bool, allow: bool) {
        self.bonded = bonded;
        self.allow = allow && bonded;
    }

    /// The bond file is written: a bond exists. Nothing is said yet. The page hears it in the
    /// `ctl_state` that follows `bond_kept`, and the bond's own session is never granted.
    pub fn bond_made(&mut self) {
        self.bonded = true;
    }

    /// The one `bond_kept` that counts: Allow control is ticked, by the bond, and the page hears
    /// `ctl_state` even when the tick was on already, since it waits for that message.
    pub fn bond_tick(&mut self, out: &mut Vec<Action>) {
        if !self.allow {
            self.set_allow(true, AllowBy::Bond.word(), out);
        } else if let Some(link) = &self.link {
            out.push(send(link.number, self.state_message()));
        }
    }

    /// The clock: an ask not set up 2 s after it came is refused `error`; a clean-up's 2 s end.
    pub fn tick(&mut self, now: Now, out: &mut Vec<Action>) {
        match &self.ask {
            Ask::SettingUp(setting) if now.at >= setting.asked + SET_UP_WAIT => {
                let Ask::SettingUp(setting) = mem::replace(&mut self.ask, Ask::Idle) else { return };
                if setting.hotkey {
                    out.push(Action::Hotkey(HotkeyOrder::GiveBack { g: setting.g }));
                }
                // The result it waits for is cleaned up when it comes: see `came_late`.
                self.failed(&setting, CtlNo::Error, Detail::What("late"), out);
            }
            Ask::CleaningUp { until, .. } if now.at >= *until => self.ask = Ask::Idle,
            _ => {}
        }
        #[cfg(any(feature = "dev", feature = "inject"))]
        {
            self.settle_first(out);
            if let First::Refused(left @ 1.., at) = self.first
                && now.at >= at
            {
                self.first = First::Asked(left - 1);
                out.push(Action::Hotkey(HotkeyOrder::HoldFirst { again: true }));
            }
        }
    }

    // ---- Inside ------------------------------------------------------------------------------

    fn state_message(&self) -> HelperMessage {
        HelperMessage::CtlState { bonded: self.bonded, allow: self.allow }
    }

    /// Sends `message` on link `number`'s `ctl`, if that link is the one open.
    fn tell(&self, number: u64, message: HelperMessage, out: &mut Vec<Action>) {
        if self.link.as_ref().is_some_and(|link| link.number == number) {
            out.push(send(number, message));
        }
    }

    /// The tick changes: it goes to be kept (and is logged as `allow_control` once that is
    /// tried), and `ctl_state` goes to the open link.
    fn set_allow(&mut self, on: bool, by: &'static str, out: &mut Vec<Action>) {
        self.allow = on;
        out.push(Action::Allow { on, by });
        if let Some(link) = &self.link {
            out.push(send(link.number, self.state_message()));
        }
    }

    /// The next epoch of the open link, or None when its numbers are used up (65,535 is the last).
    fn next_epoch(&mut self) -> Option<u16> {
        let link = self.link.as_mut()?;
        link.epoch = link.epoch.checked_add(1)?;
        Some(link.epoch)
    }

    /// A result for an ask that is no longer setting up. It ends a clean-up that waited for it.
    fn came_late(&mut self, g: u64, wait: Wait) {
        if let Ask::CleaningUp { g: cleaning, waits, .. } = self.ask
            && cleaning == g
            && waits == wait
        {
            self.ask = Ask::Idle;
        }
    }

    /// A step of setting up failed: the page hears why. What was set up before it was given back
    /// by the caller.
    fn failed(&mut self, setting: &SettingUp, reason: CtlNo, detail: Detail, out: &mut Vec<Action>) {
        self.tell(setting.number, HelperMessage::CtlNo { a: setting.a, r: reason }, out);
        out.push(refused_line(setting.number, setting.a, reason.word(), detail, false));
    }

    /// Drops an ask that is setting up: no `grant`, nothing shown. The hotkey goes back now if its
    /// result is in, and the result still awaited is cleaned up when it comes. The page hears
    /// `reason` when there is one; after its own `ctl_end`, or with the link gone, it hears nothing
    /// and `word` says why in the log. Whether an ask was dropped.
    fn abandon(&mut self, reason: Option<CtlNo>, word: &'static str, now: Now, out: &mut Vec<Action>) -> bool {
        if !matches!(self.ask, Ask::SettingUp(_)) {
            return false;
        }
        let Ask::SettingUp(setting) = mem::replace(&mut self.ask, Ask::Idle) else { return false };
        if setting.hotkey {
            out.push(Action::Hotkey(HotkeyOrder::GiveBack { g: setting.g }));
        }
        let until = setting.asked + SET_UP_WAIT;
        if now.at < until {
            self.ask = Ask::CleaningUp { g: setting.g, waits: setting.waits, until };
        }
        if let Some(reason) = reason {
            self.tell(setting.number, HelperMessage::CtlNo { a: setting.a, r: reason }, out);
        }
        out.push(refused_line(setting.number, setting.a, word, Detail::None, true));
        true
    }

    /// Suspends the grant that is on: release all with `trigger`, `control` off with `keep` true.
    /// `inp` and the hotkey stay.
    fn suspend(&mut self, reason: OffReason, trigger: Trigger, out: &mut Vec<Action>) {
        let epoch = self.link.as_ref().map_or(0, |link| link.epoch);
        let Some(grant) = self.grant.as_mut() else { return };
        if grant.suspended.is_some() {
            return;
        }
        grant.suspended = Some(reason);
        let (number, g) = (grant.number, grant.g);
        out.push(Action::Input { number, order: InputOrder::Suspend(trigger) });
        self.tell(number, HelperMessage::Control(ControlNow::Off { g, r: reason }), out);
        out.push(control_line(number, g, false, epoch, reason.word(), true));
    }

    /// A suspended grant comes back on a new epoch: `control` on / `back`. After the phone's app
    /// was away, the epoch has the return's quiet time; on the secure desktop under full, the
    /// desktop's wait. Where both meet, the longer holds.
    fn come_back(&mut self, scene: Scene, now: Now, out: &mut Vec<Action>) {
        let Some(epoch) = self.next_epoch() else {
            self.end_grant(End::Off(OffReason::Error, Trigger::Ended), now, out);
            return;
        };
        let desk_wait = self.desk_wait();
        let Some(grant) = self.grant.as_mut() else { return };
        grant.suspended = None;
        let away = if mem::take(&mut grant.away) { RETURN_QUIET } else { Duration::ZERO };
        let quiet = away.max(desk_wait);
        let (number, g, can) = (grant.number, grant.g, grant.can);
        out.push(Action::Input { number, order: InputOrder::Begin { g, can, epoch, w: scene.w, h: scene.h, quiet } });
        self.tell(number, HelperMessage::Control(ControlNow::On { g, e: epoch, r: OnReason::Back }), out);
        out.push(control_line(number, g, true, epoch, OnReason::Back.word(), true));
    }

    /// Ends the grant that stands: release all, `control` off, `inp` closed, the hotkey given back,
    /// in that order, then the two log lines. Whether a grant stood.
    fn end_grant(&mut self, end: End, now: Now, out: &mut Vec<Action>) -> bool {
        let Some(grant) = self.grant.take() else { return false };
        let Grant { g, number, since, .. } = grant;
        let epoch = self.link.as_ref().map_or(0, |link| link.epoch);
        let (off, trigger) = match end {
            End::Off(reason, trigger) => (Some(reason), Some(trigger)),
            End::ByInput(reason) => (Some(reason), None),
            End::Silent(trigger) => (None, Some(trigger)),
        };
        if let Some(trigger) = trigger {
            out.push(Action::Input { number, order: InputOrder::End(trigger) });
        }
        if let Some(reason) = off {
            self.tell(number, HelperMessage::Control(ControlNow::Off { g, r: reason }), out);
        }
        out.push(Action::CloseInp { number, g });
        out.push(Action::Hotkey(HotkeyOrder::GiveBack { g }));
        let word = match (off, trigger) {
            (Some(reason), _) => reason.word(),
            (None, Some(trigger)) => trigger.name(),
            (None, None) => "error",
        };
        if off.is_some() {
            out.push(control_line(number, g, false, epoch, word, false));
        }
        let lasted = now.at.saturating_duration_since(since).as_secs();
        out.push(log(
            "ctl_ended",
            vec![("session", number.into()), ("grant", g.into()), ("reason", word.into()), ("lasted_s", lasted.into())],
        ));
        // With the grant's own set gone, the secure desktop's is held for the first press, if it is
        // still to come.
        #[cfg(any(feature = "dev", feature = "inject"))]
        self.settle_first(out);
        true
    }
}

/// What a grant held for the face says: `face`, in the split build. Only a build with a core holds
/// a grant for a face; another build never comes here, and would say `error`.
fn held_reason() -> OffReason {
    #[cfg(any(feature = "dev", feature = "inject"))]
    return OffReason::Face;
    #[cfg(not(any(feature = "dev", feature = "inject")))]
    OffReason::Error
}

/// What a capture that isn't the desktop suspends a grant with.
fn suspension(capture: Showing) -> OffReason {
    match capture {
        Showing::Secure => OffReason::Secure,
        // A session that waits for its code has no grant: its picture and its grant went first.
        Showing::Live | Showing::Locked | Showing::NoSignal | Showing::Unbonded | Showing::Code => OffReason::NoSignal,
    }
}

fn send(number: u64, message: HelperMessage) -> Action {
    Action::SendCtl { number, message }
}

fn log(event: &'static str, fields: Vec<(&'static str, Value)>) -> Action {
    Action::Log(LogLine { event, fields })
}

/// `ctl_refused`: the session, the ask, the reason, a detail for `dpi` and `error`, and whether an
/// ask that was setting up was dropped.
fn refused_line(number: u64, a: u16, reason: &'static str, detail: Detail, abandoned: bool) -> Action {
    let mut fields = vec![("session", number.into()), ("ask", a.into()), ("reason", reason.into())];
    match detail {
        Detail::None => {}
        Detail::Step(part) => fields.push(("step", part.into())),
        Detail::What(what) => fields.push(("what", what.into())),
    }
    fields.push(("abandoned", abandoned.into()));
    log("ctl_refused", fields)
}

/// `control`: as the message says it, with the epoch in force.
fn control_line(number: u64, g: u64, on: bool, epoch: u16, reason: &'static str, keep: bool) -> Action {
    log(
        "control",
        vec![
            ("session", number.into()),
            ("grant", g.into()),
            ("on", on.into()),
            ("epoch", epoch.into()),
            ("reason", reason.into()),
            ("keep", keep.into()),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "dev")]
    use crate::desk::{Desk, SECURE_WAIT};
    #[cfg(feature = "dev")]
    use crate::input::gate::Reach;
    #[cfg(feature = "dev")]
    use crate::input::target::Found;
    #[cfg(feature = "dev")]
    use crate::parts::{FACE_RETRY, FaceEnd, FaceEnds};
    #[cfg(feature = "dev")]
    use crate::stopkey::{StopKeys, StopNote};

    /// The link's number, and the picture's size.
    const N: u64 = 3;
    const W: u32 = 1280;
    const H: u32 = 720;
    /// The made-up clock's zero, in unix seconds.
    const UNIX: u64 = 1_796_774_400;

    struct Clock(Instant);

    impl Clock {
        fn new() -> Clock {
            Clock(Instant::now())
        }

        fn at(&self, ms: u64) -> Now {
            Now { at: self.0 + Duration::from_millis(ms), unix: UNIX + ms / 1000 }
        }
    }

    fn live() -> Scene {
        Scene {
            number: N,
            w: W,
            h: H,
            locked: false,
            lock_picture: false,
            capture: Showing::Live,
            paused: false,
            under_bond: true,
            away: false,
        }
    }

    fn setup() -> ControlSetup {
        ControlSetup { elevated: false, bonded: true, allow: true }
    }

    /// Control with `ctl` open on link N, and what that sent.
    fn opened(setup: ControlSetup) -> (Control, Vec<Action>) {
        let mut control = Control::new(setup);
        let mut out = Vec::new();
        control.ctl_opened(N, &mut out);
        (control, out)
    }

    fn sent(out: &[Action]) -> Vec<HelperMessage> {
        out.iter()
            .filter_map(|action| match action {
                Action::SendCtl { number, message } => {
                    assert_eq!(*number, N);
                    Some(message.clone())
                }
                _ => None,
            })
            .collect()
    }

    /// The actions that aren't log lines. A change of the tick is one: the helper saves it, then
    /// logs it as `allow_control` with whether it was saved.
    fn acts(out: &[Action]) -> Vec<Action> {
        out.iter().filter(|action| !matches!(action, Action::Log(_) | Action::Allow { .. })).cloned().collect()
    }

    /// The log lines, with a change of the tick as its `allow_control` line before `saved`.
    fn lines(out: &[Action]) -> Vec<LogLine> {
        out.iter()
            .filter_map(|action| match action {
                Action::Log(line) => Some(line.clone()),
                Action::Allow { on, by } => Some(line("allow_control", vec![("on", (*on).into()), ("by", (*by).into())])),
                _ => None,
            })
            .collect()
    }

    fn line(event: &'static str, fields: Vec<(&'static str, Value)>) -> LogLine {
        LogLine { event, fields }
    }

    fn no(a: u16, r: CtlNo) -> HelperMessage {
        HelperMessage::CtlNo { a, r }
    }

    fn on(g: u64, e: u16, r: OnReason) -> HelperMessage {
        HelperMessage::Control(ControlNow::On { g, e, r })
    }

    fn off(g: u64, r: OffReason) -> HelperMessage {
        HelperMessage::Control(ControlNow::Off { g, r })
    }

    fn input(order: InputOrder) -> Action {
        Action::Input { number: N, order }
    }

    fn give_back(g: u64) -> Action {
        Action::Hotkey(HotkeyOrder::GiveBack { g })
    }

    fn refused(a: u16, reason: &'static str, extra: Option<(&'static str, Value)>, abandoned: bool) -> LogLine {
        let mut fields = vec![("session", N.into()), ("ask", a.into()), ("reason", reason.into())];
        fields.extend(extra);
        fields.push(("abandoned", abandoned.into()));
        line("ctl_refused", fields)
    }

    /// Whether anything in `out` shows control at the PC or gives it to the page.
    fn shows_or_grants(out: &[Action]) -> bool {
        out.iter().any(|action| {
            matches!(
                action,
                Action::NotifyControl
                    | Action::SendCtl { message: HelperMessage::Grant { .. }, .. }
                    | Action::SendCtl { message: HelperMessage::Control(ControlNow::On { .. }), .. }
                    | Action::Input { order: InputOrder::Begin { .. }, .. }
            )
        })
    }

    /// An ask at `ms`, with what it did.
    fn ask(control: &mut Control, a: u16, scene: Scene, now: Now) -> Vec<Action> {
        let mut out = Vec::new();
        control.ask(a, Can::ALL, scene, now, &mut out);
        out
    }

    /// Asks with `a` at `ms` and answers all three steps at once: the grant's number.
    fn grant(control: &mut Control, clock: &Clock, a: u16, ms: u64) -> (u64, Vec<Action>) {
        let mut out = ask(control, a, live(), clock.at(ms));
        let g = control.newest;
        control.self_checked(g, Ok(Some(500)), &mut out);
        control.normal_set(g, Forms::NONE, &mut out);
        control.secure_set(g, Forms::NONE, &mut out);
        control.inp_added(N, g, true, Some(live()), clock.at(ms), &mut out);
        assert_eq!(control.granted(), Some(g), "{out:?}");
        (g, out)
    }

    /// The stop threads' answers, for an ask or a grant where the picture is live.
    impl Control {
        fn normal_set(&mut self, g: u64, missing: Forms, out: &mut Vec<Action>) {
            self.hotkey_registered(g, StopDesk::Normal, missing, Some(live()), Clock::new().at(0), out);
        }

        fn secure_set(&mut self, g: u64, missing: Forms, out: &mut Vec<Action>) {
            self.hotkey_registered(g, StopDesk::Secure, missing, Some(live()), Clock::new().at(0), out);
        }
    }

    /// The first order for grant `g`'s set on `desk`.
    fn register(g: u64, desk: StopDesk) -> Action {
        Action::Hotkey(HotkeyOrder::Register { g, desk, again: false })
    }

    #[test]
    fn ctl_state_follows_hello_and_says_the_bond_and_the_tick() {
        let (_, out) = opened(setup());
        assert_eq!(out, [Action::SendCtl { number: N, message: HelperMessage::CtlState { bonded: true, allow: true } }]);
        let (_, out) = opened(ControlSetup { elevated: true, bonded: false, allow: false });
        assert_eq!(sent(&out), [HelperMessage::CtlState { bonded: false, allow: false }]);
    }

    #[test]
    fn an_ask_is_set_up_step_by_step_and_granted() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        let mut out = ask(&mut control, 3, live(), clock.at(100));
        // The number is published before anything is checked, then the first step is asked for.
        assert_eq!(
            out,
            [
                Action::Log(line("ctl_asked", vec![("session", N.into()), ("ask", 3.into()), ("want", vec!["ptr", "key", "txt"].into())])),
                Action::PublishGrant(1),
                input(InputOrder::SelfCheck { g: 1, w: W, h: H }),
            ]
        );
        out.clear();
        control.self_checked(1, Ok(Some(500)), &mut out);
        assert_eq!(out, [register(1, StopDesk::Normal)]);
        out.clear();
        control.normal_set(1, Forms::NONE, &mut out);
        // The secure desktop's set is asked for too, and not waited for here.
        assert_eq!(out, [register(1, StopDesk::Secure), Action::AddInp { number: N, g: 1 }]);
        out.clear();
        assert_eq!(control.view().since, None);
        control.inp_added(N, 1, true, Some(live()), clock.at(400), &mut out);
        // The notice and `grant`, then the first epoch and `control` on.
        assert_eq!(
            acts(&out),
            [
                Action::NotifyControl,
                Action::SendCtl { number: N, message: HelperMessage::Grant { a: 3, g: 1, can: Can::ALL, dbl: Some(500) } },
                input(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 1, w: W, h: H, quiet: Duration::ZERO }),
                Action::SendCtl { number: N, message: on(1, 1, OnReason::Granted) },
            ]
        );
        assert_eq!(
            lines(&out),
            [
                line("ctl_granted", vec![("session", N.into()), ("ask", 3.into()), ("grant", 1.into()), ("can", vec!["ptr", "key", "txt"].into())]),
                line(
                    "control",
                    vec![
                        ("session", N.into()),
                        ("grant", 1.into()),
                        ("on", true.into()),
                        ("epoch", 1.into()),
                        ("reason", "granted".into()),
                        ("keep", true.into())
                    ]
                ),
            ]
        );
        assert_eq!(control.granted(), Some(1));
        assert_eq!(control.view().since, Some(UNIX));
        assert_eq!(control.next_deadline(), None);
    }

    #[test]
    fn a_grant_gives_what_was_asked_and_dbl_only_when_the_sink_says() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        let want = Can { ptr: true, key: false, txt: true };
        let mut out = Vec::new();
        control.ask(9, want, live(), clock.at(0), &mut out);
        control.self_checked(1, Ok(None), &mut out);
        control.normal_set(1, Forms::NONE, &mut out);
        control.inp_added(N, 1, true, Some(live()), clock.at(0), &mut out);
        assert!(sent(&out).contains(&HelperMessage::Grant { a: 9, g: 1, can: want, dbl: None }));
        assert!(out.contains(&input(InputOrder::Begin { g: 1, can: want, epoch: 1, w: W, h: H, quiet: Duration::ZERO })));
    }

    #[test]
    fn every_refusal_at_the_checks_in_the_designs_order() {
        let clock = Clock::new();
        let paused = Scene { paused: true, ..live() };
        let secure = Scene { capture: Showing::Secure, ..live() };
        let no_signal = Scene { capture: Showing::NoSignal, ..live() };
        let no_size = Scene { w: 0, h: 0, ..live() };
        let locked = Scene { locked: true, ..live() };
        let all_wrong = Scene { locked: true, capture: Showing::Secure, paused: true, ..live() };
        let elevated = ControlSetup { elevated: true, ..setup() };
        let unbonded = ControlSetup { bonded: false, ..setup() };
        let unticked = ControlSetup { allow: false, ..setup() };
        for (setup, scene, reason) in [
            // Each check wins over every one after it.
            (ControlSetup { elevated: true, bonded: false, allow: false }, all_wrong, CtlNo::Elevated),
            (elevated, live(), CtlNo::Elevated),
            (ControlSetup { bonded: false, allow: false, ..setup() }, all_wrong, CtlNo::NotBonded),
            (unbonded, live(), CtlNo::NotBonded),
            (unticked, all_wrong, CtlNo::Off),
            (unticked, live(), CtlNo::Off),
            (setup(), all_wrong, CtlNo::Locked),
            (setup(), locked, CtlNo::Locked),
            (setup(), secure, CtlNo::State),
            (setup(), no_signal, CtlNo::State),
            (setup(), no_size, CtlNo::State),
            (setup(), paused, CtlNo::State),
        ] {
            let (mut control, _) = opened(setup);
            let out = ask(&mut control, 4, scene, clock.at(0));
            assert_eq!(sent(&out), [no(4, reason)], "{reason:?}");
            // The number is picked and published for every ask that reaches the checks.
            assert!(out.contains(&Action::PublishGrant(1)), "{reason:?}");
            assert_eq!(lines(&out)[1], refused(4, reason.word(), None, false), "{reason:?}");
            assert!(!shows_or_grants(&out) && !out.iter().any(|action| matches!(action, Action::Input { .. })));
            assert_eq!(control.next_deadline(), None);
        }
    }

    /// Turned round in full access, build step 1 (the review's must-fix): a grant of the asking
    /// session's own is ended and the ask judged anew; only another session's grant is busy.
    #[test]
    fn a_second_ask_is_busy_while_one_is_set_up_cleaned_up_or_granted_to_another_session() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        ask(&mut control, 1, live(), clock.at(0));
        // Setting up.
        let out = ask(&mut control, 2, live(), clock.at(100));
        assert_eq!(sent(&out), [no(2, CtlNo::Busy)]);
        assert!(out.contains(&Action::PublishGrant(2)));
        // Cleaning up: ask 1 given up while its self-check is out.
        let mut out = Vec::new();
        control.ctl_end(clock.at(200), &mut out);
        assert_eq!(sent(&out), []);
        assert_eq!(sent(&ask(&mut control, 3, live(), clock.at(300))), [no(3, CtlNo::Busy)]);
        // The result it waited for ends the clean-up; it is only cleaned up.
        let mut out = Vec::new();
        control.self_checked(1, Ok(None), &mut out);
        assert_eq!(out, []);
        let (g, _) = grant(&mut control, &clock, 4, 400);
        assert_eq!(g, 4);
        // Granted, to another session: busy, and the grant stands. That session's link is not the
        // one open, so its refusal is in the log only.
        let other = Scene { number: N + 1, ..live() };
        let out = ask(&mut control, 5, other, clock.at(500));
        assert_eq!(acts(&out), [Action::PublishGrant(5)]);
        let busy = line("ctl_refused", vec![("session", (N + 1).into()), ("ask", 5.into()), ("reason", "busy".into()), ("abandoned", false.into())]);
        assert!(lines(&out).contains(&busy), "{out:?}");
        assert_eq!(control.granted(), Some(4));
    }

    /// What ends a grant when its own session asks again: release all, `control` off / `ended`
    /// (keep false), `inp` closed, the hotkey given back, as `ctl_end` does.
    fn ended_by_ask(g: u64) -> Vec<Action> {
        vec![
            input(InputOrder::End(Trigger::Ended)),
            Action::SendCtl { number: N, message: off(g, OffReason::Ended) },
            Action::CloseInp { number: N, g },
            give_back(g),
        ]
    }

    /// Full access, build step 1, the review's must-fix: the helper holds a grant only for a page
    /// that will take it back. An ask from the session whose grant stands, on or suspended for any
    /// reason, ends it first, then is judged as a new ask by the usual rules.
    #[test]
    fn an_ask_from_the_session_whose_grant_stands_ends_it_and_is_judged_anew() {
        let clock = Clock::new();
        // On: ended, then set up as a new ask, and granted.
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = ask(&mut control, 2, live(), clock.at(1_000));
        let mut want = ended_by_ask(1);
        want.extend([Action::PublishGrant(2), input(InputOrder::SelfCheck { g: 2, w: W, h: H })]);
        assert_eq!(acts(&out), want);
        assert!(!OffReason::Ended.keep());
        let logged = lines(&out);
        let off_line = line(
            "control",
            vec![
                ("session", N.into()),
                ("grant", 1.into()),
                ("on", false.into()),
                ("epoch", 1.into()),
                ("reason", "ended".into()),
                ("keep", false.into()),
            ],
        );
        let ended_line = line("ctl_ended", vec![("session", N.into()), ("grant", 1.into()), ("reason", "ended".into()), ("lasted_s", 1.into())]);
        assert!(logged.contains(&off_line) && logged.contains(&ended_line), "{logged:?}");
        assert_eq!(control.granted(), None);
        control.self_checked(2, Ok(Some(500)), &mut out);
        control.normal_set(2, Forms::NONE, &mut out);
        control.inp_added(N, 2, true, Some(live()), clock.at(1_100), &mut out);
        assert_eq!(control.granted(), Some(2));
        assert!(sent(&out).contains(&on(2, 2, OnReason::Granted)));

        // Held while the app is away, and the page still paused: ended, then refused `state`.
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.pause(clock.at(1_000), &mut out);
        let out = ask(&mut control, 2, Scene { paused: true, ..live() }, clock.at(2_000));
        let mut want = ended_by_ask(1);
        want.extend([Action::PublishGrant(2), Action::SendCtl { number: N, message: no(2, CtlNo::State) }]);
        assert_eq!(acts(&out), want);
        let mut out = Vec::new();
        control.resume(live(), clock.at(3_000), &mut out);
        assert_eq!(out, [], "nothing comes back");

        // Suspended at a prompt, or for no signal: ended, then refused `state`.
        for capture in [Showing::Secure, Showing::NoSignal] {
            let (mut control, _) = opened(setup());
            grant(&mut control, &clock, 1, 0);
            let away = Scene { capture, ..live() };
            let mut out = Vec::new();
            control.capture(away, clock.at(1_000), &mut out);
            let out = ask(&mut control, 2, away, clock.at(2_000));
            let mut want = ended_by_ask(1);
            want.extend([Action::PublishGrant(2), Action::SendCtl { number: N, message: no(2, CtlNo::State) }]);
            assert_eq!(acts(&out), want, "{capture:?}");
            let mut out = Vec::new();
            control.capture(live(), clock.at(3_000), &mut out);
            assert_eq!(out, [], "{capture:?}: nothing comes back");
        }

        // Back from a pause, as the old page's order gives it: on again, then the ask.
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.pause(clock.at(1_000), &mut out);
        control.resume(live(), clock.at(2_000), &mut out);
        let out = ask(&mut control, 2, live(), clock.at(2_100));
        assert_eq!(acts(&out)[..4], ended_by_ask(1)[..]);
        assert_eq!(acts(&out)[4..], [Action::PublishGrant(2), input(InputOrder::SelfCheck { g: 2, w: W, h: H })]);
    }

    /// The face's half of the must-fix: a grant held for a missing face is ended by its own
    /// session's ask too, and the ask is set up anew.
    #[cfg(feature = "dev")]
    #[test]
    fn an_ask_ends_a_grant_held_for_the_face() {
        let clock = Clock::new();
        let mut control = split();
        let (g, _) = grant(&mut control, &clock, 1, 0);
        let out = ask(&mut control, 2, live(), clock.at(1_000));
        let mut want = ended_by_ask(g);
        want.extend([Action::PublishGrant(2), input(InputOrder::SelfCheck { g: 2, w: W, h: H })]);
        assert_eq!(acts(&out), want);
    }

    #[test]
    fn after_an_ask_ended_the_grant_an_ask_with_allow_control_unticked_is_refused_and_nothing_comes_back() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.pause(clock.at(1_000), &mut out);
        ask(&mut control, 2, Scene { paused: true, ..live() }, clock.at(2_000));
        assert_eq!(control.granted(), None);
        // Allow control unticked at the PC: there is no grant left to end.
        let mut out = Vec::new();
        control.allow(false, AllowBy::Tray, clock.at(3_000), &mut out);
        assert!(!out.iter().any(|action| matches!(action, Action::Input { .. } | Action::CloseInp { .. })), "{out:?}");
        let mut out = Vec::new();
        control.resume(live(), clock.at(4_000), &mut out);
        assert_eq!(out, []);
        let out = ask(&mut control, 3, live(), clock.at(5_000));
        assert_eq!(acts(&out), [Action::PublishGrant(3), Action::SendCtl { number: N, message: no(3, CtlNo::Off) }]);
        assert_eq!(control.granted(), None);
        // Ticked again: still nothing comes back by itself.
        let mut out = Vec::new();
        control.allow(true, AllowBy::Tray, clock.at(6_000), &mut out);
        assert!(!shows_or_grants(&out));
        assert_eq!(control.granted(), None);
    }

    #[test]
    fn a_stop_at_the_pc_before_the_ask_still_wins() {
        let clock = Clock::new();
        for (paused, by) in [(false, StopBy::Hotkey), (false, StopBy::Tray), (true, StopBy::Hotkey), (true, StopBy::Tray)] {
            let (mut control, _) = opened(setup());
            grant(&mut control, &clock, 1, 0);
            let mut out = Vec::new();
            if paused {
                control.pause(clock.at(1_000), &mut out);
            }
            control.stop(by, clock.at(2_000), &mut out);
            assert_eq!(control.granted(), None, "{by:?}");
            let mut out = Vec::new();
            control.resume(live(), clock.at(3_000), &mut out);
            let out2 = ask(&mut control, 2, live(), clock.at(3_100));
            out.extend(out2);
            // Allow control was unticked by the stop: refused `off`, and nothing of grant 1 again.
            assert_eq!(acts(&out), [Action::PublishGrant(2), Action::SendCtl { number: N, message: no(2, CtlNo::Off) }], "{paused} {by:?}");
            assert_eq!(control.granted(), None);
        }
    }

    #[test]
    fn more_than_five_asks_a_minute_are_too_many_and_refused_ones_count() {
        let clock = Clock::new();
        let (mut control, _) = opened(ControlSetup { allow: false, ..setup() });
        for (a, ms) in (1..=5).zip([0, 1_000, 2_000, 3_000, 4_000]) {
            assert_eq!(sent(&ask(&mut control, a, live(), clock.at(ms))), [no(a, CtlNo::Off)]);
        }
        let mut out = Vec::new();
        control.allow(true, AllowBy::Tray, clock.at(5_000), &mut out);
        assert_eq!(sent(&ask(&mut control, 6, live(), clock.at(10_000))), [no(6, CtlNo::TooMany)]);
        // It counts too: the window is the newest six asks.
        assert_eq!(sent(&ask(&mut control, 7, live(), clock.at(59_999))), [no(7, CtlNo::TooMany)]);
        // A minute after the second ask, five are inside the window with the new one.
        assert_eq!(sent(&ask(&mut control, 8, live(), clock.at(61_000))), [no(8, CtlNo::TooMany)]);
        // A quiet minute after the last ask, the next is set up.
        let out = ask(&mut control, 9, live(), clock.at(121_000));
        assert_eq!(sent(&out), []);
        assert!(out.contains(&input(InputOrder::SelfCheck { g: 9, w: W, h: H })));
        // Five granted asks in a minute: the sixth is too many.
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        for a in 1..=5 {
            grant(&mut control, &clock, a, u64::from(a) * 1_000);
            let mut out = Vec::new();
            control.ctl_end(clock.at(u64::from(a) * 1_000 + 500), &mut out);
            assert_eq!(control.granted(), None);
        }
        assert_eq!(sent(&ask(&mut control, 6, live(), clock.at(6_000))), [no(6, CtlNo::TooMany)]);
    }

    #[test]
    fn a_failed_self_check_is_dpi_with_its_step() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        ask(&mut control, 1, live(), clock.at(0));
        let mut out = Vec::new();
        control.self_checked(1, Err(2), &mut out);
        assert_eq!(sent(&out), [no(1, CtlNo::Dpi)]);
        assert_eq!(lines(&out), [refused(1, "dpi", Some(("step", 2.into())), false)]);
        assert!(!shows_or_grants(&out));
        // Nothing was registered or added, so nothing goes back, and the next ask is taken.
        assert_eq!(acts(&out).len(), 1);
        assert_eq!(control.next_deadline(), None);
        assert_eq!(sent(&ask(&mut control, 2, live(), clock.at(100))), []);
    }

    #[test]
    fn no_hotkey_no_grant_any_one_form_missing() {
        let clock = Clock::new();
        for missing in [
            Forms { plain: true, ..Forms::NONE },
            Forms { shift: true, ..Forms::NONE },
            Forms { win: true, ..Forms::NONE },
            Forms { shift_win: true, ..Forms::NONE },
            Forms { win: true, shift_win: true, ..Forms::NONE },
            Forms::ALL,
        ] {
            let (mut control, _) = opened(setup());
            ask(&mut control, 1, live(), clock.at(0));
            let mut out = Vec::new();
            control.self_checked(1, Ok(Some(500)), &mut out);
            out.clear();
            control.normal_set(1, missing, &mut out);
            // The forms that were given go back; no channel, nothing shown.
            assert_eq!(acts(&out), [give_back(1), Action::SendCtl { number: N, message: no(1, CtlNo::NoHotkey) }]);
            assert_eq!(lines(&out), [line("hotkey", vec![("what", "taken".into()), ("missing", missing.words())]), refused(1, "no_hotkey", None, false)]);
            assert!(control.view().hotkey_taken);
            // The tray's word stays until the next grant.
            grant(&mut control, &clock, 2, 100);
            assert!(!control.view().hotkey_taken);
        }
        assert_eq!(Forms { win: true, shift_win: true, ..Forms::NONE }.words(), Value::from(vec!["win", "shift_win"]));
        assert_eq!(Forms::ALL.words(), Value::from(vec!["plain", "shift", "win", "shift_win"]));
        // ...or the session's end.
        let (mut control, _) = opened(setup());
        ask(&mut control, 1, live(), clock.at(0));
        let mut out = Vec::new();
        control.self_checked(1, Ok(None), &mut out);
        control.normal_set(1, Forms::ALL, &mut out);
        control.link_gone(Trigger::Link, clock.at(100), &mut out);
        assert!(!control.view().hotkey_taken);
    }

    #[test]
    fn an_offer_from_apply_is_error_and_the_hotkey_goes_back() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        ask(&mut control, 1, live(), clock.at(0));
        let mut out = Vec::new();
        control.self_checked(1, Ok(None), &mut out);
        control.normal_set(1, Forms::NONE, &mut out);
        out.clear();
        control.inp_added(N, 1, false, Some(live()), clock.at(300), &mut out);
        assert_eq!(acts(&out), [give_back(1), Action::SendCtl { number: N, message: no(1, CtlNo::Error) }]);
        assert_eq!(lines(&out), [refused(1, "error", Some(("what", "channel".into())), false)]);
        assert_eq!(control.granted(), None);
    }

    /// What happens to control, in the tests' lists of ways.
    #[derive(Clone, Copy, Debug)]
    enum Way {
        CtlEnd,
        Pause,
        Lock,
        Secure,
        NoSignal,
        Untick,
        Hotkey,
        StopControl,
        Link,
        Quit,
        Protocol,
        SelfCheckFails,
        InputFails,
    }

    fn happen(control: &mut Control, way: Way, now: Now, out: &mut Vec<Action>) {
        match way {
            Way::CtlEnd => control.ctl_end(now, out),
            Way::Pause => control.pause(now, out),
            Way::Lock => control.locked(now, out),
            Way::Secure => control.capture(Scene { capture: Showing::Secure, ..live() }, now, out),
            Way::NoSignal => control.capture(Scene { capture: Showing::NoSignal, ..live() }, now, out),
            Way::Untick => control.allow(false, AllowBy::Tray, now, out),
            Way::Hotkey => control.stop(StopBy::Hotkey, now, out),
            Way::StopControl => control.stop(StopBy::Tray, now, out),
            Way::Link => control.link_gone(Trigger::Link, now, out),
            Way::Quit => control.link_gone(Trigger::Quit, now, out),
            Way::Protocol => control.input_ended(1, InputEnd::Protocol, now, out),
            Way::SelfCheckFails => control.input_ended(1, InputEnd::SelfCheck(3), now, out),
            Way::InputFails => control.input_ended(1, InputEnd::Failed, now, out),
        }
    }

    /// Each way an ask that is setting up is abandoned: what the page hears, and the log's word.
    const ABANDON_WAYS: [(Way, Option<CtlNo>, &str); 10] = [
        (Way::CtlEnd, None, "ended"),
        (Way::Pause, Some(CtlNo::State), "state"),
        (Way::Lock, Some(CtlNo::Locked), "locked"),
        (Way::Secure, Some(CtlNo::State), "state"),
        (Way::NoSignal, Some(CtlNo::State), "state"),
        (Way::Untick, Some(CtlNo::Off), "off"),
        (Way::Hotkey, Some(CtlNo::Off), "off"),
        (Way::StopControl, Some(CtlNo::Off), "off"),
        (Way::Link, None, "link"),
        (Way::Quit, None, "quit"),
    ];

    #[test]
    fn every_way_of_abandoning_an_ask_shows_nothing_and_cleans_up() {
        let clock = Clock::new();
        for (name, heard, word) in ABANDON_WAYS {
            // At each of the three steps.
            for step in 0..3 {
                let (mut control, _) = opened(setup());
                ask(&mut control, 1, live(), clock.at(0));
                let mut out = Vec::new();
                if step >= 1 {
                    control.self_checked(1, Ok(None), &mut out);
                }
                if step >= 2 {
                    control.normal_set(1, Forms::NONE, &mut out);
                }
                out.clear();
                happen(&mut control, name, clock.at(500), &mut out);
                assert!(!shows_or_grants(&out), "{name:?} {step}");
                let heard: Vec<HelperMessage> = heard.into_iter().map(|reason| no(1, reason)).collect();
                let without_state: Vec<HelperMessage> =
                    sent(&out).into_iter().filter(|message| !matches!(message, HelperMessage::CtlState { .. })).collect();
                assert_eq!(without_state, heard, "{name:?} {step}");
                assert!(lines(&out).contains(&refused(1, word, None, true)), "{name:?} {step}");
                // The hotkey goes back at once only when its result is in.
                assert_eq!(out.contains(&give_back(1)), step == 2, "{name:?} {step}");
                // The result still awaited is cleaned up when it comes.
                let mut late = Vec::new();
                match step {
                    0 => control.self_checked(1, Ok(None), &mut late),
                    1 => control.normal_set(1, Forms::NONE, &mut late),
                    _ => control.inp_added(N, 1, true, Some(live()), clock.at(600), &mut late),
                }
                let cleaned: Vec<Action> = match step {
                    0 => vec![],
                    1 => vec![give_back(1)],
                    _ => vec![Action::CloseInp { number: N, g: 1 }],
                };
                assert_eq!(late, cleaned, "{name:?} {step}");
                assert_eq!(control.granted(), None, "{name:?} {step}");
            }
        }
    }

    #[test]
    fn a_set_up_not_done_2_s_after_the_ask_is_error_even_when_no_step_took_2_s() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        ask(&mut control, 1, live(), clock.at(1_000));
        assert_eq!(control.next_deadline(), Some(clock.at(3_000).at));
        let mut out = Vec::new();
        control.self_checked(1, Ok(None), &mut out);
        // The clock isn't started again for each result.
        assert_eq!(control.next_deadline(), Some(clock.at(3_000).at));
        control.tick(clock.at(1_900), &mut out);
        control.normal_set(1, Forms::NONE, &mut out);
        out.clear();
        control.tick(clock.at(2_999), &mut out);
        assert_eq!(out, []);
        control.tick(clock.at(3_000), &mut out);
        assert_eq!(acts(&out), [give_back(1), Action::SendCtl { number: N, message: no(1, CtlNo::Error) }]);
        assert_eq!(lines(&out), [refused(1, "error", Some(("what", "late".into())), false)]);
        assert_eq!(control.next_deadline(), None);
        // A result that comes later is only cleaned up, and the next ask isn't busy.
        out.clear();
        control.inp_added(N, 1, true, Some(live()), clock.at(3_100), &mut out);
        assert_eq!(out, [Action::CloseInp { number: N, g: 1 }]);
        assert_eq!(control.granted(), None);
        assert_eq!(sent(&ask(&mut control, 2, live(), clock.at(3_200))), []);
        // Waiting on the self-check or the hotkey runs out the same way.
        for step in 0..2 {
            let (mut control, _) = opened(setup());
            ask(&mut control, 1, live(), clock.at(0));
            let mut out = Vec::new();
            if step == 1 {
                control.self_checked(1, Ok(None), &mut out);
            }
            out.clear();
            control.tick(clock.at(2_000), &mut out);
            assert_eq!(sent(&out), [no(1, CtlNo::Error)], "{step}");
            assert!(!out.contains(&give_back(1)), "{step}");
            out.clear();
            if step == 1 {
                control.normal_set(1, Forms::NONE, &mut out);
                assert_eq!(out, [give_back(1)]);
            }
        }
    }

    #[test]
    fn a_clean_up_ends_at_its_result_or_its_2_s() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        ask(&mut control, 1, live(), clock.at(0));
        let mut out = Vec::new();
        control.ctl_end(clock.at(500), &mut out);
        assert_eq!(control.next_deadline(), Some(clock.at(2_000).at));
        // A result for another grant or step doesn't end it.
        control.normal_set(1, Forms::NONE, &mut out);
        control.self_checked(7, Ok(None), &mut out);
        assert_eq!(sent(&ask(&mut control, 2, live(), clock.at(1_000))), [no(2, CtlNo::Busy)]);
        control.tick(clock.at(1_999), &mut out);
        assert_eq!(control.next_deadline(), Some(clock.at(2_000).at));
        control.tick(clock.at(2_000), &mut out);
        assert_eq!(control.next_deadline(), None);
        let (g, _) = grant(&mut control, &clock, 3, 2_100);
        assert_eq!(g, 3);
        // An abandoned ask past its 2 s has nothing to wait for.
        let (mut control, _) = opened(setup());
        ask(&mut control, 1, live(), clock.at(0));
        let mut out = Vec::new();
        control.locked(clock.at(2_000), &mut out);
        assert_eq!(control.next_deadline(), None);
    }

    #[test]
    fn ask_1_granted_then_ctl_end_then_ask_2_leaves_grant_2_live() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.ctl_end(clock.at(1_000), &mut out);
        assert_eq!(sent(&out), [off(1, OffReason::Ended)]);
        let (g, out) = grant(&mut control, &clock, 2, 1_100);
        assert_eq!(g, 2);
        assert!(sent(&out).contains(&on(2, 2, OnReason::Granted)));
    }

    #[test]
    fn ask_1_given_up_and_ask_2_too_soon_is_busy_and_nothing_is_shown() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        let mut out = ask(&mut control, 1, live(), clock.at(0));
        control.self_checked(1, Ok(None), &mut out);
        control.ctl_end(clock.at(300), &mut out);
        out.extend(ask(&mut control, 2, live(), clock.at(310)));
        // The hotkey's result for ask 1 comes in: it goes back.
        control.normal_set(1, Forms::NONE, &mut out);
        assert!(!shows_or_grants(&out));
        assert_eq!(sent(&out), [no(2, CtlNo::Busy)]);
        assert_eq!(out.last(), Some(&give_back(1)));
        // The clean-up is done: the next ask is granted.
        let (g, _) = grant(&mut control, &clock, 3, 400);
        assert_eq!(g, 3);
    }

    #[test]
    fn ctl_end_and_lock_pc_with_no_grant_do_nothing() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        let mut out = Vec::new();
        control.ctl_end(clock.at(0), &mut out);
        control.lock_pc(clock.at(0), &mut out);
        assert_eq!(out, []);
        // lock_pc while an ask sets up: still no grant, so nothing.
        ask(&mut control, 1, live(), clock.at(0));
        control.lock_pc(clock.at(100), &mut out);
        assert_eq!(out, []);
    }

    /// Each way a grant ends with a word to the page: the reason, and the input thread's trigger
    /// (none when the input thread ended it itself).
    const ENDING_WAYS: [(Way, OffReason, Option<Trigger>); 8] = [
        (Way::CtlEnd, OffReason::Ended, Some(Trigger::Ended)),
        (Way::Lock, OffReason::Locked, Some(Trigger::NotLive)),
        (Way::Hotkey, OffReason::Hotkey, Some(Trigger::Ended)),
        (Way::StopControl, OffReason::Tray, Some(Trigger::Ended)),
        (Way::Untick, OffReason::AllowOff, Some(Trigger::Ended)),
        (Way::Protocol, OffReason::Protocol, None),
        (Way::SelfCheckFails, OffReason::Dpi, None),
        (Way::InputFails, OffReason::Error, None),
    ];

    #[test]
    fn every_way_a_grant_ends_releases_says_off_closes_inp_and_gives_the_hotkey_back() {
        let clock = Clock::new();
        for (way, reason, trigger) in ENDING_WAYS {
            let (mut control, _) = opened(setup());
            grant(&mut control, &clock, 1, 0);
            let mut out = Vec::new();
            happen(&mut control, way, clock.at(90_500), &mut out);
            let mut expected: Vec<Action> = trigger.into_iter().map(|trigger| input(InputOrder::End(trigger))).collect();
            expected.extend([Action::SendCtl { number: N, message: off(1, reason) }, Action::CloseInp { number: N, g: 1 }, give_back(1)]);
            let without_state: Vec<Action> = acts(&out)
                .into_iter()
                .filter(|action| !matches!(action, Action::SendCtl { message: HelperMessage::CtlState { .. }, .. }))
                .collect();
            assert_eq!(without_state, expected, "{reason:?}");
            let lines = lines(&out);
            assert!(
                lines.contains(&line(
                    "control",
                    vec![
                        ("session", N.into()),
                        ("grant", 1.into()),
                        ("on", false.into()),
                        ("epoch", 1.into()),
                        ("reason", reason.word().into()),
                        ("keep", false.into())
                    ]
                )),
                "{reason:?}"
            );
            assert!(
                lines.contains(&line(
                    "ctl_ended",
                    vec![("session", N.into()), ("grant", 1.into()), ("reason", reason.word().into()), ("lasted_s", 90.into())]
                )),
                "{reason:?}"
            );
            assert_eq!(control.granted(), None);
            assert_eq!(control.view().since, None);
        }
    }

    #[test]
    fn lock_pc_raises_the_mark_ends_the_grant_then_locks() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.lock_pc(clock.at(1_000), &mut out);
        assert_eq!(
            acts(&out),
            [
                Action::RaiseStop,
                input(InputOrder::End(Trigger::Ended)),
                Action::SendCtl { number: N, message: off(1, OffReason::LockPc) },
                Action::CloseInp { number: N, g: 1 },
                give_back(1),
                Action::LockPc { number: N, g: 1 },
            ]
        );
        // Taken while suspended too: the grant stands.
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.capture(Scene { capture: Showing::Secure, ..live() }, clock.at(100), &mut out);
        out.clear();
        control.lock_pc(clock.at(200), &mut out);
        assert_eq!(out.last(), Some(&Action::LockPc { number: N, g: 1 }));
    }

    fn lock_pc_line(g: u64, asked: bool, locked: bool) -> Action {
        log("lock_pc", vec![("session", N.into()), ("grant", g.into()), ("asked", asked.into()), ("locked", locked.into())])
    }

    #[test]
    fn a_pc_that_did_not_lock_is_told_to_the_phone_once() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        control.lock_pc(clock.at(1_000), &mut Vec::new());
        // 2 s later the core's read says unlocked: logged, and the page is told, once.
        let mut out = Vec::new();
        control.lock_checked(N, 1, true, false, &mut out);
        assert_eq!(out, [lock_pc_line(1, true, false), Action::SendCtl { number: N, message: HelperMessage::NotLocked }]);
        assert_eq!(channel::text(&HelperMessage::NotLocked), r#"{"y":"lock_pc","ok":false}"#);
        // A PC that locked: only the line.
        let mut out = Vec::new();
        control.lock_checked(N, 1, true, true, &mut out);
        assert_eq!(out, [lock_pc_line(1, true, true)]);
        // A link that is no longer the one open hears nothing; the line still goes.
        let mut out = Vec::new();
        control.lock_checked(N + 1, 1, true, false, &mut out);
        assert_eq!(
            out,
            [log("lock_pc", vec![("session", (N + 1).into()), ("grant", 1.into()), ("asked", true.into()), ("locked", false.into())])]
        );
        // No grant stands: the grant ended either way, and no new one comes of the check.
        assert_eq!(control.granted(), None);
    }

    #[test]
    fn lock_pc_with_no_face_is_logged_and_told() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        control.lock_pc(clock.at(1_000), &mut Vec::new());
        // No face took `lock`: the read still comes, and says unlocked.
        let mut out = Vec::new();
        control.lock_checked(N, 1, false, false, &mut out);
        assert_eq!(out, [lock_pc_line(1, false, false), Action::SendCtl { number: N, message: HelperMessage::NotLocked }]);
    }

    #[test]
    fn the_end_of_the_link_or_the_session_ends_a_grant_without_a_word() {
        let clock = Clock::new();
        for trigger in [Trigger::Link, Trigger::Quit] {
            let (mut control, _) = opened(setup());
            grant(&mut control, &clock, 1, 0);
            let mut out = Vec::new();
            control.link_gone(trigger, clock.at(2_000), &mut out);
            assert_eq!(acts(&out), [input(InputOrder::End(trigger)), Action::CloseInp { number: N, g: 1 }, give_back(1)]);
            assert_eq!(
                lines(&out),
                [line("ctl_ended", vec![("session", N.into()), ("grant", 1.into()), ("reason", trigger.name().into()), ("lasted_s", 2.into())])]
            );
            // Stop watching and Quit leave the tick.
            assert!(control.view().allow);
            // A new link starts with no grant and its own epochs.
            let mut out = Vec::new();
            control.ctl_opened(N, &mut out);
            let (_, out) = grant(&mut control, &clock, 1, 3_000);
            assert!(sent(&out).contains(&on(2, 1, OnReason::Granted)));
        }
    }

    #[test]
    fn a_suspended_grant_keeps_inp_and_the_hotkey_and_comes_back_on_a_new_epoch() {
        let clock = Clock::new();
        for (capture, reason) in [(Showing::Secure, OffReason::Secure), (Showing::NoSignal, OffReason::NoSignal)] {
            let (mut control, _) = opened(setup());
            grant(&mut control, &clock, 1, 0);
            let mut out = Vec::new();
            control.capture(Scene { capture, ..live() }, clock.at(1_000), &mut out);
            assert_eq!(
                acts(&out),
                [input(InputOrder::Suspend(Trigger::NotLive)), Action::SendCtl { number: N, message: off(1, reason) }]
            );
            assert_eq!(
                lines(&out),
                [line(
                    "control",
                    vec![
                        ("session", N.into()),
                        ("grant", 1.into()),
                        ("on", false.into()),
                        ("epoch", 1.into()),
                        ("reason", reason.word().into()),
                        ("keep", true.into())
                    ]
                )]
            );
            // Suspended counts as live: the grant stands, the PC still shows it, another session's
            // ask is refused. (One from the grant's own session ends it: turned round in full
            // access, build step 1, see `an_ask_from_the_session_whose_grant_stands_ends_it_and_is_judged_anew`.)
            assert_eq!(control.granted(), Some(1));
            assert_eq!(control.view().since, Some(UNIX));
            let other = ask(&mut control, 2, Scene { number: N + 1, capture, ..live() }, clock.at(1_100));
            assert_eq!(acts(&other), [Action::PublishGrant(2)]);
            assert_eq!(control.granted(), Some(1));
            out.clear();
            control.capture(Scene { capture, ..live() }, clock.at(1_200), &mut out);
            assert_eq!(out, []);
            control.capture(live(), clock.at(5_000), &mut out);
            assert_eq!(
                acts(&out),
                [
                    input(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 2, w: W, h: H, quiet: Duration::ZERO }),
                    Action::SendCtl { number: N, message: on(1, 2, OnReason::Back) }
                ]
            );
        }
        // A lock, a stop or the page's own end while suspended ends the grant. A pause holds it.
        for (way, reason) in [
            (Way::Lock, OffReason::Locked),
            (Way::Hotkey, OffReason::Hotkey),
            (Way::CtlEnd, OffReason::Ended),
        ] {
            let (mut control, _) = opened(setup());
            grant(&mut control, &clock, 1, 0);
            let mut out = Vec::new();
            control.capture(Scene { capture: Showing::NoSignal, ..live() }, clock.at(1_000), &mut out);
            out.clear();
            happen(&mut control, way, clock.at(2_000), &mut out);
            assert!(sent(&out).contains(&off(1, reason)));
            assert!(out.contains(&Action::CloseInp { number: N, g: 1 }));
            assert_eq!(control.granted(), None);
        }
    }

    /// Grant 1's epoch `epoch` on the picture of `live()`, with this quiet time.
    fn begin(epoch: u16, quiet: Duration) -> Action {
        input(InputOrder::Begin { g: 1, can: Can::ALL, epoch, w: W, h: H, quiet })
    }

    /// Whether `out` begins an epoch: only then can input reach the PC.
    #[cfg(feature = "dev")]
    fn begins(out: &[Action]) -> bool {
        out.iter().any(|action| matches!(action, Action::Input { order: InputOrder::Begin { .. }, .. }))
    }

    /// Control in the split build, with `ctl` open on link N: a face rule from the start.
    #[cfg(feature = "dev")]
    fn split() -> Control {
        let (mut control, _) = opened(setup());
        control.need_face();
        control
    }

    /// The face reports what it shows: its red icon, or another.
    #[cfg(feature = "dev")]
    fn shown(control: &mut Control, red: bool, scene: Scene, now: Now) -> Vec<Action> {
        let mut out = Vec::new();
        control.face_shown(red, Some(scene), now, &mut out);
        out
    }

    #[cfg(feature = "dev")]
    #[test]
    fn no_control_on_the_normal_desktop_until_the_face_says_shown() {
        let clock = Clock::new();
        let mut control = split();
        // Granted, and held: no epoch begins, and the page hears `control` off / `face`, keep true.
        let (g, out) = grant(&mut control, &clock, 1, 0);
        assert!(!begins(&out), "{out:?}");
        assert!(out.contains(&Action::NotifyControl));
        assert!(sent(&out).contains(&HelperMessage::Grant { a: 1, g, can: Can::ALL, dbl: Some(500) }));
        assert!(!sent(&out).iter().any(|said| matches!(said, HelperMessage::Control(ControlNow::On { .. }))));
        assert!(sent(&out).contains(&off(g, OffReason::Face)));
        assert!(lines(&out).contains(&line(
            "control",
            vec![
                ("session", N.into()),
                ("grant", g.into()),
                ("on", false.into()),
                ("epoch", 0.into()),
                ("reason", "face".into()),
                ("keep", true.into())
            ]
        )));
        assert!(OffReason::Face.keep());
        assert_eq!(channel::text(&off(1, OffReason::Face)), r#"{"y":"control","on":false,"g":1,"r":"face","keep":true}"#);
        // The grant stands, and the PC shows it: the red icon is what the face is to report.
        assert_eq!(control.granted(), Some(g));
        assert_eq!(control.view().since, Some(UNIX));
        // Another icon shown brings nothing back, nor does the red one on a picture that isn't the
        // desktop, or one that is paused.
        assert_eq!(shown(&mut control, false, live(), clock.at(100)), []);
        assert_eq!(shown(&mut control, true, Scene { capture: Showing::Secure, ..live() }, clock.at(200)), []);
        assert_eq!(shown(&mut control, true, Scene { paused: true, ..live() }, clock.at(250)), []);
        // The red icon on the normal desktop: control is on, on its first epoch.
        let out = shown(&mut control, true, live(), clock.at(300));
        assert_eq!(acts(&out), [begin(1, Duration::ZERO), Action::SendCtl { number: N, message: on(1, 1, OnReason::Back) }]);
        // Shown again changes nothing.
        assert_eq!(shown(&mut control, true, live(), clock.at(400)), []);
        // The next grant needs the face's word again: a red icon reported before it doesn't count.
        let mut out = Vec::new();
        control.ctl_end(clock.at(1_000), &mut out);
        let (g2, out) = grant(&mut control, &clock, 2, 2_000);
        assert!(!begins(&out) && sent(&out).contains(&off(g2, OffReason::Face)), "{out:?}");
        assert!(begins(&shown(&mut control, true, live(), clock.at(2_100))));
        // With no face rule set, control is on at the grant, as before. Every core sets it.
        let (mut control, _) = opened(setup());
        let (_, out) = grant(&mut control, &clock, 1, 0);
        assert!(begins(&out));
        assert_eq!(shown(&mut control, false, live(), clock.at(100)), []);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_face_that_ends_suspends_control_and_is_started_again() {
        let clock = Clock::new();
        let mut control = split();
        grant(&mut control, &clock, 1, 0);
        assert!(begins(&shown(&mut control, true, live(), clock.at(100))));
        // The face ends: control is suspended, and the grant stands.
        let mut out = Vec::new();
        control.face_gone(false, clock.at(1_000), &mut out);
        assert_eq!(acts(&out), [input(InputOrder::Suspend(Trigger::NotLive)), Action::SendCtl { number: N, message: off(1, OffReason::Face) }]);
        assert_eq!(control.granted(), Some(1));
        // It is started again at once.
        let mut ends = FaceEnds::default();
        let at = clock.at(1_000).at;
        assert_eq!(ends.ended(at), FaceEnd { third: false, start_at: at });
        // The new face's other icon brings nothing back; its red icon does, on a new epoch.
        assert_eq!(shown(&mut control, false, live(), clock.at(1_200)), []);
        let out = shown(&mut control, true, live(), clock.at(1_300));
        assert_eq!(acts(&out), [begin(2, Duration::ZERO), Action::SendCtl { number: N, message: on(1, 2, OnReason::Back) }]);
        // Without a face, the desktop coming back brings nothing back: the grant waits for one,
        // and the page hears why.
        let mut out = Vec::new();
        control.capture(Scene { capture: Showing::Secure, ..live() }, clock.at(2_000), &mut out);
        control.face_gone(false, clock.at(2_100), &mut out);
        out.clear();
        control.capture(live(), clock.at(2_200), &mut out);
        assert!(!begins(&out), "{out:?}");
        assert_eq!(sent(&out), [off(1, OffReason::Face)]);
        assert!(begins(&shown(&mut control, true, live(), clock.at(2_300))));
        // A pause and a resume while the face is gone: held for the face too.
        let mut out = Vec::new();
        control.pause(clock.at(3_000), &mut out);
        control.face_gone(false, clock.at(3_100), &mut out);
        out.clear();
        control.resume(live(), clock.at(3_200), &mut out);
        assert!(!begins(&out), "{out:?}");
        assert_eq!(sent(&out), [off(1, OffReason::Face)]);
        let out = shown(&mut control, true, live(), clock.at(3_300));
        assert_eq!(acts(&out)[0], begin(4, RETURN_QUIET));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_third_end_inside_a_minute_ends_the_grant() {
        let clock = Clock::new();
        let mut ends = FaceEnds::default();
        let at = |ms: u64| clock.at(ms).at;
        // Ends a minute apart or more never count three.
        for ms in [0, 60_000, 120_000, 180_000] {
            assert!(!ends.ended(at(ms)).third, "{ms}");
        }
        // Three inside a minute: the third ends the grant. Each face is still started again at once.
        let mut ends = FaceEnds::default();
        assert_eq!(ends.ended(at(0)), FaceEnd { third: false, start_at: at(0) });
        assert_eq!(ends.ended(at(20_000)), FaceEnd { third: false, start_at: at(20_000) });
        assert_eq!(ends.ended(at(59_000)), FaceEnd { third: true, start_at: at(59_000) });
        // A face that keeps ending is started no more than once each 10 s until the minute is over.
        assert_eq!(ends.ended(at(59_500)), FaceEnd { third: true, start_at: at(59_500) + FACE_RETRY });
        assert_eq!(FACE_RETRY, Duration::from_secs(10));
        // Control: two ends suspend, the third ends the grant with `face`, keep false.
        let mut control = split();
        grant(&mut control, &clock, 1, 0);
        shown(&mut control, true, live(), clock.at(100));
        let mut out = Vec::new();
        control.face_gone(false, clock.at(1_000), &mut out);
        shown(&mut control, true, live(), clock.at(1_100));
        control.face_gone(false, clock.at(2_000), &mut out);
        assert_eq!(control.granted(), Some(1));
        out.clear();
        control.face_gone(true, clock.at(3_000), &mut out);
        assert_eq!(control.granted(), None);
        assert!(sent(&out).contains(&off(1, OffReason::FaceGone)), "{out:?}");
        assert!(out.contains(&Action::CloseInp { number: N, g: 1 }));
        assert!(out.contains(&give_back(1)));
        assert!(!OffReason::FaceGone.keep());
        assert_eq!(OffReason::FaceGone.word(), "face");
        // With no grant, a face's end does nothing to the page.
        let mut control = split();
        let mut out = Vec::new();
        control.face_gone(true, clock.at(0), &mut out);
        assert_eq!(out, []);
    }

    // ---- A change of desktop (full access, build step 1, Part F) -----------------------------

    /// Control in the split build at full reach, as the development build starts, with the mark of
    /// the first press from an earlier run.
    #[cfg(feature = "dev")]
    fn full() -> Control {
        let mut control = unheard();
        control.stop_keys_heard();
        control
    }

    /// The same before the stop keys were ever heard on the secure desktop.
    #[cfg(feature = "dev")]
    fn unheard() -> Control {
        let mut control = split();
        control.set_reach(Reach::Full);
        control
    }

    /// Grant 1 on, on the normal desktop, under `reach`: granted at 0, the face's red icon at 10 ms.
    #[cfg(feature = "dev")]
    fn on_under(reach: Reach, clock: &Clock) -> Control {
        let mut control = split();
        control.set_reach(reach);
        control.stop_keys_heard();
        grant(&mut control, clock, 1, 0);
        assert!(begins(&shown(&mut control, true, live(), clock.at(10))));
        control
    }

    /// A change of desktop, with what it did.
    #[cfg(feature = "dev")]
    fn desktop(control: &mut Control, to: Desk, scene: Scene, now: Now) -> Vec<Action> {
        let mut out = Vec::new();
        control.desktop(to, Some(scene), now, &mut out);
        out
    }

    /// The input thread's orders in `out`. Each one releases all, as one call, and clears the gate's
    /// `open`: a begin, a suspend or an end.
    #[cfg(feature = "dev")]
    fn orders(out: &[Action]) -> Vec<InputOrder> {
        out.iter()
            .filter_map(|action| match action {
                Action::Input { order, .. } => Some(*order),
                _ => None,
            })
            .collect()
    }

    /// `out` without the `desk_change` log line, which only a change of desktop writes.
    #[cfg(feature = "dev")]
    fn without_desktop_line(out: &[Action]) -> Vec<Action> {
        out.iter().filter(|action| !matches!(action, Action::Log(LogLine { event: "desk_change", .. }))).cloned().collect()
    }

    // ---- The stop keys on the secure desktop (full access, build step 3, Part C) --------------

    /// What Windows gives of the two sets.
    #[cfg(feature = "dev")]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Gives {
        Both,
        /// One set at a time, whichever desktop it is on: the second is refused while one is held.
        One,
        /// None on the secure desktop.
        NormalOnly,
        Nothing,
    }

    /// The two stop threads, the link and the file, for the tests. Each order is carried out as the
    /// real ones would, by the same `StopKeys`, and its answer goes back to control at once.
    #[cfg(feature = "dev")]
    struct Pc {
        gives: Gives,
        normal: StopKeys,
        secure: StopKeys,
        /// The mark can be saved.
        saves: bool,
    }

    #[cfg(feature = "dev")]
    impl Pc {
        fn new(gives: Gives) -> Pc {
            Pc { gives, normal: StopKeys::default(), secure: StopKeys::default(), saves: true }
        }

        /// Which sets are held: the normal desktop's, the secure one's.
        fn holds(&self) -> (bool, bool) {
            (self.normal.holds(), self.secure.holds())
        }

        /// Carries out `out` and all that comes of it. Gives every action, in order.
        fn run(&mut self, control: &mut Control, mut out: Vec<Action>, now: Now) -> Vec<Action> {
            let scene = Some(live());
            let mut at = 0;
            while at < out.len() {
                match out[at].clone() {
                    Action::Input { order: InputOrder::SelfCheck { g, .. }, .. } => control.self_checked(g, Ok(None), &mut out),
                    Action::AddInp { number, g } => control.inp_added(number, g, true, scene, now, &mut out),
                    Action::SaveStopHeard => control.heard_saved(self.saves, &mut out),
                    Action::Hotkey(order) => {
                        for desk in StopDesk::BOTH {
                            let (normal, secure) = self.holds();
                            let gives = match (self.gives, desk) {
                                (Gives::Both, _) | (Gives::NormalOnly, StopDesk::Normal) => true,
                                (Gives::One, StopDesk::Normal) => !secure,
                                (Gives::One, StopDesk::Secure) => !normal,
                                (Gives::NormalOnly, StopDesk::Secure) | (Gives::Nothing, _) => false,
                            };
                            let keys = if desk == StopDesk::Normal { &mut self.normal } else { &mut self.secure };
                            match keys.carry(order, desk, |_| gives, |_| {}) {
                                Some(StopNote::Registered { g, desk, missing, .. }) => control.hotkey_registered(g, desk, missing, scene, now, &mut out),
                                Some(StopNote::MadeRoom { g, desk }) => control.hotkey_room(g, desk, scene, now, &mut out),
                                Some(StopNote::FirstHeld { missing, .. }) => control.first_held(missing, now),
                                Some(StopNote::Pressed { .. } | StopNote::Ended { .. }) | None => {}
                            }
                        }
                    }
                    _ => {}
                }
                at += 1;
            }
            out
        }

        fn ask(&mut self, control: &mut Control, a: u16, now: Now) -> Vec<Action> {
            let out = ask(control, a, live(), now);
            self.run(control, out, now)
        }

        fn desktop(&mut self, control: &mut Control, to: Desk, now: Now) -> Vec<Action> {
            let out = desktop(control, to, live(), now);
            self.run(control, out, now)
        }

        fn press(&mut self, control: &mut Control, now: Now) -> Vec<Action> {
            let mut out = Vec::new();
            control.secure_stop(now, &mut out);
            self.run(control, out, now)
        }

        /// Grant 1 asked for and on, on the normal desktop, with the face's red icon.
        fn on(&mut self, control: &mut Control, clock: &Clock) {
            self.ask(control, 1, clock.at(0));
            assert!(begins(&shown(control, true, live(), clock.at(10))));
        }
    }

    /// The orders for the stop threads in `out`.
    #[cfg(feature = "dev")]
    fn hotkeys(out: &[Action]) -> Vec<HotkeyOrder> {
        out.iter().filter_map(|action| if let Action::Hotkey(order) = action { Some(*order) } else { None }).collect()
    }

    /// Where each action `is` stands in `out`.
    #[cfg(feature = "dev")]
    fn at(out: &[Action], is: impl Fn(&Action) -> bool) -> usize {
        out.iter().position(is).unwrap_or_else(|| panic!("not there: {out:?}"))
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_grant_registers_the_four_forms_on_both_desktops() {
        let clock = Clock::new();
        let set = |desk| HotkeyOrder::Register { g: 1, desk, again: false };
        for screen in [Desk::Normal, Desk::Lock, Desk::Signin] {
            let (mut control, mut pc) = (full(), Pc::new(Gives::Both));
            pc.desktop(&mut control, screen, clock.at(0));
            let out = pc.ask(&mut control, 1, clock.at(100));
            assert_eq!(control.granted(), Some(1), "{screen:?}");
            // The normal desktop's first, then the secure one's: if Windows gives only one, it is
            // the one a grant can't be without.
            assert_eq!(hotkeys(&out), [set(StopDesk::Normal), set(StopDesk::Secure)], "{screen:?}");
            assert_eq!(pc.holds(), (true, true), "{screen:?}");
            // Nothing more is asked for at a change of desktop: each has its own.
            let mut moved = pc.desktop(&mut control, Desk::Prompt, clock.at(200));
            moved.extend(pc.desktop(&mut control, Desk::Normal, clock.at(300)));
            assert_eq!(hotkeys(&moved), [], "{screen:?}");
            // The grant's end gives both back.
            let mut out = Vec::new();
            control.ctl_end(clock.at(400), &mut out);
            let out = pc.run(&mut control, out, clock.at(400));
            assert_eq!((hotkeys(&out), pc.holds()), (vec![HotkeyOrder::GiveBack { g: 1 }], (false, false)), "{screen:?}");
        }
        // On the normal desktop the secure set is not waited for. On the lock screen it is: no
        // grant, and no `inp`, before its answer.
        for (screen, waits) in [(Desk::Normal, false), (Desk::Lock, true)] {
            let mut control = full();
            desktop(&mut control, screen, live(), clock.at(0));
            let mut out = ask(&mut control, 1, live(), clock.at(0));
            control.self_checked(1, Ok(None), &mut out);
            control.normal_set(1, Forms::NONE, &mut out);
            assert_eq!(!out.contains(&Action::AddInp { number: N, g: 1 }), waits, "{screen:?}");
            control.secure_set(1, Forms::NONE, &mut out);
            assert_eq!(out.iter().filter(|action| **action == Action::AddInp { number: N, g: 1 }).count(), 1, "{screen:?}");
        }
        // The normal desktop's set refused: no grant, as before, and the secure one is never asked for.
        let (mut control, mut pc) = (full(), Pc::new(Gives::Nothing));
        let out = pc.ask(&mut control, 1, clock.at(0));
        assert_eq!(sent(&out), [no(1, CtlNo::NoHotkey)]);
        assert_eq!(hotkeys(&out), [set(StopDesk::Normal), HotkeyOrder::GiveBack { g: 1 }]);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_refused_second_set_is_taken_again_when_the_secure_desktop_shows_once_each_way() {
        let clock = Clock::new();
        let (mut control, mut pc) = (full(), Pc::new(Gives::One));
        pc.on(&mut control, &clock);
        assert_eq!(pc.holds(), (true, false), "Windows gave one set only");
        for round in 0..2 {
            let ms = 1_000 + round * 10_000;
            // To the prompt: control off first, then the normal set makes room, the secure one is
            // taken, and only then control is on again.
            let out = pc.desktop(&mut control, Desk::Prompt, clock.at(ms));
            let room = HotkeyOrder::MakeRoom { g: 1, desk: StopDesk::Normal };
            let again = HotkeyOrder::Register { g: 1, desk: StopDesk::Secure, again: true };
            assert_eq!(hotkeys(&out), [room, again]);
            let off_at = at(&out, |action| *action == input(InputOrder::Suspend(Trigger::NotLive)));
            let taken_at = at(&out, |action| *action == Action::Hotkey(again));
            let on_at = at(&out, |action| matches!(action, Action::Input { order: InputOrder::Begin { .. }, .. }));
            assert!(off_at < at(&out, |action| *action == Action::Hotkey(room)) && taken_at < on_at, "{out:?}");
            assert_eq!(pc.holds(), (false, true));
            // Nothing is asked again while that desktop shows.
            let mut more = Vec::new();
            control.capture_again(live(), clock.at(ms + 2_000), &mut more);
            control.tick(clock.at(ms + 3_000), &mut more);
            assert_eq!(hotkeys(&more), []);
            // And the same on the way back.
            let out = pc.desktop(&mut control, Desk::Normal, clock.at(ms + 5_000));
            let room = HotkeyOrder::MakeRoom { g: 1, desk: StopDesk::Secure };
            let again = HotkeyOrder::Register { g: 1, desk: StopDesk::Normal, again: true };
            assert_eq!(hotkeys(&out), [room, again]);
            let on_at = at(&out, |action| matches!(action, Action::Input { order: InputOrder::Begin { .. }, .. }));
            assert!(at(&out, |action| *action == Action::Hotkey(again)) < on_at, "{out:?}");
            assert_eq!(pc.holds(), (true, false));
        }
        // An ask on the lock screen gets there the same way.
        let (mut control, mut pc) = (full(), Pc::new(Gives::One));
        pc.desktop(&mut control, Desk::Lock, clock.at(0));
        let out = pc.ask(&mut control, 1, clock.at(100));
        assert!(begins(&out), "{out:?}");
        assert_eq!(pc.holds(), (false, true));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn still_refused_suspends_control_there_and_tells_the_phone() {
        let clock = Clock::new();
        // At a prompt: refused once more, then no control there, and the page is told why. The grant
        // is kept.
        let (mut control, mut pc) = (full(), Pc::new(Gives::NormalOnly));
        pc.on(&mut control, &clock);
        let out = pc.desktop(&mut control, Desk::Prompt, clock.at(1_000));
        assert!(!begins(&out), "{out:?}");
        assert_eq!(sent(&out).last(), Some(&off(1, OffReason::NoStop)));
        assert!(OffReason::NoStop.keep());
        assert_eq!(hotkeys(&out).iter().filter(|order| matches!(order, HotkeyOrder::Register { .. })).count(), 1, "{out:?}");
        // Nothing brings it on there, and nothing is tried again.
        let mut more = Vec::new();
        control.capture(live(), clock.at(2_000), &mut more);
        control.capture_again(live(), clock.at(2_100), &mut more);
        control.face_shown(true, Some(live()), clock.at(2_200), &mut more);
        control.pause(clock.at(2_300), &mut more);
        control.resume(live(), clock.at(2_400), &mut more);
        control.tick(clock.at(5_000), &mut more);
        assert_eq!(acts(&more), []);
        assert_eq!(control.granted(), Some(1));
        // The normal desktop again: its set is back, and so is control.
        let out = pc.desktop(&mut control, Desk::Normal, clock.at(6_000));
        assert!(begins(&out), "{out:?}");
        assert_eq!(pc.holds(), (true, false));
        // An ask on the lock screen: refused with the same word, and everything goes back.
        for screen in [Desk::Lock, Desk::Signin] {
            let (mut control, mut pc) = (full(), Pc::new(Gives::NormalOnly));
            pc.desktop(&mut control, screen, clock.at(0));
            let out = pc.ask(&mut control, 1, clock.at(100));
            assert_eq!(sent(&out), [no(1, CtlNo::NoStop)], "{screen:?}");
            assert_eq!((control.granting(), pc.holds()), (false, (false, false)), "{screen:?}");
            assert!(!shows_or_grants(&out), "{screen:?}: {out:?}");
            // The stop key wasn't taken on the normal desktop, so the PC says nothing of it.
            assert!(!control.view().hotkey_taken);
        }
        // Back on the normal desktop, where another program took the keys meanwhile: the same there.
        let (mut control, mut pc) = (full(), Pc::new(Gives::One));
        pc.on(&mut control, &clock);
        pc.desktop(&mut control, Desk::Prompt, clock.at(1_000));
        pc.gives = Gives::Nothing;
        let out = pc.desktop(&mut control, Desk::Normal, clock.at(2_000));
        assert!(!begins(&out), "{out:?}");
        assert_eq!(sent(&out).last(), Some(&off(1, OffReason::NoStop)));
    }

    /// The answers of the two threads come when they come: the desktop changed back, the grant
    /// ended, or the ask ran out before them.
    #[cfg(feature = "dev")]
    #[test]
    fn late_answers_of_the_stop_threads_give_no_control() {
        let clock = Clock::new();
        let room = |control: &mut Control, desk, ms| {
            let mut out = Vec::new();
            control.hotkey_room(1, desk, Some(live()), clock.at(ms), &mut out);
            out
        };
        // The prompt came and went before its set made room.
        let mut control = full();
        ask(&mut control, 1, live(), clock.at(0));
        let mut out = Vec::new();
        control.self_checked(1, Ok(None), &mut out);
        control.normal_set(1, Forms::NONE, &mut out);
        control.secure_set(1, Forms::ALL, &mut out);
        control.inp_added(N, 1, true, Some(live()), clock.at(50), &mut out);
        shown(&mut control, true, live(), clock.at(100));
        desktop(&mut control, Desk::Prompt, live(), clock.at(1_000));
        let out = desktop(&mut control, Desk::Normal, live(), clock.at(1_010));
        assert_eq!(acts(&out), [], "the normal set may be gone already");
        let out = room(&mut control, StopDesk::Normal, 1_020);
        assert_eq!(acts(&out), [Action::Hotkey(HotkeyOrder::Register { g: 1, desk: StopDesk::Normal, again: true })]);
        let mut out = Vec::new();
        control.normal_set(1, Forms::NONE, &mut out);
        assert!(begins(&out), "{out:?}");
        // During a move to a desktop nothing is asked for; the end of the move does it.
        desktop(&mut control, Desk::Prompt, live(), clock.at(2_000));
        let mut out = Vec::new();
        control.moves(Desk::Normal, clock.at(2_010), &mut out);
        assert_eq!(room(&mut control, StopDesk::Normal, 2_020), []);
        let out = desktop(&mut control, Desk::Normal, live(), clock.at(2_030));
        assert_eq!(hotkeys(&out), [HotkeyOrder::Register { g: 1, desk: StopDesk::Normal, again: true }]);
        // The grant ended: an answer for it only gives back, and a room made asks for nothing.
        let mut out = Vec::new();
        control.ctl_end(clock.at(3_000), &mut out);
        assert_eq!(room(&mut control, StopDesk::Normal, 3_010), []);
        let mut out = Vec::new();
        control.secure_set(1, Forms::NONE, &mut out);
        assert_eq!(out, [give_back(1)]);
        // An ask on the lock screen dropped while the secure set is out: the answer ends its clean-up.
        let mut control = full();
        desktop(&mut control, Desk::Lock, live(), clock.at(0));
        let mut out = ask(&mut control, 1, live(), clock.at(100));
        control.self_checked(1, Ok(None), &mut out);
        control.normal_set(1, Forms::NONE, &mut out);
        let mut out = Vec::new();
        control.ctl_end(clock.at(200), &mut out);
        assert!(out.contains(&give_back(1)) && control.granting());
        control.secure_set(1, Forms::NONE, &mut out);
        assert!(!control.granting() && !shows_or_grants(&out));
        // Not answered in the ask's 2 s: refused, and all goes back.
        let mut out = ask(&mut control, 2, live(), clock.at(1_000));
        control.self_checked(2, Ok(None), &mut out);
        control.normal_set(2, Forms::NONE, &mut out);
        let mut out = Vec::new();
        control.tick(clock.at(3_000), &mut out);
        assert_eq!(acts(&out), [give_back(2), Action::SendCtl { number: N, message: no(2, CtlNo::Error) }]);
    }

    /// Step 3, Part F: a stop thread ended by itself, so no key is heard on its desktop any more. Any
    /// grant ends and any ask is dropped, on whichever desktop: control never stays on with no stop
    /// key. Allow control stays ticked. After it that thread refuses every form: with the first one
    /// gone there is no grant, with the second one gone there is none on the secure desktop.
    #[cfg(feature = "dev")]
    #[test]
    fn a_stop_thread_that_ended_ends_the_grant_and_leaves_its_desktop_without_control() {
        let clock = Clock::new();
        let over = |control: &mut Control, desk, ms| {
            let mut out = Vec::new();
            control.stop_thread_ended(desk, clock.at(ms), &mut out);
            out
        };
        let gone = |desk| if desk == StopDesk::Normal { Gives::Nothing } else { Gives::NormalOnly };
        for ended in StopDesk::BOTH {
            for shows in [Desk::Normal, Desk::Prompt] {
                let (mut control, mut pc) = (full(), Pc::new(Gives::Both));
                pc.on(&mut control, &clock);
                if shows == Desk::Prompt {
                    assert!(begins(&pc.desktop(&mut control, shows, clock.at(1_000))));
                }
                pc.gives = gone(ended);
                let out = over(&mut control, ended, 2_000);
                assert_eq!(out.first(), Some(&input(InputOrder::End(Trigger::Ended))), "{ended:?} {shows:?}: let go of first");
                assert!(sent(&out).contains(&off(1, OffReason::Error)) && !OffReason::Error.keep());
                assert!(out.contains(&give_back(1)), "the other thread's set goes back");
                pc.run(&mut control, out, clock.at(2_000));
                assert!(!control.granting() && control.view().allow, "{ended:?} {shows:?}");
                // Back on the normal desktop, a new tap: refused without the first thread. Without the
                // second one it gives control there, and none at a prompt.
                pc.desktop(&mut control, Desk::Normal, clock.at(3_000));
                let out = pc.ask(&mut control, 2, clock.at(3_100));
                assert_eq!(sent(&out).contains(&no(2, CtlNo::NoHotkey)), ended == StopDesk::Normal, "{shows:?}: {out:?}");
                if ended == StopDesk::Secure {
                    assert!(begins(&shown(&mut control, true, live(), clock.at(3_200))));
                    let out = pc.desktop(&mut control, Desk::Prompt, clock.at(4_000));
                    assert!(!begins(&out), "{out:?}");
                    assert_eq!(sent(&out).last(), Some(&off(2, OffReason::NoStop)));
                }
            }
        }
        // An ask that waits for that thread's answer, which never comes.
        let mut control = full();
        desktop(&mut control, Desk::Lock, live(), clock.at(0));
        let mut out = ask(&mut control, 1, live(), clock.at(100));
        control.self_checked(1, Ok(None), &mut out);
        control.normal_set(1, Forms::NONE, &mut out);
        let out = over(&mut control, StopDesk::Secure, 200);
        assert_eq!(sent(&out), [no(1, CtlNo::Error)]);
        assert!(out.contains(&give_back(1)));
        // The set for the first press went with the thread: no press can be heard, and the phone is told.
        let (mut control, mut pc) = (unheard(), Pc::new(Gives::Both));
        pc.desktop(&mut control, Desk::Lock, clock.at(0));
        assert!(pc.secure.holds());
        assert_eq!(over(&mut control, StopDesk::Secure, 100), []);
        assert_eq!(control.next_deadline(), None, "nothing is tried again");
        assert_eq!(sent(&ask(&mut control, 1, live(), clock.at(200))), [no(1, CtlNo::NoStop)]);
    }

    /// Stop 1 of the plan: until a press was heard on the secure desktop there is no control there,
    /// whatever asks for it, and the page hears `stop_first`.
    #[cfg(feature = "dev")]
    #[test]
    fn no_control_on_the_secure_desktop_before_the_first_press_was_heard() {
        let clock = Clock::new();
        for gives in [Gives::Both, Gives::One] {
            // A grant that goes on into a prompt: suspended, the grant kept.
            let (mut control, mut pc) = (unheard(), Pc::new(gives));
            pc.on(&mut control, &clock);
            let out = pc.desktop(&mut control, Desk::Prompt, clock.at(1_000));
            assert!(!begins(&out), "{gives:?}: {out:?}");
            assert!(orders(&out).contains(&InputOrder::Suspend(Trigger::NotLive)));
            assert_eq!(sent(&out).last(), Some(&off(1, OffReason::StopFirst)), "{gives:?}");
            assert!(OffReason::StopFirst.keep());
            let mut more = Vec::new();
            control.capture_again(live(), clock.at(1_500), &mut more);
            control.capture(Scene { capture: Showing::NoSignal, ..live() }, clock.at(1_600), &mut more);
            control.capture(live(), clock.at(1_700), &mut more);
            control.pause(clock.at(1_800), &mut more);
            control.resume(live(), clock.at(1_900), &mut more);
            control.face_shown(true, Some(live()), clock.at(2_000), &mut more);
            assert_eq!(acts(&more), [], "{gives:?}");
            // The grant's own set hears the first press there. The prompt answered, control is back.
            assert!(pc.secure.holds(), "{gives:?}");
            assert!(begins(&pc.desktop(&mut control, Desk::Normal, clock.at(3_000))), "{gives:?}");
            // A tap on Control on the lock screen or the sign-in screen: refused, no grant.
            for screen in [Desk::Lock, Desk::Signin] {
                let (mut control, mut pc) = (unheard(), Pc::new(gives));
                pc.desktop(&mut control, screen, clock.at(0));
                let out = pc.ask(&mut control, 1, clock.at(100));
                assert_eq!(sent(&out), [no(1, CtlNo::StopFirst)], "{gives:?} {screen:?}");
                assert!(orders(&out).is_empty() && !control.granting(), "{gives:?} {screen:?}");
                // The owner's check: one press there, then the same tap gives control.
                pc.press(&mut control, clock.at(200));
                assert!(begins(&pc.ask(&mut control, 2, clock.at(300))), "{gives:?} {screen:?}");
            }
        }
        // With no set to be had there, the word is `nostop`: no press could be heard.
        let (mut control, mut pc) = (unheard(), Pc::new(Gives::NormalOnly));
        pc.desktop(&mut control, Desk::Lock, clock.at(0));
        assert_eq!(sent(&pc.ask(&mut control, 1, clock.at(100))), [no(1, CtlNo::NoStop)]);
    }

    /// Readings 1, 2 and 5: the mark comes of a press heard on the secure desktop while it shows, and
    /// of nothing else. With nothing standing the press is that alone; with a grant it is a full stop.
    #[cfg(feature = "dev")]
    #[test]
    fn the_first_press_counts_only_while_the_secure_desktop_shows() {
        let clock = Clock::new();
        let heard = |out: &[Action]| out.contains(&Action::SaveStopHeard);
        for desk in [Desk::Prompt, Desk::Lock, Desk::Signin] {
            let (mut control, mut pc) = (unheard(), Pc::new(Gives::Both));
            pc.desktop(&mut control, desk, clock.at(0));
            // A press heard on the normal desktop's thread, and Stop control, set no mark.
            let mut out = Vec::new();
            control.stop(StopBy::Hotkey, clock.at(10), &mut out);
            control.stop(StopBy::Tray, clock.at(20), &mut out);
            assert_eq!(out, [], "{desk:?}");
            // The first press, with no grant: the mark, and nothing else.
            let out = pc.press(&mut control, clock.at(100));
            assert_eq!(out, [Action::SaveStopHeard, Action::Log(line("stop_first", vec![("heard", true.into())])), Action::Hotkey(HotkeyOrder::DropFirst)], "{desk:?}");
            assert!(control.view().allow, "{desk:?}: Allow control stays ticked");
            // Once is enough.
            assert_eq!(pc.press(&mut control, clock.at(200)), [], "{desk:?}");
        }
        // Not where the secure desktop doesn't show: on the normal one, one out of reach, or between.
        for desk in [Desk::Normal, Desk::Unreachable] {
            let mut control = unheard();
            desktop(&mut control, desk, live(), clock.at(0));
            let mut out = Vec::new();
            control.secure_stop(clock.at(100), &mut out);
            assert_eq!(out, [], "{desk:?}");
        }
        let mut control = unheard();
        desktop(&mut control, Desk::Lock, live(), clock.at(0));
        let mut out = Vec::new();
        control.moves(Desk::Normal, clock.at(90), &mut out);
        control.secure_stop(clock.at(100), &mut out);
        assert!(!heard(&out), "{out:?}");
        // With a grant, on or held there: the full stop, and the mark too.
        let (mut control, mut pc) = (unheard(), Pc::new(Gives::Both));
        pc.on(&mut control, &clock);
        pc.desktop(&mut control, Desk::Prompt, clock.at(1_000));
        let out = pc.press(&mut control, clock.at(2_000));
        assert!(heard(&out) && out.contains(&input(InputOrder::End(Trigger::Ended))), "{out:?}");
        assert!(sent(&out).contains(&off(1, OffReason::Hotkey)));
        assert!(lines(&out).contains(&line("hotkey", vec![("what", "pressed".into()), ("desk", "secure".into())])));
        assert_eq!((control.granted(), control.view().allow, pc.holds()), (None, false, (false, false)));
        // And with the mark set: the full stop alone, for a grant and for an ask being set up.
        let (mut control, mut pc) = (full(), Pc::new(Gives::Both));
        pc.on(&mut control, &clock);
        assert!(begins(&pc.desktop(&mut control, Desk::Prompt, clock.at(1_000))));
        let out = pc.press(&mut control, clock.at(2_000));
        assert!(!heard(&out));
        assert_eq!((control.granted(), control.view().allow), (None, false));
        let mut control = full();
        desktop(&mut control, Desk::Lock, live(), clock.at(0));
        ask(&mut control, 1, live(), clock.at(100));
        let mut out = Vec::new();
        control.secure_stop(clock.at(200), &mut out);
        assert!(sent(&out).contains(&no(1, CtlNo::Off)) && !control.view().allow, "{out:?}");
    }

    /// Reading 4: with no grant the secure desktop's set is held only while that desktop shows and
    /// the mark is not set. Refused, it is tried again for a few seconds.
    #[cfg(feature = "dev")]
    #[test]
    fn the_stop_keys_are_held_there_with_no_grant_only_until_the_first_press() {
        let clock = Clock::new();
        let (first, drop) = (HotkeyOrder::HoldFirst { again: false }, HotkeyOrder::DropFirst);
        let (mut control, mut pc) = (unheard(), Pc::new(Gives::Both));
        // From the lock to the unlock. From one secure screen to the next it stays.
        assert_eq!(hotkeys(&pc.desktop(&mut control, Desk::Lock, clock.at(0))), [first]);
        assert_eq!(hotkeys(&pc.desktop(&mut control, Desk::Signin, clock.at(100))), []);
        assert_eq!(pc.holds(), (false, true));
        assert_eq!(hotkeys(&pc.desktop(&mut control, Desk::Normal, clock.at(200))), [drop]);
        assert_eq!(pc.holds(), (false, false));
        // A lock that ends a grant: the grant's go back first, then the set is held for the press.
        pc.on(&mut control, &clock);
        assert_eq!(hotkeys(&pc.desktop(&mut control, Desk::Lock, clock.at(1_000))), [HotkeyOrder::GiveBack { g: 1 }, first]);
        // Heard: given back, and not taken again.
        pc.press(&mut control, clock.at(1_100));
        assert_eq!(pc.holds(), (false, false));
        assert_eq!(hotkeys(&pc.desktop(&mut control, Desk::Normal, clock.at(1_200))), []);
        assert_eq!(hotkeys(&pc.desktop(&mut control, Desk::Lock, clock.at(1_300))), []);

        // Refused: tried again each second, five times in all, then left until the next screen.
        let (mut control, mut pc) = (unheard(), Pc::new(Gives::NormalOnly));
        assert_eq!(hotkeys(&pc.desktop(&mut control, Desk::Lock, clock.at(0))), [first]);
        for second in 1..=4 {
            assert_eq!(control.next_deadline(), Some(clock.at(second * 1_000).at), "{second}");
            let mut out = Vec::new();
            control.tick(clock.at(second * 1_000 - 1), &mut out);
            assert_eq!(out, []);
            control.tick(clock.at(second * 1_000), &mut out);
            let out = pc.run(&mut control, out, clock.at(second * 1_000));
            assert_eq!(hotkeys(&out), [HotkeyOrder::HoldFirst { again: true }], "{second}");
        }
        assert_eq!(control.next_deadline(), None);
        // Given at a later try, the press can be heard.
        pc.desktop(&mut control, Desk::Normal, clock.at(10_000));
        pc.desktop(&mut control, Desk::Lock, clock.at(20_000));
        pc.gives = Gives::Both;
        let mut out = Vec::new();
        control.tick(clock.at(21_000), &mut out);
        pc.run(&mut control, out, clock.at(21_000));
        assert_eq!((pc.holds(), control.next_deadline()), ((false, true), None));
        assert_eq!(sent(&pc.ask(&mut control, 1, clock.at(22_000))), [no(1, CtlNo::StopFirst)]);
    }

    /// Reading 6, with less access: a mark that couldn't be saved is not set. The set is held again
    /// and the next press tries again.
    #[cfg(feature = "dev")]
    #[test]
    fn a_mark_that_cant_be_saved_is_not_set() {
        let clock = Clock::new();
        let (mut control, mut pc) = (unheard(), Pc::new(Gives::Both));
        pc.saves = false;
        pc.desktop(&mut control, Desk::Lock, clock.at(0));
        assert_eq!(pc.press(&mut control, clock.at(100)), [Action::SaveStopHeard]);
        assert_eq!(pc.holds(), (false, true));
        assert_eq!(sent(&pc.ask(&mut control, 1, clock.at(200))), [no(1, CtlNo::StopFirst)]);
        pc.saves = true;
        pc.press(&mut control, clock.at(300));
        assert!(begins(&pc.ask(&mut control, 2, clock.at(400))));
        // A press that ended a grant, with the mark not saved: the set is held for the next one.
        let (mut control, mut pc) = (unheard(), Pc::new(Gives::Both));
        pc.saves = false;
        pc.on(&mut control, &clock);
        pc.desktop(&mut control, Desk::Prompt, clock.at(1_000));
        pc.press(&mut control, clock.at(2_000));
        assert_eq!((control.granted(), pc.holds()), (None, (false, true)));
        // A word about a save nobody asked for sets nothing.
        let mut control = unheard();
        let mut out = Vec::new();
        control.heard_saved(true, &mut out);
        desktop(&mut control, Desk::Lock, live(), clock.at(0));
        assert_eq!(sent(&ask(&mut control, 1, live(), clock.at(100))), [no(1, CtlNo::StopFirst)]);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_normal_desktop_needs_no_mark() {
        let clock = Clock::new();
        for gives in [Gives::Both, Gives::One, Gives::NormalOnly] {
            let (mut control, mut pc) = (unheard(), Pc::new(gives));
            let out = pc.ask(&mut control, 1, clock.at(0));
            assert!(sent(&out).contains(&HelperMessage::Grant { a: 1, g: 1, can: Can::ALL, dbl: None }), "{gives:?}");
            assert!(begins(&shown(&mut control, true, live(), clock.at(10))), "{gives:?}");
            // No set is held without a grant there, so none can be in the way of the next one.
            let mut out = Vec::new();
            control.ctl_end(clock.at(1_000), &mut out);
            pc.run(&mut control, out, clock.at(1_000));
            assert_eq!(pc.holds(), (false, false), "{gives:?}");
        }
    }

    /// Reading 3: the wait belongs to the desktop, not to the change of name. Whatever begins an
    /// epoch on the secure desktop, the wait is in it.
    #[cfg(feature = "dev")]
    #[test]
    fn every_epoch_on_the_secure_desktop_begins_with_the_wait() {
        let clock = Clock::new();
        let quiets = |out: &[Action]| -> Vec<Duration> {
            orders(out).into_iter().filter_map(|order| if let InputOrder::Begin { quiet, .. } = order { Some(quiet) } else { None }).collect()
        };
        for screen in [Desk::Prompt, Desk::Lock, Desk::Signin] {
            let mut control = full();
            if screen == Desk::Prompt {
                grant(&mut control, &clock, 1, 0);
                shown(&mut control, true, live(), clock.at(10));
                assert_eq!(quiets(&desktop(&mut control, screen, live(), clock.at(100))), [SECURE_WAIT]);
            } else {
                desktop(&mut control, screen, live(), clock.at(0));
                let (_, out) = grant(&mut control, &clock, 1, 100);
                assert_eq!(quiets(&out), [SECURE_WAIT], "{screen:?}: a grant given there");
            }
            let hello = || HelperMessage::HelloCtl { w: W, h: H, fps: 60, src: crate::channel::Src::Pattern, hdr: false, ver: "0.1.0" };
            let mut out = Vec::new();
            control.resize(live(), hello(), clock.at(1_000), &mut out);
            assert_eq!(quiets(&out), [SECURE_WAIT], "{screen:?}: a new size");
            let mut out = Vec::new();
            control.capture(Scene { capture: Showing::NoSignal, ..live() }, clock.at(2_000), &mut out);
            control.capture(live(), clock.at(2_100), &mut out);
            assert_eq!(quiets(&out), [SECURE_WAIT], "{screen:?}: the picture lost and back");
            let mut out = Vec::new();
            control.capture_again(live(), clock.at(3_000), &mut out);
            assert_eq!(quiets(&out), [SECURE_WAIT], "{screen:?}: the capture opened again");
            let mut out = Vec::new();
            control.pause(clock.at(4_000), &mut out);
            control.resume(live(), clock.at(5_000), &mut out);
            assert_eq!(quiets(&out), [SECURE_WAIT], "{screen:?}: the app away and back");
            // Away to a desktop out of reach, and back to it.
            desktop(&mut control, Desk::Unreachable, live(), clock.at(6_000));
            let out = desktop(&mut control, screen, live(), clock.at(7_000));
            let goes_on: &[Duration] = if screen == Desk::Prompt { &[SECURE_WAIT] } else { &[] };
            assert_eq!(quiets(&out), goes_on, "{screen:?}: back in reach");
        }
        // A prompt that went and came back before the threads had moved: they never left it.
        let mut control = on_under(Reach::Full, &clock);
        desktop(&mut control, Desk::Prompt, live(), clock.at(100));
        let mut out = Vec::new();
        control.moves(Desk::Normal, clock.at(1_000), &mut out);
        control.moves(Desk::Prompt, clock.at(1_100), &mut out);
        assert_eq!(quiets(&out), []);
        assert_eq!(quiets(&desktop(&mut control, Desk::Prompt, live(), clock.at(1_200))), [SECURE_WAIT]);
    }

    /// Reading 6, while the threads are on their way: nothing begins, whatever asks for it. Control
    /// goes on once they stand.
    #[cfg(feature = "dev")]
    #[test]
    fn during_a_move_no_epoch_begins_and_no_ask_is_taken() {
        let clock = Clock::new();
        let mut control = on_under(Reach::Full, &clock);
        let mut out = Vec::new();
        control.moves(Desk::Prompt, clock.at(1_000), &mut out);
        assert_eq!(out, [], "the grant stands, and the page hears nothing yet");
        control.pause(clock.at(1_010), &mut out);
        control.resume(live(), clock.at(1_020), &mut out);
        control.face_gone(false, clock.at(1_030), &mut out);
        control.face_shown(true, Some(live()), clock.at(1_040), &mut out);
        control.capture(Scene { capture: Showing::NoSignal, ..live() }, clock.at(1_050), &mut out);
        control.capture(live(), clock.at(1_060), &mut out);
        control.capture_again(live(), clock.at(1_070), &mut out);
        assert!(!shows_or_grants(&out), "{out:?}");
        assert_eq!(control.granted(), Some(1));
        assert!(begins(&desktop(&mut control, Desk::Prompt, live(), clock.at(1_100))));
        // An ask: one being set up is dropped, and a new one is refused until they stand.
        let mut control = full();
        ask(&mut control, 1, live(), clock.at(0));
        let mut out = Vec::new();
        control.moves(Desk::Lock, clock.at(100), &mut out);
        assert_eq!(sent(&out), [no(1, CtlNo::Locked)]);
        control.self_checked(1, Ok(None), &mut out);
        assert_eq!(sent(&ask(&mut control, 2, live(), clock.at(3_000))), [no(2, CtlNo::State)]);
        desktop(&mut control, Desk::Lock, live(), clock.at(3_100));
        let out = ask(&mut control, 3, live(), clock.at(3_200));
        assert!(matches!(orders(&out)[..], [InputOrder::SelfCheck { .. }]), "{out:?}");
        // The test command takes the reach back during a move: nothing moves under normal, so
        // control isn't kept off for a move that never ends.
        let mut control = full();
        let mut out = Vec::new();
        control.moves(Desk::Normal, clock.at(0), &mut out);
        control.set_reach(Reach::Normal);
        let out = ask(&mut control, 1, live(), clock.at(100));
        assert!(matches!(orders(&out)[..], [InputOrder::SelfCheck { .. }]), "{out:?}");
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_prompt_goes_on_in_a_new_epoch_after_the_wait() {
        let clock = Clock::new();
        let mut control = on_under(Reach::Full, &clock);
        // The prompt appears: a new epoch with the wait, and `control` on / `back` on it. The grant
        // stands: no `inp` closed, no hotkey given back.
        let out = desktop(&mut control, Desk::Prompt, live(), clock.at(1_000));
        assert_eq!(acts(&out), [begin(2, SECURE_WAIT), Action::SendCtl { number: N, message: on(1, 2, OnReason::Back) }]);
        assert!(lines(&out).contains(&line("desk_change", vec![("from", "normal".into()), ("to", "prompt".into()), ("reach", "full".into())])));
        assert_eq!(control.granted(), Some(1));
        // An ask being set up when the prompt appears is dropped: it was for the desktop before.
        let mut control = full();
        ask(&mut control, 1, live(), clock.at(0));
        let out = desktop(&mut control, Desk::Prompt, live(), clock.at(100));
        assert_eq!(sent(&out), [no(1, CtlNo::State)]);
        assert!(!shows_or_grants(&out));
        // No new ask on the prompt.
        let out = ask(&mut control, 2, live(), clock.at(3_000));
        assert_eq!(sent(&out), [no(2, CtlNo::State)]);
        // Under normal the prompt suspends, as stage 2's.
        let mut control = on_under(Reach::Normal, &clock);
        let out = desktop(&mut control, Desk::Prompt, live(), clock.at(1_000));
        assert_eq!(acts(&out), [input(InputOrder::Suspend(Trigger::NotLive)), Action::SendCtl { number: N, message: off(1, OffReason::Secure) }]);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_wait_comes_at_every_move_to_the_secure_desktop_and_the_longer_wait_holds() {
        let clock = Clock::new();
        assert_eq!(SECURE_WAIT, Duration::from_secs(1));
        // A grant begun on the lock screen: its first epoch waits too.
        let mut control = full();
        desktop(&mut control, Desk::Lock, live(), clock.at(0));
        let (_, out) = grant(&mut control, &clock, 1, 100);
        assert!(out.contains(&begin(1, SECURE_WAIT)), "{out:?}");
        // A resume that lands while a prompt shows: the return's half second and the prompt's
        // second meet, and the second holds. The prompt came while the app was away.
        let mut control = on_under(Reach::Full, &clock);
        let mut out = Vec::new();
        control.pause(clock.at(1_000), &mut out);
        let out = desktop(&mut control, Desk::Prompt, Scene { paused: true, ..live() }, clock.at(2_000));
        assert!(orders(&out).is_empty() && !shows_or_grants(&out), "nothing goes on while the app is away: {out:?}");
        let mut out = Vec::new();
        control.resume(live(), clock.at(3_000), &mut out);
        assert_eq!(acts(&out), [begin(2, SECURE_WAIT), Action::SendCtl { number: N, message: on(1, 2, OnReason::Back) }]);
        assert!(SECURE_WAIT > RETURN_QUIET);
        // The prompt first, then the pause: the same.
        let mut control = on_under(Reach::Full, &clock);
        desktop(&mut control, Desk::Prompt, live(), clock.at(1_000));
        let mut out = Vec::new();
        control.pause(clock.at(2_000), &mut out);
        out.clear();
        control.resume(live(), clock.at(3_000), &mut out);
        assert_eq!(acts(&out)[0], begin(3, SECURE_WAIT));
        // A suspension that ends while the prompt shows waits again too.
        let mut out = Vec::new();
        control.capture(Scene { capture: Showing::NoSignal, ..live() }, clock.at(4_000), &mut out);
        out.clear();
        control.capture(live(), clock.at(5_000), &mut out);
        assert_eq!(acts(&out)[0], begin(4, SECURE_WAIT));
        // The prompt answered: no wait of its own (the gate keeps what is left of the one before).
        let out = desktop(&mut control, Desk::Normal, live(), clock.at(6_000));
        assert_eq!(acts(&out)[0], begin(5, Duration::ZERO));
        // Back after the app was away, on the normal desktop: the half second only.
        let mut out = Vec::new();
        control.pause(clock.at(7_000), &mut out);
        out.clear();
        control.resume(live(), clock.at(8_000), &mut out);
        assert_eq!(acts(&out)[0], begin(6, RETURN_QUIET));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_prompt_answered_goes_on_with_no_wait() {
        let clock = Clock::new();
        let mut control = on_under(Reach::Full, &clock);
        desktop(&mut control, Desk::Prompt, live(), clock.at(1_000));
        let out = desktop(&mut control, Desk::Normal, live(), clock.at(2_000));
        assert_eq!(acts(&out), [begin(3, Duration::ZERO), Action::SendCtl { number: N, message: on(1, 3, OnReason::Back) }]);
        // The face ended while the prompt showed: suspended there, and back on the normal desktop
        // only at the new face's red icon.
        let mut control = on_under(Reach::Full, &clock);
        desktop(&mut control, Desk::Prompt, live(), clock.at(1_000));
        let mut out = Vec::new();
        control.face_gone(false, clock.at(1_500), &mut out);
        assert_eq!(acts(&out), [input(InputOrder::Suspend(Trigger::NotLive)), Action::SendCtl { number: N, message: off(1, OffReason::Face) }]);
        let out = desktop(&mut control, Desk::Normal, live(), clock.at(2_000));
        assert!(!begins(&out), "{out:?}");
        let out = shown(&mut control, true, live(), clock.at(2_100));
        assert_eq!(acts(&out), [begin(3, Duration::ZERO), Action::SendCtl { number: N, message: on(1, 3, OnReason::Back) }]);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_lock_ends_the_grant_and_leaves_allow_control_ticked() {
        let clock = Clock::new();
        for to in [Desk::Lock, Desk::Signin] {
            for reach in [Reach::Full, Reach::Normal] {
                let mut control = on_under(reach, &clock);
                let out = desktop(&mut control, to, live(), clock.at(1_000));
                assert_eq!(
                    acts(&out),
                    [
                        input(InputOrder::End(Trigger::NotLive)),
                        Action::SendCtl { number: N, message: off(1, OffReason::Locked) },
                        Action::CloseInp { number: N, g: 1 },
                        give_back(1),
                    ],
                    "{to:?} {reach:?}"
                );
                assert!(!out.iter().any(|action| matches!(action, Action::Allow { .. })), "{to:?} {reach:?}");
                assert!(control.view().allow, "{to:?} {reach:?}");
                assert_eq!(control.granted(), None);
                assert!(!OffReason::Locked.keep());
            }
        }
    }

    /// Step 3's security review, S1: Windows' session end ends the face, and the core lives on with the
    /// grant held for it. At a real sign-out the sign-in screen ends that grant, also after Windows'
    /// own screen on the way there read as a prompt and control went on. So does the lock that another
    /// account at the screen counts as. Nothing the next person does, and no face, brings it back.
    #[cfg(feature = "dev")]
    #[test]
    fn after_a_session_end_the_grant_never_serves_the_next_person() {
        let clock = Clock::new();
        for prompt_first in [false, true] {
            for signin in [true, false] {
                let mut control = on_under(Reach::Full, &clock);
                let mut out = Vec::new();
                control.face_gone(false, clock.at(100), &mut out);
                assert_eq!(orders(&out), [InputOrder::Suspend(Trigger::NotLive)]);
                assert_eq!(control.granted(), Some(1), "held for the face");
                if prompt_first {
                    assert!(begins(&desktop(&mut control, Desk::Prompt, live(), clock.at(200))));
                }
                let mut out = Vec::new();
                if signin {
                    out = desktop(&mut control, Desk::Signin, live(), clock.at(1_000));
                } else {
                    control.locked(clock.at(1_000), &mut out);
                }
                assert_eq!(control.granted(), None, "{out:?}");
                assert!(sent(&out).contains(&off(1, OffReason::Locked)) && out.contains(&give_back(1)), "{out:?}");
                // The next person's desktop, and whatever face and picture come with it.
                let mut after = desktop(&mut control, Desk::Normal, live(), clock.at(9_000));
                control.face_shown(true, Some(live()), clock.at(9_100), &mut after);
                control.capture(live(), clock.at(9_200), &mut after);
                control.resume(live(), clock.at(9_300), &mut after);
                assert!(!shows_or_grants(&after), "{after:?}");
                assert_eq!(control.granted(), None);
            }
        }
    }

    /// The states a lock must end, each with the grant's number and what is left to try.
    #[cfg(feature = "dev")]
    #[derive(Clone, Copy, Debug)]
    enum Standing {
        Live,
        AtPrompt,
        Unreachable,
        Away,
        AwayAtPrompt,
        NoFace,
        SettingUp,
        BegunOnTheLockScreen,
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_lock_ends_the_grant_in_every_state_and_nothing_comes_back_by_itself() {
        let clock = Clock::new();
        for standing in [
            Standing::Live,
            Standing::AtPrompt,
            Standing::Unreachable,
            Standing::Away,
            Standing::AwayAtPrompt,
            Standing::NoFace,
            Standing::SettingUp,
            Standing::BegunOnTheLockScreen,
        ] {
            let mut control = full();
            let mut out = Vec::new();
            match standing {
                Standing::SettingUp => {
                    ask(&mut control, 1, live(), clock.at(0));
                    control.self_checked(1, Ok(None), &mut out);
                }
                Standing::BegunOnTheLockScreen => {
                    desktop(&mut control, Desk::Signin, live(), clock.at(0));
                    grant(&mut control, &clock, 1, 0);
                }
                _ => {
                    grant(&mut control, &clock, 1, 0);
                    shown(&mut control, true, live(), clock.at(10));
                }
            }
            match standing {
                Standing::AtPrompt => out.extend(desktop(&mut control, Desk::Prompt, live(), clock.at(100))),
                Standing::Unreachable => out.extend(desktop(&mut control, Desk::Unreachable, live(), clock.at(100))),
                Standing::Away => control.pause(clock.at(100), &mut out),
                Standing::AwayAtPrompt => {
                    control.pause(clock.at(100), &mut out);
                    out.extend(desktop(&mut control, Desk::Prompt, Scene { paused: true, ..live() }, clock.at(150)));
                }
                Standing::NoFace => control.face_gone(false, clock.at(100), &mut out),
                _ => {}
            }
            // Windows locks.
            let out = desktop(&mut control, Desk::Lock, live(), clock.at(1_000));
            assert_eq!(control.granted(), None, "{standing:?}: {out:?}");
            assert!(!shows_or_grants(&out), "{standing:?}: {out:?}");
            if matches!(standing, Standing::SettingUp) {
                assert_eq!(sent(&out), [no(1, CtlNo::Locked)], "{standing:?}");
            } else {
                assert!(sent(&out).contains(&off(1, OffReason::Locked)), "{standing:?}: {out:?}");
                assert!(out.contains(&Action::CloseInp { number: N, g: 1 }) && out.contains(&give_back(1)), "{standing:?}");
            }
            // Nothing brings it back: not the setting up's results, not a resume, not the unlock,
            // not a face's red icon, not the picture coming back.
            let mut after = Vec::new();
            control.normal_set(1, Forms::NONE, &mut after);
            control.inp_added(N, 1, true, Some(live()), clock.at(1_100), &mut after);
            control.resume(live(), clock.at(2_000), &mut after);
            after.extend(desktop(&mut control, Desk::Normal, live(), clock.at(3_000)));
            control.face_shown(true, Some(live()), clock.at(3_100), &mut after);
            control.capture(live(), clock.at(3_200), &mut after);
            control.resume(live(), clock.at(3_300), &mut after);
            assert!(!shows_or_grants(&after), "{standing:?}: {after:?}");
            assert_eq!(control.granted(), None, "{standing:?}");
            // Only a new tap on Control asks again, and Allow control is still ticked for it.
            control.tick(clock.at(5_000), &mut after);
            assert!(control.view().allow, "{standing:?}");
            let out = ask(&mut control, 2, live(), clock.at(5_000));
            assert!(orders(&out).contains(&InputOrder::SelfCheck { g: 2, w: W, h: H }), "{standing:?}: {out:?}");
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn on_the_lock_screen_a_new_ask_is_granted_under_full_only() {
        let clock = Clock::new();
        for screen in [Desk::Lock, Desk::Signin] {
            // Full: the usual two things, the bond and the tick, and the grant is given there. No
            // face is needed on the secure desktop; its first epoch waits.
            let mut control = full();
            desktop(&mut control, screen, live(), clock.at(0));
            let (g, out) = grant(&mut control, &clock, 1, 1_000);
            assert_eq!(
                acts(&out),
                [
                    Action::PublishGrant(g),
                    input(InputOrder::SelfCheck { g, w: W, h: H }),
                    register(g, StopDesk::Normal),
                    register(g, StopDesk::Secure),
                    Action::AddInp { number: N, g },
                    Action::NotifyControl,
                    Action::SendCtl { number: N, message: HelperMessage::Grant { a: 1, g, can: Can::ALL, dbl: Some(500) } },
                    begin(1, SECURE_WAIT),
                    Action::SendCtl { number: N, message: on(g, 1, OnReason::Granted) },
                ],
                "{screen:?}"
            );
            // Without the tick, or without the bond, no grant there either.
            for setup in [ControlSetup { allow: false, ..setup() }, ControlSetup { bonded: false, ..setup() }] {
                let (mut control, _) = opened(setup);
                control.set_reach(Reach::Full);
                desktop(&mut control, screen, live(), clock.at(0));
                let out = ask(&mut control, 1, live(), clock.at(1_000));
                assert!(!shows_or_grants(&out) && orders(&out).is_empty(), "{screen:?} {setup:?}: {out:?}");
            }
            // Normal: refused `locked`, as stage 2 refuses an ask while the PC is locked.
            let mut control = split();
            desktop(&mut control, screen, live(), clock.at(0));
            let out = ask(&mut control, 1, live(), clock.at(1_000));
            assert_eq!(sent(&out), [no(1, CtlNo::Locked)], "{screen:?}");
            assert!(orders(&out).is_empty());
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn after_an_unlock_control_waits_for_the_faces_shown() {
        let clock = Clock::new();
        for (screen, via) in [(Desk::Lock, None), (Desk::Signin, None), (Desk::Lock, Some(Desk::Unreachable))] {
            let mut control = full();
            desktop(&mut control, screen, live(), clock.at(0));
            grant(&mut control, &clock, 1, 100);
            // The face shows the red icon while the lock screen is up: that word is from before
            // the unlock, so it won't count after it.
            assert_eq!(acts(&shown(&mut control, true, live(), clock.at(200))), []);
            if let Some(via) = via {
                let out = desktop(&mut control, via, live(), clock.at(300));
                assert_eq!(acts(&out), [input(InputOrder::Suspend(Trigger::NotLive)), Action::SendCtl { number: N, message: off(1, OffReason::Secure) }]);
            }
            // The unlock: suspended for the face, with the page told why.
            let out = desktop(&mut control, Desk::Normal, live(), clock.at(1_000));
            assert!(!begins(&out), "{screen:?} {via:?}: {out:?}");
            assert_eq!(sent(&out), [off(1, OffReason::Face)], "{screen:?} {via:?}");
            assert_eq!(control.granted(), Some(1));
            // Another icon brings nothing; the red one, reported now, brings control on.
            assert_eq!(acts(&shown(&mut control, false, live(), clock.at(1_100))), []);
            let out = shown(&mut control, true, live(), clock.at(1_200));
            assert_eq!(acts(&out), [begin(2, Duration::ZERO), Action::SendCtl { number: N, message: on(1, 2, OnReason::Back) }], "{screen:?} {via:?}");
        }
        // No face at all after the unlock (a sign-in before any face runs): it stays suspended.
        let mut control = full();
        desktop(&mut control, Desk::Signin, live(), clock.at(0));
        grant(&mut control, &clock, 1, 100);
        let mut out = Vec::new();
        control.face_gone(false, clock.at(200), &mut out);
        let out = desktop(&mut control, Desk::Normal, live(), clock.at(1_000));
        assert!(!begins(&out));
        let mut out = Vec::new();
        control.capture(live(), clock.at(2_000), &mut out);
        control.resume(live(), clock.at(2_100), &mut out);
        assert!(!begins(&out), "{out:?}");
        assert!(begins(&shown(&mut control, true, live(), clock.at(3_000))));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_desktop_the_thread_cant_reach_suspends_and_shows_locked() {
        let clock = Clock::new();
        let mut control = on_under(Reach::Full, &clock);
        let out = desktop(&mut control, Desk::Unreachable, live(), clock.at(1_000));
        assert_eq!(acts(&out), [input(InputOrder::Suspend(Trigger::NotLive)), Action::SendCtl { number: N, message: off(1, OffReason::Secure) }]);
        assert!(OffReason::Secure.keep());
        assert_eq!(control.granted(), Some(1));
        // Nothing brings it back there: the picture, a resume, a face, a new ask.
        let mut out = Vec::new();
        control.capture(live(), clock.at(1_100), &mut out);
        control.face_shown(true, Some(live()), clock.at(1_200), &mut out);
        let mut paused = Vec::new();
        control.pause(clock.at(1_300), &mut paused);
        control.resume(live(), clock.at(1_400), &mut out);
        assert!(!shows_or_grants(&out), "{out:?}");
        let mut control_two = full();
        desktop(&mut control_two, Desk::Unreachable, live(), clock.at(0));
        assert_eq!(sent(&ask(&mut control_two, 1, live(), clock.at(100))), [no(1, CtlNo::State)]);
        // Then a prompt: on, after the wait.
        let out = desktop(&mut control, Desk::Prompt, live(), clock.at(2_000));
        assert_eq!(acts(&out)[0], begin(2, SECURE_WAIT));
        // Under normal: suspended, as stage 2's Secure.
        let mut control = on_under(Reach::Normal, &clock);
        let out = desktop(&mut control, Desk::Unreachable, live(), clock.at(1_000));
        assert_eq!(acts(&out), [input(InputOrder::Suspend(Trigger::NotLive)), Action::SendCtl { number: N, message: off(1, OffReason::Secure) }]);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn each_change_clears_open_and_releases_all_once() {
        let clock = Clock::new();
        let mut control = on_under(Reach::Full, &clock);
        let mut newest = 1;
        // A prompt that comes and is answered in the same moment, then more changes in a row. Each
        // change with control on gives exactly one order to the input thread, which releases all
        // once and clears `open`; each time control goes on it is in a new epoch, the page told it.
        for (ms, to, kind) in [
            (1_000, Desk::Prompt, "begin"),
            (1_000, Desk::Normal, "begin"),
            (1_001, Desk::Prompt, "begin"),
            (1_002, Desk::Unreachable, "suspend"),
            (1_003, Desk::Prompt, "begin"),
            (1_004, Desk::Normal, "suspend"),
        ] {
            let out = desktop(&mut control, to, live(), clock.at(ms));
            let orders = orders(&out);
            assert_eq!(orders.len(), 1, "{to:?} at {ms}: {out:?}");
            match (orders[0], kind) {
                (InputOrder::Begin { epoch, .. }, "begin") => {
                    assert_eq!(epoch, newest + 1, "{to:?} at {ms}");
                    newest = epoch;
                    assert!(sent(&out).contains(&on(1, epoch, OnReason::Back)), "{to:?} at {ms}");
                    // The order comes before the page hears control on.
                    let at_order = out.iter().position(|action| matches!(action, Action::Input { .. })).unwrap();
                    let at_on = out.iter().position(|action| matches!(action, Action::SendCtl { .. })).unwrap();
                    assert!(at_order < at_on);
                }
                (InputOrder::Suspend(Trigger::NotLive), "suspend") => assert!(!begins(&out)),
                (order, kind) => panic!("{to:?} at {ms}: {order:?}, not a {kind}"),
            }
        }
        // Held for the face after coming back from a desktop the thread couldn't reach; on at its
        // red icon, in the next epoch.
        let out = shown(&mut control, true, live(), clock.at(1_100));
        assert_eq!(orders(&out), [InputOrder::Begin { g: 1, can: Can::ALL, epoch: newest + 1, w: W, h: H, quiet: Duration::ZERO }]);
        // The lock: one end.
        let out = desktop(&mut control, Desk::Lock, live(), clock.at(2_000));
        assert_eq!(orders(&out), [InputOrder::End(Trigger::NotLive)]);
        // A suspended grant is shut already and holds nothing: a change that leaves it suspended
        // gives no order, and one that brings it back gives one begin.
        let mut control = on_under(Reach::Full, &clock);
        let mut out = Vec::new();
        control.pause(clock.at(1_000), &mut out);
        for (ms, to) in [(1_100, Desk::Prompt), (1_200, Desk::Normal), (1_300, Desk::Unreachable)] {
            let out = desktop(&mut control, to, Scene { paused: true, ..live() }, clock.at(ms));
            assert!(orders(&out).is_empty(), "{to:?}: {out:?}");
        }
        // The page back and a prompt showing: one begin, and the longer of the two waits.
        let out = desktop(&mut control, Desk::Prompt, live(), clock.at(1_400));
        assert_eq!(orders(&out), [InputOrder::Begin { g: 1, can: Can::ALL, epoch: 2, w: W, h: H, quiet: SECURE_WAIT }]);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn under_normal_every_row_is_stage_2s() {
        let clock = Clock::new();
        let secure = Scene { capture: Showing::Secure, ..live() };
        // The same changes, one control told them as changes of desktop under normal, its twin
        // told stage 2's events: each gives the same actions, step by step, whatever stands.
        for start in ["live", "asking", "none"] {
            let mut control = split();
            let mut twin = split();
            for (one, two) in [(&mut control, &mut twin)] {
                match start {
                    "live" => {
                        grant(one, &clock, 1, 0);
                        shown(one, true, live(), clock.at(10));
                        grant(two, &clock, 1, 0);
                        shown(two, true, live(), clock.at(10));
                    }
                    "asking" => {
                        ask(one, 1, live(), clock.at(0));
                        ask(two, 1, live(), clock.at(0));
                    }
                    _ => {}
                }
            }
            let prompt = |c: &mut Control, now: Now, out: &mut Vec<Action>| c.capture(secure, now, out);
            let back = |c: &mut Control, now: Now, out: &mut Vec<Action>| c.capture(live(), now, out);
            let lock = |c: &mut Control, now: Now, out: &mut Vec<Action>| c.locked(now, out);
            let steps: [(Desk, &dyn Fn(&mut Control, Now, &mut Vec<Action>)); 9] = [
                (Desk::Prompt, &prompt),
                (Desk::Normal, &back),
                (Desk::Unreachable, &prompt),
                (Desk::Prompt, &prompt),
                (Desk::Normal, &back),
                (Desk::Lock, &lock),
                (Desk::Normal, &back),
                (Desk::Signin, &lock),
                (Desk::Normal, &back),
            ];
            for (i, (to, stage_2)) in steps.iter().enumerate() {
                let now = clock.at(1_000 + i as u64 * 100);
                let one = desktop(&mut control, *to, live(), now);
                let mut two = Vec::new();
                stage_2(&mut twin, now, &mut two);
                assert_eq!(without_desktop_line(&one), two, "{start}: step {i}, {to:?}");
                // No full row leaks: no wait of the secure desktop, ever.
                assert!(!orders(&one).iter().any(|order| matches!(order, InputOrder::Begin { quiet, .. } if *quiet == SECURE_WAIT)));
            }
            assert_eq!(control.granted(), twin.granted(), "{start}");
        }
        // No ask off the normal desktop under normal, and none of full's.
        let mut control = split();
        desktop(&mut control, Desk::Lock, live(), clock.at(0));
        assert_eq!(sent(&ask(&mut control, 1, live(), clock.at(100))), [no(1, CtlNo::Locked)]);
        desktop(&mut control, Desk::Prompt, live(), clock.at(200));
        assert_eq!(sent(&ask(&mut control, 2, live(), clock.at(300))), [no(2, CtlNo::State)]);
        // A resume while a prompt shows under normal stays suspended (Part B), as stage 2's capture
        // has it: the twin's scene there is the secure one.
        let mut control = on_under(Reach::Normal, &clock);
        let mut out = Vec::new();
        control.pause(clock.at(1_000), &mut out);
        desktop(&mut control, Desk::Prompt, Scene { paused: true, ..live() }, clock.at(1_100));
        out.clear();
        control.resume(secure, clock.at(1_200), &mut out);
        assert_eq!(out, []);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_stop_key_ends_a_grant_on_the_secure_desktop_and_unticks_allow_control() {
        let clock = Clock::new();
        for screen in [Desk::Prompt, Desk::Lock] {
            for by in [StopBy::Hotkey, StopBy::Tray] {
                let mut control = full();
                if screen == Desk::Prompt {
                    grant(&mut control, &clock, 1, 0);
                    shown(&mut control, true, live(), clock.at(10));
                    desktop(&mut control, screen, live(), clock.at(100));
                } else {
                    desktop(&mut control, screen, live(), clock.at(0));
                    grant(&mut control, &clock, 1, 100);
                }
                let mut out = Vec::new();
                control.stop(by, clock.at(1_000), &mut out);
                assert_eq!(orders(&out), [InputOrder::End(Trigger::Ended)], "{screen:?} {by:?}");
                assert_eq!(control.granted(), None);
                assert!(!control.view().allow, "{screen:?} {by:?}");
            }
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn control_reads_the_reach_at_the_next_change() {
        let clock = Clock::new();
        // Normal at the prompt: suspended. Full from then: the prompt answered brings it back, and
        // the next prompt goes on.
        let mut control = on_under(Reach::Normal, &clock);
        let out = desktop(&mut control, Desk::Prompt, live(), clock.at(1_000));
        assert!(!begins(&out));
        control.set_reach(Reach::Full);
        let out = desktop(&mut control, Desk::Normal, live(), clock.at(2_000));
        assert_eq!(acts(&out)[0], begin(2, Duration::ZERO));
        let out = desktop(&mut control, Desk::Prompt, live(), clock.at(3_000));
        assert_eq!(acts(&out)[0], begin(3, SECURE_WAIT));
        // Back to normal on the prompt: the next change is stage 2's.
        control.set_reach(Reach::Normal);
        let out = desktop(&mut control, Desk::Lock, live(), clock.at(4_000));
        assert_eq!(orders(&out), [InputOrder::End(Trigger::NotLive)]);
    }

    #[test]
    fn pause_suspends_a_live_grant_and_says_off_paused_keep_true() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.pause(clock.at(1_000), &mut out);
        // Release all with the pause's trigger, then `control` off / `paused`, keep true.
        assert_eq!(acts(&out), [input(InputOrder::Suspend(Trigger::Pause)), Action::SendCtl { number: N, message: off(1, OffReason::Paused) }]);
        assert_eq!(
            lines(&out),
            [line(
                "control",
                vec![
                    ("session", N.into()),
                    ("grant", 1.into()),
                    ("on", false.into()),
                    ("epoch", 1.into()),
                    ("reason", "paused".into()),
                    ("keep", true.into())
                ]
            )]
        );
        assert!(OffReason::Paused.keep());
        assert_eq!(
            channel::text(&off(1, OffReason::Paused)),
            r#"{"y":"control","on":false,"g":1,"r":"paused","keep":true}"#
        );
        // The grant stands, `inp` and the hotkey with it: nothing closed, nothing given back.
        assert_eq!(control.granted(), Some(1));
        assert_eq!(control.view().since, Some(UNIX));
        // A second pause says nothing more.
        out.clear();
        control.pause(clock.at(1_100), &mut out);
        assert_eq!(out, []);
        // With no grant, a pause does nothing.
        let (mut control, _) = opened(setup());
        let mut out = Vec::new();
        control.pause(clock.at(1_000), &mut out);
        assert_eq!(out, []);
    }

    #[test]
    fn resume_brings_a_paused_grant_back_on_a_new_epoch_with_the_returns_wait() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.pause(clock.at(1_000), &mut out);
        // Still paused: nothing comes back.
        out.clear();
        control.resume(Scene { paused: true, ..live() }, clock.at(2_000), &mut out);
        control.capture(Scene { paused: true, ..live() }, clock.at(2_000), &mut out);
        assert_eq!(out, []);
        control.resume(live(), clock.at(3_000), &mut out);
        assert_eq!(acts(&out), [begin(2, RETURN_QUIET), Action::SendCtl { number: N, message: on(1, 2, OnReason::Back) }]);
        assert_eq!(RETURN_QUIET, Duration::from_millis(500));
        // A second resume, or one with control on, does nothing.
        out.clear();
        control.resume(live(), clock.at(3_100), &mut out);
        assert_eq!(out, []);
        // A later suspension that had no pause in it comes back with no wait.
        control.capture(Scene { capture: Showing::Secure, ..live() }, clock.at(4_000), &mut out);
        out.clear();
        control.capture(live(), clock.at(5_000), &mut out);
        assert_eq!(acts(&out)[0], begin(3, Duration::ZERO));
        // Another link's resume does nothing.
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.pause(clock.at(1_000), &mut out);
        out.clear();
        control.resume(Scene { number: N + 1, ..live() }, clock.at(2_000), &mut out);
        assert_eq!(out, []);
        assert_eq!(control.granted(), Some(1));
    }

    #[test]
    fn a_pause_during_a_prompt_holds_the_grant_and_the_return_waits_when_the_prompt_goes() {
        let clock = Clock::new();
        let secure = Scene { capture: Showing::Secure, ..live() };
        // The prompt first, then the pause: nothing more is said, the grant is held.
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.capture(secure, clock.at(1_000), &mut out);
        out.clear();
        control.pause(clock.at(2_000), &mut out);
        assert_eq!(out, []);
        assert_eq!(control.granted(), Some(1));
        // Back while the prompt shows: still suspended.
        control.resume(secure, clock.at(3_000), &mut out);
        assert_eq!(out, []);
        // The prompt goes: control comes back, with the return's wait.
        control.capture(live(), clock.at(4_000), &mut out);
        assert_eq!(acts(&out), [begin(2, RETURN_QUIET), Action::SendCtl { number: N, message: on(1, 2, OnReason::Back) }]);
        // The pause first, then a prompt while away, gone while away: nothing comes back until
        // the resume.
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.pause(clock.at(1_000), &mut out);
        out.clear();
        control.capture(Scene { paused: true, ..secure }, clock.at(2_000), &mut out);
        control.capture(Scene { paused: true, ..live() }, clock.at(3_000), &mut out);
        assert_eq!(out, []);
        control.resume(live(), clock.at(4_000), &mut out);
        assert_eq!(acts(&out)[0], begin(2, RETURN_QUIET));
    }

    #[test]
    fn every_end_while_paused_ends_the_grant_and_resume_brings_nothing_back() {
        let clock = Clock::new();
        for (way, reason) in [
            (Way::Lock, Some(OffReason::Locked)),
            (Way::Hotkey, Some(OffReason::Hotkey)),
            (Way::StopControl, Some(OffReason::Tray)),
            (Way::Untick, Some(OffReason::AllowOff)),
            (Way::CtlEnd, Some(OffReason::Ended)),
            (Way::Link, None),
            (Way::Quit, None),
        ] {
            let (mut control, _) = opened(setup());
            grant(&mut control, &clock, 1, 0);
            let mut out = Vec::new();
            control.pause(clock.at(1_000), &mut out);
            out.clear();
            happen(&mut control, way, clock.at(2_000), &mut out);
            if let Some(reason) = reason {
                assert!(sent(&out).contains(&off(1, reason)), "{way:?}");
            }
            assert!(out.contains(&Action::CloseInp { number: N, g: 1 }) && out.contains(&give_back(1)), "{way:?}");
            assert_eq!(control.granted(), None, "{way:?}");
            if matches!(way, Way::Link | Way::Quit) {
                control.ctl_opened(N, &mut out);
            }
            out.clear();
            control.resume(live(), clock.at(3_000), &mut out);
            assert!(!shows_or_grants(&out), "{way:?}");
        }
    }

    #[test]
    fn a_stop_right_after_the_return_ends_the_grant() {
        let clock = Clock::new();
        for (way, reason) in [(Way::Hotkey, OffReason::Hotkey), (Way::StopControl, OffReason::Tray), (Way::Untick, OffReason::AllowOff)] {
            let (mut control, _) = opened(setup());
            grant(&mut control, &clock, 1, 0);
            let mut out = Vec::new();
            control.pause(clock.at(1_000), &mut out);
            control.resume(live(), clock.at(2_000), &mut out);
            out.clear();
            // In the same millisecond.
            happen(&mut control, way, clock.at(2_000), &mut out);
            assert_eq!(acts(&out)[..2], [input(InputOrder::End(Trigger::Ended)), Action::SendCtl { number: N, message: off(1, reason) }]);
            assert_eq!(control.granted(), None);
            assert!(!control.view().allow, "{way:?}");
        }
    }

    /// `pause old`: the helper answers `pause` as helper 0.2.0 does, for the page's check.
    #[test]
    fn pause_old_ends_the_grant_with_keep_false() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        control.pause_as_old(true);
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.pause(clock.at(2_000), &mut out);
        assert_eq!(
            acts(&out),
            [
                input(InputOrder::End(Trigger::Pause)),
                Action::SendCtl { number: N, message: off(1, OffReason::PausedOld) },
                Action::CloseInp { number: N, g: 1 },
                give_back(1),
            ]
        );
        assert_eq!(channel::text(&off(1, OffReason::PausedOld)), r#"{"y":"control","on":false,"g":1,"r":"paused","keep":false}"#);
        let lines = lines(&out);
        assert!(lines.contains(&line(
            "control",
            vec![
                ("session", N.into()),
                ("grant", 1.into()),
                ("on", false.into()),
                ("epoch", 1.into()),
                ("reason", "paused".into()),
                ("keep", false.into())
            ]
        )));
        assert!(lines.contains(&line("ctl_ended", vec![("session", N.into()), ("grant", 1.into()), ("reason", "paused".into()), ("lasted_s", 2.into())])));
        assert_eq!(control.granted(), None);
        // The resume brings nothing back.
        out.clear();
        control.resume(live(), clock.at(3_000), &mut out);
        assert!(!shows_or_grants(&out));
        // `pause new`: held again.
        control.pause_as_old(false);
        grant(&mut control, &clock, 2, 4_000);
        let mut out = Vec::new();
        control.pause(clock.at(5_000), &mut out);
        assert_eq!(sent(&out), [off(2, OffReason::Paused)]);
        assert_eq!(control.granted(), Some(2));
    }

    #[test]
    fn an_ask_being_set_up_is_still_abandoned_by_pause() {
        let clock = Clock::new();
        for step in 0..3 {
            let (mut control, _) = opened(setup());
            let mut out = ask(&mut control, 1, live(), clock.at(0));
            if step >= 1 {
                control.self_checked(1, Ok(None), &mut out);
            }
            if step >= 2 {
                control.normal_set(1, Forms::NONE, &mut out);
            }
            out.clear();
            control.pause(clock.at(500), &mut out);
            assert!(!shows_or_grants(&out), "{step}");
            assert_eq!(sent(&out), [no(1, CtlNo::State)], "{step}");
            assert!(lines(&out).contains(&refused(1, "state", None, true)), "{step}");
            // Whatever result comes after is only cleaned up; the resume brings nothing.
            let mut late = Vec::new();
            match step {
                0 => control.self_checked(1, Ok(None), &mut late),
                1 => control.normal_set(1, Forms::NONE, &mut late),
                _ => control.inp_added(N, 1, true, Some(live()), clock.at(600), &mut late),
            }
            control.resume(live(), clock.at(700), &mut late);
            assert!(!shows_or_grants(&late), "{step}");
            assert_eq!(control.granted(), None, "{step}");
        }
    }

    #[test]
    fn a_new_size_releases_with_a_new_epoch_before_hello_then_says_back() {
        let clock = Clock::new();
        let hello = HelperMessage::Hello { w: 1920, h: 1080, fps: 60, src: crate::channel::Src::Pattern, hdr: false, ver: "0.1.0" };
        let bigger = Scene { w: 1920, h: 1080, ..live() };
        // No grant: only the hello.
        let (mut control, _) = opened(setup());
        let mut out = Vec::new();
        control.resize(bigger, hello.clone(), clock.at(0), &mut out);
        assert_eq!(out, [Action::SendCtl { number: N, message: hello.clone() }]);
        grant(&mut control, &clock, 1, 0);
        out.clear();
        control.resize(bigger, hello.clone(), clock.at(1_000), &mut out);
        assert_eq!(
            acts(&out),
            [
                input(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 2, w: 1920, h: 1080, quiet: Duration::ZERO }),
                Action::SendCtl { number: N, message: hello.clone() },
                Action::SendCtl { number: N, message: on(1, 2, OnReason::Back) },
            ]
        );
        // While suspended: the hello only; the size counts when control comes back.
        out.clear();
        control.capture(Scene { capture: Showing::Secure, ..bigger }, clock.at(2_000), &mut out);
        out.clear();
        control.resize(Scene { capture: Showing::Secure, w: 1280, h: 720, ..bigger }, hello.clone(), clock.at(3_000), &mut out);
        assert_eq!(out, [Action::SendCtl { number: N, message: hello }]);
        out.clear();
        control.capture(live(), clock.at(4_000), &mut out);
        assert_eq!(acts(&out)[0], input(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 3, w: W, h: H, quiet: Duration::ZERO }));
        // A size of 0 while on: the hello, then the grant is suspended with nosignal.
        let none = HelperMessage::Hello { w: 0, h: 0, fps: 60, src: crate::channel::Src::Pattern, hdr: false, ver: "0.1.0" };
        out.clear();
        control.resize(Scene { w: 0, h: 0, ..live() }, none.clone(), clock.at(5_000), &mut out);
        assert_eq!(
            acts(&out),
            [
                Action::SendCtl { number: N, message: none.clone() },
                input(InputOrder::Suspend(Trigger::NotLive)),
                Action::SendCtl { number: N, message: off(1, OffReason::NoSignal) },
            ]
        );
        assert_eq!(control.granted(), Some(1));
        // ...and while an ask sets up, the ask is abandoned.
        let (mut control, _) = opened(setup());
        ask(&mut control, 1, live(), clock.at(0));
        let mut out = Vec::new();
        control.resize(Scene { w: 0, h: 0, ..live() }, none.clone(), clock.at(100), &mut out);
        assert_eq!(sent(&out), [none, no(1, CtlNo::State)]);
        assert!(lines(&out).contains(&refused(1, "state", None, true)));
    }

    #[test]
    fn a_grant_is_given_only_with_the_desktop_showing() {
        let clock = Clock::new();
        for scene in [Scene { paused: true, ..live() }, Scene { capture: Showing::Secure, ..live() }, Scene { w: 0, h: 0, ..live() }] {
            let (mut control, _) = opened(setup());
            let mut out = ask(&mut control, 1, live(), clock.at(0));
            control.self_checked(1, Ok(None), &mut out);
            control.normal_set(1, Forms::NONE, &mut out);
            out.clear();
            // The session tells control each change as it happens; this is the guard if one were missed.
            control.inp_added(N, 1, true, Some(scene), clock.at(100), &mut out);
            assert_eq!(
                acts(&out),
                [Action::CloseInp { number: N, g: 1 }, give_back(1), Action::SendCtl { number: N, message: no(1, CtlNo::State) }],
                "{scene:?}"
            );
            assert!(!shows_or_grants(&out));
            // A link that went without telling control: everything goes back, nothing is said to
            // the page, and the log says the ask was dropped with the link.
            let (mut control, _) = opened(setup());
            let mut out = ask(&mut control, 1, live(), clock.at(0));
            control.self_checked(1, Ok(None), &mut out);
            control.normal_set(1, Forms::NONE, &mut out);
            out.clear();
            control.inp_added(N, 1, true, None, clock.at(100), &mut out);
            assert_eq!(acts(&out), [Action::CloseInp { number: N, g: 1 }, give_back(1)]);
            assert_eq!(lines(&out), [refused(1, "link", None, true)]);
            assert_eq!(control.granted(), None);
        }
    }

    #[test]
    fn epochs_count_from_1_on_each_link_and_end_control_past_65535() {
        let clock = Clock::new();
        let hello = HelperMessage::Hello { w: W, h: H, fps: 60, src: crate::channel::Src::Pattern, hdr: false, ver: "0.1.0" };
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        // Up to the last epoch.
        if let Some(link) = control.link.as_mut() {
            link.epoch = 65_534;
        }
        let mut out = Vec::new();
        control.resize(live(), hello.clone(), clock.at(1_000), &mut out);
        assert!(sent(&out).contains(&on(1, 65_535, OnReason::Back)));
        // One more is an end: control off / error, rather than a wrap.
        out.clear();
        control.resize(live(), hello.clone(), clock.at(2_000), &mut out);
        assert_eq!(
            acts(&out),
            [
                input(InputOrder::End(Trigger::Ended)),
                Action::SendCtl { number: N, message: off(1, OffReason::Error) },
                Action::CloseInp { number: N, g: 1 },
                give_back(1),
                Action::SendCtl { number: N, message: hello },
            ]
        );
        // And no grant can start on that link.
        let mut out = ask(&mut control, 2, live(), clock.at(3_000));
        control.self_checked(2, Ok(None), &mut out);
        control.normal_set(2, Forms::NONE, &mut out);
        out.clear();
        control.inp_added(N, 2, true, Some(live()), clock.at(3_000), &mut out);
        assert_eq!(
            acts(&out),
            [Action::CloseInp { number: N, g: 2 }, give_back(2), Action::SendCtl { number: N, message: no(2, CtlNo::Error) }]
        );
        assert!(!shows_or_grants(&out));
    }

    #[test]
    fn a_grant_has_no_time_limit() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        for hour in 1..=24 {
            control.tick(clock.at(hour * 3_600_000), &mut out);
        }
        assert_eq!(out, []);
        assert_eq!(control.granted(), Some(1));
        assert_eq!(control.next_deadline(), None);
    }

    #[test]
    fn a_stop_at_the_pc_unticks_allow_control_and_the_next_ask_is_off() {
        let clock = Clock::new();
        for (by, word) in [(StopBy::Hotkey, "hotkey"), (StopBy::Tray, "stop")] {
            let (mut control, _) = opened(setup());
            grant(&mut control, &clock, 1, 0);
            let mut out = Vec::new();
            control.stop(by, clock.at(1_000), &mut out);
            assert_eq!(sent(&out), [off(1, by.off()), HelperMessage::CtlState { bonded: true, allow: false }]);
            assert!(lines(&out).contains(&line("allow_control", vec![("on", false.into()), ("by", word.into())])));
            assert_eq!(lines(&out).contains(&line("hotkey", vec![("what", "pressed".into()), ("desk", "normal".into())])), by == StopBy::Hotkey);
            assert!(!control.view().allow);
            assert_eq!(sent(&ask(&mut control, 2, live(), clock.at(2_000))), [no(2, CtlNo::Off)]);
            // Ticked again at the PC: one tap gives control.
            out.clear();
            control.allow(true, AllowBy::Tray, clock.at(3_000), &mut out);
            assert_eq!(sent(&out), [HelperMessage::CtlState { bonded: true, allow: true }]);
            assert_eq!(lines(&out), [line("allow_control", vec![("on", true.into()), ("by", "tray".into())])]);
            grant(&mut control, &clock, 3, 4_000);
        }
        // With nothing to stop, a stop changes nothing.
        let (mut control, _) = opened(setup());
        let mut out = Vec::new();
        control.stop(StopBy::Hotkey, clock.at(0), &mut out);
        assert_eq!(out, []);
        assert!(control.view().allow);

        // An ask the page dropped while its hotkey result was still out: the hotkey may stand for
        // a moment, and a press of it counts.
        let (mut control, _) = opened(setup());
        let mut out = ask(&mut control, 1, live(), clock.at(0));
        control.self_checked(1, Ok(None), &mut out);
        control.ctl_end(clock.at(100), &mut out);
        out.clear();
        control.stop(StopBy::Hotkey, clock.at(200), &mut out);
        assert_eq!(sent(&out), [HelperMessage::CtlState { bonded: true, allow: false }]);
        assert_eq!(
            lines(&out),
            [
                line("hotkey", vec![("what", "pressed".into()), ("desk", "normal".into())]),
                line("allow_control", vec![("on", false.into()), ("by", "hotkey".into())])
            ]
        );
        // The result that comes later is still given back.
        out.clear();
        control.normal_set(1, Forms::NONE, &mut out);
        assert_eq!(acts(&out), [give_back(1)]);
        // Unticked already when the ask was dropped: the stop has nothing more to say.
        let (mut control, _) = opened(setup());
        let mut out = ask(&mut control, 1, live(), clock.at(0));
        control.self_checked(1, Ok(None), &mut out);
        control.allow(false, AllowBy::Tray, clock.at(100), &mut out);
        out.clear();
        control.stop(StopBy::Tray, clock.at(200), &mut out);
        assert_eq!(out, []);
    }

    #[test]
    fn the_tick_changes_once_and_the_page_hears_it() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        let mut out = Vec::new();
        control.allow(true, AllowBy::Tray, clock.at(0), &mut out);
        assert_eq!(out, []);
        control.allow(false, AllowBy::Tray, clock.at(0), &mut out);
        assert_eq!(sent(&out), [HelperMessage::CtlState { bonded: true, allow: false }]);
        out.clear();
        control.allow(false, AllowBy::Tray, clock.at(0), &mut out);
        assert_eq!(out, []);
        // With no link open the tick still changes; nothing is sent.
        control.link_gone(Trigger::Link, clock.at(0), &mut out);
        control.allow(true, AllowBy::Tray, clock.at(0), &mut out);
        assert_eq!(sent(&out), []);
        assert!(control.view().allow);
    }

    #[test]
    fn the_pairing_going_takes_the_bond_and_the_tick() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.link_gone(Trigger::Link, clock.at(1_000), &mut out);
        out.clear();
        control.pairing_changed(&mut out);
        // The tick goes to be saved, and is logged once that is tried.
        assert_eq!(out, [Action::Allow { on: false, by: "pairing" }]);
        let view = control.view();
        assert!(!view.bonded && !view.allow);
        control.ctl_opened(N, &mut out);
        assert_eq!(sent(&ask(&mut control, 1, live(), clock.at(2_000))), [no(1, CtlNo::NotBonded)]);
    }

    // ---- The bond ----

    /// The design's F12: the bond is per pairing and per session. A session whose start was opened
    /// under the QR key is never granted, before or after Matches, even once a bond exists.
    #[test]
    fn a_session_not_started_under_the_bond_is_not_bonded() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        let unbonded_start = Scene { under_bond: false, ..live() };
        assert_eq!(sent(&ask(&mut control, 1, unbonded_start, clock.at(0))), [no(1, CtlNo::NotBonded)]);
        // Elevation is still told first.
        let (mut elevated, _) = opened(ControlSetup { elevated: true, ..setup() });
        assert_eq!(sent(&ask(&mut elevated, 1, unbonded_start, clock.at(0))), [no(1, CtlNo::Elevated)]);
        // The same link with its start under the bond is granted.
        let (g, _) = grant(&mut control, &clock, 2, 1_000);
        assert_eq!(g, 2);
    }

    /// The bond ticks Allow control at `bond_kept`, by `bond`, and the page hears `ctl_state` then,
    /// also when the tick was on already. Before a bond exists the tick can't be set at all.
    #[test]
    fn the_bonds_tick_comes_once_the_bond_is_made() {
        let clock = Clock::new();
        let (mut control, _) = opened(ControlSetup { elevated: false, bonded: false, allow: false });
        let mut out = Vec::new();
        // No bond: the tray's item is greyed, and `allow on` changes nothing. A tick kept without a
        // bond reads as off.
        control.allow(true, AllowBy::Tray, clock.at(0), &mut out);
        assert_eq!(out, []);
        assert!(!control.view().allow);
        assert!(!Control::new(ControlSetup { elevated: false, bonded: false, allow: true }).view().allow);
        // Matches: the bond file is written. Nothing is said yet: the page waits for its question.
        control.bond_made();
        assert_eq!(control.view(), ControlView { since: None, allow: false, bonded: true, elevated: false, hotkey_taken: false });
        // `bond_kept`.
        control.bond_tick(&mut out);
        assert_eq!(lines(&out), [line("allow_control", vec![("on", true.into()), ("by", "bond".into())])]);
        assert_eq!(sent(&out), [HelperMessage::CtlState { bonded: true, allow: true }]);
        out.clear();
        // Ticked already: the page still hears it, and the log has nothing new.
        control.bond_tick(&mut out);
        assert_eq!(out, [Action::SendCtl { number: N, message: HelperMessage::CtlState { bonded: true, allow: true } }]);
        assert_eq!(AllowBy::Bond.word(), "bond");
    }

    /// What the bond asks of control: whether a grant is live or being set up.
    #[test]
    fn a_grant_live_or_being_set_up_is_granting() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        assert!(!control.granting());
        ask(&mut control, 1, live(), clock.at(0));
        assert!(control.granting());
        let mut out = Vec::new();
        control.ctl_end(clock.at(10), &mut out);
        // Abandoned while its self-check is out: cleaning up still counts.
        assert!(control.granting());
        control.self_checked(1, Ok(None), &mut out);
        assert!(!control.granting());
        grant(&mut control, &clock, 2, 1_000);
        assert!(control.granting());
        control.ctl_end(clock.at(2_000), &mut out);
        assert!(!control.granting());
    }

    #[test]
    fn results_for_no_ask_are_only_cleaned_up() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        let mut out = Vec::new();
        control.self_checked(5, Ok(None), &mut out);
        assert_eq!(out, []);
        control.normal_set(5, Forms::NONE, &mut out);
        assert_eq!(out, [give_back(5)]);
        out.clear();
        control.inp_added(N, 5, true, Some(live()), clock.at(0), &mut out);
        assert_eq!(out, [Action::CloseInp { number: N, g: 5 }]);
        out.clear();
        control.inp_added(N, 5, false, Some(live()), clock.at(0), &mut out);
        assert_eq!(out, []);
        // A result for the ask setting up, but for another step, is not taken as its own.
        ask(&mut control, 1, live(), clock.at(0));
        control.normal_set(1, Forms::NONE, &mut out);
        assert_eq!(out, [give_back(1)]);
        assert_eq!(control.granted(), None);
        // An input end for an older grant ends nothing.
        let (mut control, _) = opened(setup());
        grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.input_ended(7, InputEnd::Protocol, clock.at(0), &mut out);
        assert_eq!(out, []);
        assert_eq!(control.granted(), Some(1));
    }

    #[test]
    fn grant_numbers_only_grow_across_links() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        ask(&mut control, 1, Scene { locked: true, ..live() }, clock.at(0));
        let (g, _) = grant(&mut control, &clock, 2, 100);
        assert_eq!(g, 2);
        let mut out = Vec::new();
        control.link_gone(Trigger::Link, clock.at(200), &mut out);
        control.ctl_opened(N, &mut out);
        let (g, _) = grant(&mut control, &clock, 1, 300);
        assert_eq!(g, 3);
    }

    #[test]
    fn the_kill_switch_raises_stopped_to_the_newest_grant_and_never_lowers_it() {
        let kill = KillSwitch::default();
        let shared = kill.clone();
        assert_eq!(kill.stopped(), 0);
        // Nothing granted yet: a stop changes nothing.
        kill.raise();
        assert_eq!(kill.stopped(), 0);
        kill.publish(3);
        assert_eq!(kill.stopped(), 0);
        shared.raise();
        assert_eq!(kill.stopped(), 3);
        // A newer grant is above the mark again.
        kill.publish(4);
        assert!(kill.stopped() < 4);
        // An older number published late lowers nothing.
        kill.publish(2);
        kill.raise();
        assert_eq!(shared.stopped(), 4);
        kill.raise();
        assert_eq!(kill.stopped(), 4);
    }

    /// The mark of a face that was asked to close is a mark of its own: it holds input, and it ends no
    /// grant. It only goes up, so an old face's close said late lowers nothing.
    #[test]
    fn the_close_mark_is_the_newest_closed_face_and_leaves_stopped_alone() {
        let kill = KillSwitch::default();
        let shared = kill.clone();
        kill.publish(3);
        assert_eq!(kill.closed_face(), 0);
        shared.close_face(2);
        assert_eq!((kill.closed_face(), kill.stopped()), (2, 0));
        kill.close_face(1);
        assert_eq!(shared.closed_face(), 2);
        // A stop beside it still ends the grant.
        kill.raise();
        assert_eq!((kill.closed_face(), kill.stopped()), (2, 3));
    }

    // ---- Stage 3, build step 2, Part F: the mark before an away grant (rule 12) ----

    /// The scene of an away session after its right code or good pass.
    fn away_scene() -> Scene {
        Scene { away: true, ..live() }
    }

    fn owed_line(g: u64, saved: bool) -> LogLine {
        line("lock_owed", vec![("session", N.into()), ("grant", g.into()), ("saved", saved.into()), ("end_lock", true.into())])
    }

    fn any_input(out: &[Action]) -> bool {
        out.iter().any(|action| matches!(action, Action::Input { .. }))
    }

    /// Rule 12: in an away session the first step is the mark, written and flushed; the self-check
    /// follows its save, then the grant as at home.
    #[test]
    fn an_away_grant_waits_for_the_mark() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        let out = ask(&mut control, 3, away_scene(), clock.at(100));
        assert_eq!(acts(&out), [Action::PublishGrant(1), Action::OweLock { number: N, g: 1 }]);
        let mut out = Vec::new();
        control.lock_owed(1, Owed::Saved, Some(away_scene()), &mut out);
        assert_eq!(out, [Action::Log(owed_line(1, true)), input(InputOrder::SelfCheck { g: 1, w: W, h: H })]);
        control.self_checked(1, Ok(Some(500)), &mut out);
        control.normal_set(1, Forms::NONE, &mut out);
        control.inp_added(N, 1, true, Some(away_scene()), clock.at(400), &mut out);
        assert_eq!(control.granted(), Some(1));
        assert!(sent(&out).contains(&on(1, 1, OnReason::Granted)), "{out:?}");
        assert_eq!(control.newest_grant(), 1);
    }

    /// Rule 12: nothing of the input goes out before the mark is saved, and no `control` on: a
    /// self-check's word, or another grant's mark, moves nothing; an ask whose mark never comes runs
    /// out, and its late mark starts nothing.
    #[test]
    fn no_input_order_goes_out_before_the_mark_is_saved() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        let out = ask(&mut control, 3, away_scene(), clock.at(100));
        assert!(!any_input(&out) && !shows_or_grants(&out), "{out:?}");
        let mut out = Vec::new();
        control.self_checked(1, Ok(Some(500)), &mut out);
        control.lock_owed(2, Owed::Saved, Some(away_scene()), &mut out);
        assert_eq!(out, []);
        // Busy while it waits.
        let out = ask(&mut control, 4, away_scene(), clock.at(200));
        assert!(sent(&out).contains(&no(4, CtlNo::Busy)), "{out:?}");
        // Its 2 s run out: refused `error`, and nothing was given.
        let mut out = Vec::new();
        control.tick(clock.at(2_100), &mut out);
        assert!(sent(&out).contains(&no(3, CtlNo::Error)), "{out:?}");
        control.lock_owed(1, Owed::Saved, Some(away_scene()), &mut out);
        assert!(!any_input(&out) && !shows_or_grants(&out), "{out:?}");
        assert_eq!(control.granted(), None);
    }

    /// Rule 12: a mark that can't be saved refuses the ask `error`, with nothing given.
    #[test]
    fn a_mark_that_cant_be_saved_refuses_the_ask() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        ask(&mut control, 3, away_scene(), clock.at(100));
        let mut out = Vec::new();
        control.lock_owed(1, Owed::Failed, Some(away_scene()), &mut out);
        assert_eq!(sent(&out), [no(3, CtlNo::Error)]);
        assert_eq!(lines(&out), [owed_line(1, false), refused(3, "error", Some(("what", "owed".into())), false)]);
        assert!(!any_input(&out) && !shows_or_grants(&out), "{out:?}");
        assert_eq!(control.granted(), None);
        // Not busy after it: the next ask asks for the mark again.
        let out = ask(&mut control, 4, away_scene(), clock.at(300));
        assert_eq!(acts(&out), [Action::PublishGrant(2), Action::OweLock { number: N, g: 2 }]);
    }

    /// With Lock the PC after away control unticked the ask goes on as with a mark saved, and the
    /// log says no mark was: `saved` false and `end_lock` false. Any other answer says `end_lock`
    /// true.
    #[test]
    fn unticked_the_log_never_says_saved() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        ask(&mut control, 3, away_scene(), clock.at(100));
        let mut out = Vec::new();
        control.lock_owed(1, Owed::Off, Some(away_scene()), &mut out);
        let said = line("lock_owed", vec![("session", N.into()), ("grant", 1.into()), ("saved", false.into()), ("end_lock", false.into())]);
        assert_eq!(out, [Action::Log(said), input(InputOrder::SelfCheck { g: 1, w: W, h: H })]);
        control.self_checked(1, Ok(Some(500)), &mut out);
        control.normal_set(1, Forms::NONE, &mut out);
        control.inp_added(N, 1, true, Some(away_scene()), clock.at(400), &mut out);
        assert_eq!(control.granted(), Some(1));
        // One that comes for no ask, or a second time, starts nothing.
        let mut out = Vec::new();
        control.lock_owed(1, Owed::Off, Some(away_scene()), &mut out);
        control.lock_owed(9, Owed::Off, Some(away_scene()), &mut out);
        assert_eq!(out, []);
    }

    /// A home session's ask writes no mark: its first step is the self-check, as before.
    #[test]
    fn a_home_grant_writes_no_mark() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        let out = ask(&mut control, 3, live(), clock.at(100));
        assert_eq!(acts(&out), [Action::PublishGrant(1), input(InputOrder::SelfCheck { g: 1, w: W, h: H })]);
        let (mut control, _) = opened(setup());
        let (g, out) = grant(&mut control, &clock, 4, 3_000);
        assert!(!out.iter().any(|action| matches!(action, Action::OweLock { .. })), "{out:?}");
        assert!(!lines(&out).iter().any(|line| line.event == "lock_owed"), "{out:?}");
        assert_eq!(control.granted(), Some(g));
    }

    // ---- Unlock: the lock picture's press (the unlock plan, part H3) --------------------------

    /// What the session tells control while Windows' lock picture is up.
    #[cfg(feature = "dev")]
    fn lock_picture() -> Scene {
        Scene { locked: true, lock_picture: true, ..live() }
    }

    /// `full`, with this bond and tick.
    #[cfg(feature = "dev")]
    fn full_with(setup: ControlSetup) -> Control {
        let (mut control, _) = opened(setup);
        control.need_face();
        control.set_reach(Reach::Full);
        control.stop_keys_heard();
        control
    }

    /// The page's `lock_open`, with what it did.
    #[cfg(feature = "dev")]
    fn lock_open(control: &mut Control, scene: Option<Scene>, now: Now) -> Vec<Action> {
        let mut out = Vec::new();
        control.lock_open(scene, now, &mut out);
        out
    }

    /// The clock, with what the try did.
    #[cfg(feature = "dev")]
    fn lock_tick(control: &mut Control, scene: Option<Scene>, now: Now) -> Vec<Action> {
        let mut out = Vec::new();
        control.lock_tick(scene, now, &mut out);
        out
    }

    #[cfg(feature = "dev")]
    fn press(n: u64, key: LockKey) -> Action {
        input(InputOrder::LockOpen { n, key })
    }

    /// The answer and its line, as they go out: `key` and `found` only where there is one.
    #[cfg(feature = "dev")]
    fn answered(ok: bool, r: LockWord, key: Option<&'static str>, found: Option<&'static str>) -> Vec<Action> {
        let mut fields = vec![("session", N.into()), ("ok", ok.into()), ("r", r.word().into())];
        fields.extend(key.map(|key| ("key", key.into())));
        fields.extend(found.map(|found| ("found", found.into())));
        vec![Action::SendCtl { number: N, message: HelperMessage::LockOpen { ok, r } }, Action::Log(line("lock_open", fields))]
    }

    /// One case for each word, and each check wins over every one after it.
    #[cfg(feature = "dev")]
    #[test]
    fn lock_open_is_refused_in_the_checks_order() {
        let clock = Clock::new();
        let no = |r| answered(false, r, None, None);
        let qr = Scene { under_bond: false, ..lock_picture() };
        let unticked = ControlSetup { allow: false, ..setup() };
        for (setup, scene, r) in [
            (ControlSetup { elevated: true, bonded: false, allow: false }, None, LockWord::Elevated),
            (ControlSetup { elevated: true, ..setup() }, Some(lock_picture()), LockWord::Elevated),
            (ControlSetup { bonded: false, allow: false, ..setup() }, None, LockWord::NotBonded),
            (ControlSetup { allow: false, ..setup() }, Some(qr), LockWord::NotBonded),
            (setup(), Some(qr), LockWord::NotBonded),
            (unticked, None, LockWord::Off),
            (unticked, Some(lock_picture()), LockWord::Off),
        ] {
            let mut control = full_with(setup);
            assert_eq!(lock_open(&mut control, scene, clock.at(0)), no(r), "{r:?}");
            assert_eq!(control.next_deadline(), None, "{r:?}");
        }
        // None of those three is counted: ticked, the next one goes at once.
        let mut control = full_with(unticked);
        lock_open(&mut control, Some(lock_picture()), clock.at(0));
        control.allow(true, AllowBy::Tray, clock.at(10), &mut Vec::new());
        assert_eq!(lock_open(&mut control, Some(lock_picture()), clock.at(20)), [press(1, LockKey::Ctrl)]);
        // Too soon after it, over busy and state.
        assert_eq!(lock_open(&mut control, None, clock.at(1_000)), no(LockWord::TooMany));
        // Busy, over state: a try lives, an ask is set up, a grant stands.
        let mut control = full_with(setup());
        lock_open(&mut control, Some(lock_picture()), clock.at(0));
        assert_eq!(lock_open(&mut control, None, clock.at(2_000)), no(LockWord::Busy));
        let mut control = full_with(setup());
        ask(&mut control, 1, live(), clock.at(0));
        assert_eq!(lock_open(&mut control, None, clock.at(100)), no(LockWord::Busy));
        let mut control = full_with(setup());
        grant(&mut control, &clock, 1, 0);
        assert_eq!(lock_open(&mut control, Some(lock_picture()), clock.at(100)), no(LockWord::Busy));
        // State: what the page is shown isn't the lock picture.
        for scene in [
            None,
            Some(live()),
            Some(Scene { lock_picture: false, ..lock_picture() }),
            Some(Scene { paused: true, ..lock_picture() }),
        ] {
            let mut control = full_with(setup());
            assert_eq!(lock_open(&mut control, scene, clock.at(0)), no(LockWord::State), "{scene:?}");
            assert_eq!(control.next_deadline(), None);
        }
        // Under normal reach, on the way to another desktop, and on every other desktop.
        let mut control = full_with(setup());
        control.set_reach(Reach::Normal);
        assert_eq!(lock_open(&mut control, Some(lock_picture()), clock.at(0)), no(LockWord::State));
        let mut control = full_with(setup());
        control.moves(Desk::Prompt, clock.at(0), &mut Vec::new());
        assert_eq!(lock_open(&mut control, Some(lock_picture()), clock.at(0)), no(LockWord::State));
        for desk in [Desk::Prompt, Desk::Lock, Desk::Signin, Desk::Unreachable] {
            let mut control = full_with(setup());
            desktop(&mut control, desk, lock_picture(), clock.at(0));
            assert_eq!(lock_open(&mut control, Some(lock_picture()), clock.at(100)), no(LockWord::State), "{desk:?}");
        }
    }

    /// Rule 5: a whole try is two presses, one answer and one line, and nothing else. No grant number
    /// is picked, so the kill switch's numbers stay, and no lock is owed, away neither.
    #[cfg(feature = "dev")]
    #[test]
    fn lock_open_sets_no_grant_no_epoch_and_owes_no_lock() {
        let clock = Clock::new();
        for scene in [lock_picture(), Scene { away: true, ..lock_picture() }] {
            let mut control = full_with(setup());
            let kill = KillSwitch::default();
            let before = (control.newest_grant(), control.view(), kill.stopped());
            let mut all = lock_open(&mut control, Some(scene), clock.at(0));
            assert!(!control.granting() && control.granted().is_none());
            control.lock_pressed(1, LockKey::Ctrl, LockPress::Pressed(Found::Normal), &mut all);
            all.extend(lock_tick(&mut control, Some(scene), clock.at(1_000)));
            control.lock_pressed(1, LockKey::Space, LockPress::Pressed(Found::Unknown), &mut all);
            assert!(!control.granting() && control.granted().is_none());
            control.lock_desk(Desk::Lock, &mut all);
            let mut wanted = vec![press(1, LockKey::Ctrl), press(1, LockKey::Space)];
            wanted.extend(answered(true, LockWord::Space, Some("space"), Some("unknown")));
            assert_eq!(all, wanted);
            for action in &all {
                match action {
                    Action::PublishGrant(g) => kill.publish(*g),
                    Action::RaiseStop => kill.raise(),
                    _ => {}
                }
            }
            kill.raise();
            assert_eq!((control.newest_grant(), control.view(), kill.stopped()), before);
            // The next ask is the first grant, in the first epoch.
            let (g, out) = grant(&mut control, &clock, 1, 5_000);
            assert_eq!(g, 1);
            assert!(!out.iter().any(|action| matches!(action, Action::Log(LogLine { event: "lock_open", .. }))));
        }
    }

    /// Rule 4: one in 2 s, five a minute. A refused one counts too, as an ask does.
    #[cfg(feature = "dev")]
    #[test]
    fn one_lock_open_in_2_s_and_five_a_minute() {
        let clock = Clock::new();
        let presses = |out: &[Action]| out.iter().any(any_press);
        let too_many = answered(false, LockWord::TooMany, None, None);
        let mut control = full_with(setup());
        // Each try is over before the next: the clock ends it at 2 s.
        let mut go = |ms: u64| {
            lock_tick(&mut control, Some(lock_picture()), clock.at(ms));
            lock_open(&mut control, Some(lock_picture()), clock.at(ms))
        };
        assert!(presses(&go(0)));
        assert_eq!(go(1_999), too_many);
        // That one counts as the last.
        assert_eq!(go(3_998), too_many);
        assert!(presses(&go(5_998)));
        assert!(presses(&go(7_998)));
        // Five so far, the refused ones too.
        assert_eq!(go(10_000), too_many);
        assert_eq!(go(59_999), too_many);
        // Those of the first 6 s are over a minute old by now.
        assert!(presses(&go(66_000)));
    }

    #[cfg(feature = "dev")]
    fn any_press(action: &Action) -> bool {
        matches!(action, Action::Input { order: InputOrder::LockOpen { .. }, .. })
    }

    /// The input thread's no ends the try, and its late word for a try that is over does nothing.
    /// Space waits for the thread's word on Ctrl.
    #[cfg(feature = "dev")]
    #[test]
    fn a_no_from_the_input_thread_ends_the_try_and_an_old_word_does_nothing() {
        let clock = Clock::new();
        for (result, r) in [
            (LockPress::Grant, LockWord::State),
            (LockPress::Desk, LockWord::State),
            (LockPress::Unread, LockWord::State),
            (LockPress::NotLocked, LockWord::State),
            (LockPress::OtherDesktop, LockWord::State),
            (LockPress::Own, LockWord::State),
            (LockPress::Failed, LockWord::Error),
        ] {
            let mut control = full_with(setup());
            lock_open(&mut control, Some(lock_picture()), clock.at(0));
            let mut out = Vec::new();
            control.lock_pressed(1, LockKey::Ctrl, result, &mut out);
            assert_eq!(out, answered(false, r, Some("ctrl"), Some(result.word())), "{result:?}");
            assert_eq!(control.next_deadline(), None);
            // Over: nothing more of it.
            let mut out = Vec::new();
            control.lock_pressed(1, LockKey::Ctrl, result, &mut out);
            control.lock_desk(Desk::Lock, &mut out);
            out.extend(lock_tick(&mut control, Some(lock_picture()), clock.at(2_000)));
            assert_eq!(out, []);
        }
        let mut control = full_with(setup());
        lock_open(&mut control, Some(lock_picture()), clock.at(0));
        // No word on Ctrl yet: no Space at 1 s, and nothing to wake for before the end.
        assert_eq!(control.next_deadline(), Some(clock.at(2_000).at));
        assert_eq!(lock_tick(&mut control, Some(lock_picture()), clock.at(1_000)), []);
        let mut out = Vec::new();
        control.lock_pressed(7, LockKey::Ctrl, LockPress::Failed, &mut out);
        control.lock_pressed(1, LockKey::Space, LockPress::Failed, &mut out);
        assert_eq!(out, []);
        // It comes: Space is due.
        control.lock_pressed(1, LockKey::Ctrl, LockPress::Pressed(Found::Normal), &mut out);
        assert_eq!(out, []);
        assert_eq!(control.next_deadline(), Some(clock.at(1_000).at));
        assert_eq!(lock_tick(&mut control, Some(lock_picture()), clock.at(1_100)), [press(1, LockKey::Space)]);
        // A clock that comes only after the end sends no Space.
        let mut control = full_with(setup());
        lock_open(&mut control, Some(lock_picture()), clock.at(0));
        control.lock_pressed(1, LockKey::Ctrl, LockPress::Pressed(Found::Normal), &mut Vec::new());
        let out = lock_tick(&mut control, Some(lock_picture()), clock.at(2_500));
        assert_eq!(out, answered(false, LockWord::None, Some("ctrl"), Some("normal")));
    }

    /// Whatever else happens to control ends the try with its one answer: the untick, each stop, a
    /// session of Windows gone away. With the link gone only the line is written.
    #[cfg(feature = "dev")]
    #[test]
    fn an_untick_a_stop_or_the_links_end_drops_the_try() {
        let clock = Clock::new();
        let dropped = answered(false, LockWord::State, Some("ctrl"), None);
        let trying = || {
            let mut control = full_with(setup());
            lock_open(&mut control, Some(lock_picture()), clock.at(0));
            control
        };
        let ends: [(&str, fn(&mut Control, Now, &mut Vec<Action>)); 5] = [
            ("untick", |control, now, out| control.allow(false, AllowBy::Tray, now, out)),
            ("hotkey", |control, now, out| control.stop(StopBy::Hotkey, now, out)),
            ("tray", |control, now, out| control.stop(StopBy::Tray, now, out)),
            ("secure stop", |control, now, out| control.secure_stop(now, out)),
            ("session away", |control, now, out| control.locked(now, out)),
        ];
        for (name, end) in ends {
            let mut control = trying();
            let mut out = Vec::new();
            end(&mut control, clock.at(500), &mut out);
            assert_eq!(out[..2], dropped[..], "{name}");
            assert_eq!(lock_tick(&mut control, Some(lock_picture()), clock.at(1_000)), [], "{name}");
        }
        let mut control = trying();
        let mut out = Vec::new();
        control.link_gone(Trigger::Link, clock.at(500), &mut out);
        assert_eq!(out, dropped[1..]);
    }

    /// Rule 13: the lock owed is paid only after every key is let go. A grant that still stands at
    /// the chain's end is ended first, released, as at Lock PC; an ask setting up is dropped.
    #[test]
    fn a_grant_that_stands_at_the_chains_end_is_let_go_first() {
        let clock = Clock::new();
        let (mut control, _) = opened(setup());
        let (g, _) = grant(&mut control, &clock, 1, 0);
        let mut out = Vec::new();
        control.end_for_lock(clock.at(1_000), &mut out);
        assert_eq!(
            acts(&out),
            [
                Action::RaiseStop,
                input(InputOrder::End(Trigger::Ended)),
                Action::SendCtl { number: N, message: off(g, OffReason::Locked) },
                Action::CloseInp { number: N, g },
                give_back(g),
            ]
        );
        assert_eq!(control.granted(), None);
        // Nothing stands: nothing to do.
        let mut out = Vec::new();
        control.end_for_lock(clock.at(1_100), &mut out);
        assert_eq!(out, []);
        // An ask setting up is dropped, and gives nothing after.
        ask(&mut control, 2, away_scene(), clock.at(1_200));
        let mut out = Vec::new();
        control.end_for_lock(clock.at(1_300), &mut out);
        control.lock_owed(2, Owed::Saved, Some(away_scene()), &mut out);
        assert!(!any_input(&out) && !shows_or_grants(&out), "{out:?}");
    }
}
