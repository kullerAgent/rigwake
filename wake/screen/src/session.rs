//! The session: what the helper does with everything that happens, as a pure state machine.
//! Events come in (the phone's messages, the publisher's results, the video thread's and the
//! link's reports, the PC's notices and the clock) and the actions to take come out. Nothing
//! here starts a thread, opens a socket or writes a file: the app's executor does what the
//! actions say. The time comes in with each event, so the tests run on a made-up clock.
//!
//! The phases are Idle, Offered (a start was accepted: the video and the link are being made,
//! the offer goes out and the answer comes back), Live (the link is up; Paused is Live with
//! `paused_since` set) and Ending (the picture failed before `ctl` opened, and a `bye` waits
//! for it).
//!
//! Spec: "Session start" (acceptance rules, flow, waits, the daily cap), "The picture link"
//! (bitrate, recovery), "Data channels" and "Tray".

use std::mem;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::away::{self, Away, AwayCode, SentCode};
use crate::bond::{self, Asked, Bond, BondSetup, Code, Hidden, Made, Prints, Random, Record, StartIs};
use crate::channel::{ByeReason, HelperMessage, Path, PhoneMessage, Screen, Showing, Src};
use crate::control::{AllowBy, Control, ControlSetup, ControlView, Forms, HotkeyOrder, InputEnd, InputOrder, Scene, StopBy};
use crate::input::gate::Trigger;
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::desk::Desk;
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::input::gate::{LockPress, Reach};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::input::keys::LockKey;
use crate::cursor::Shape;
use crate::envelope::{self, Down, Form, NoReason, Refusal, Remembered, Sid};
use crate::link::policy::{
    AWAY_START_ESTIMATE, AwayMode, BitrateSteps, Door, ForwardWhy, KeyframeLimiter, SILENCE_LIMIT,
    START_ESTIMATE, away_target, target_bitrate, worth_changing,
};
use crate::link::rtc::CloseReason;
use crate::log::LogLine;
use crate::signal::budget::{Budget, Counts, Held, LimitKind};
use crate::stopkey::StopDesk;
use crate::tray::{ELEVATED_STATUS, HOTKEY_TAKEN_STATUS, Icon, TrayView, in_control_since};
use crate::video::nvenc::Profile;

/// How long the video and the link have, together, to be ready for the offer. Past it the
/// phone hears `no` / `error`. The page gives up 8 s after it publishes `start` (spec
/// "Waits"); the start's trip here and the `no`'s trip back through ntfy take the rest, so
/// the `no` still finds the page listening and isn't one of the day's messages for nothing.
pub const PREPARE_WAIT: Duration = Duration::from_secs(6);
/// How long the link has to come up once the offer is out; the answer must come inside it
/// (spec "Waits": 15 s).
pub const CONNECT_WAIT: Duration = Duration::from_secs(15);
/// How long the page may stay paused before the session ends (spec "Waits": 60 s).
pub const PAUSE_LIMIT: Duration = Duration::from_secs(60);
/// `stats` goes out once a second.
const STATS_EVERY: Duration = Duration::from_secs(1);
/// The encoder gets a new bitrate at most once a second.
const BITRATE_EVERY: Duration = Duration::from_secs(1);
/// How long a `bye` waits for `ctl` to open, when the picture failed before it did. Past it
/// the link is closed without one.
const BYE_WAIT: Duration = Duration::from_secs(5);
/// How long each thread has to say it stands on the new desktop. Past it the move failed.
#[cfg(any(feature = "dev", feature = "inject"))]
const MOVE_WAIT: Duration = Duration::from_secs(2);
/// How long after a move that failed the desktop is tried again, while the watcher still reads it.
#[cfg(any(feature = "dev", feature = "inject"))]
const MOVE_AGAIN: Duration = Duration::from_secs(1);

/// The tray's words for a session that couldn't start, or whose picture failed.
const NO_ENCODER: &str = "No supported graphics card encoder";
const COULDNT_START: &str = "The picture couldn't start";
const PICTURE_FAILED: &str = "The picture failed";
/// The tray's words while an unbonded link is up.
const FINISHING_PAIRING: &str = "A phone is finishing pairing";

/// The clock as an event sees it: a moment, for the waits, and unix seconds, for the
/// messages' `t`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    pub at: Instant,
    pub unix: u64,
}

/// What a session is made with: what `hello` says, the time base, and the waits.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Where the picture comes from.
    pub src: Src,
    /// Frames a second.
    pub fps: u32,
    /// The helper's version.
    pub version: &'static str,
    /// The process's time base: `pong`'s `t1` counts from it, as the frames' stamps do.
    pub time_base: Instant,
    /// `PREPARE_WAIT`: from the accepted start to the offer.
    pub prepare_wait: Duration,
    /// `CONNECT_WAIT`: from the offer to the link.
    pub connect_wait: Duration,
    /// `PAUSE_LIMIT`: from the page's `pause` to the end, if no `resume` comes.
    pub pause_limit: Duration,
    /// The hour and minute of a moment (seconds from 1970) in the PC's local time, for the
    /// tray's "Phone in control since 14:02": `tray::local_hour_minute`, or a made-up clock in
    /// a test. None when it can't be read.
    pub local_time: fn(u64) -> Option<(u8, u8)>,
    /// Where each new bond's random bytes come from: `bond::system_random`, or a made-up source
    /// in a test.
    pub random: fn() -> Random,
    /// Stage 3: where each pass's random bytes come from: the system's random source, or a
    /// made-up one in a test.
    pub away_draw: fn() -> away::Draw,
}

/// The running session's counters, added up from its start: what the link wrote and what
/// the video encoded. The executor reads them for each tick; the session works out each
/// second from them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    /// Bytes of the pictures the link took.
    pub video_bytes: u64,
    /// The pictures the link took.
    pub frames_sent: u64,
    /// The pictures the encoder made.
    pub frames_encoded: u64,
    /// The encoder's time for them, in microseconds.
    pub encode_us: u64,
    /// Stage 3, step 2, Part H (reading 17): the bytes at the link's sockets, in and out together.
    pub socket_bytes: u64,
}

/// Why a publish failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishFailure {
    /// ntfy couldn't be reached, or the exchange broke off.
    Network,
    /// ntfy answered with this status, not 200 or 429.
    Status(u16),
    /// ntfy answered 429.
    Limited(LimitKind),
}

/// Something that happened, for the session to act on. Events about a session carry its
/// number; one for any number but the newest is about a session that has ended, and is
/// ignored (a 429 still counts).
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A `start` from the phone, opened with `K_up` and read: form 1, today's. The session checks it.
    Start { sid: Sid, t: u64 },
    /// A form 2 `start` (stage 3), opened and read as `Start` is. It gets a form 2 offer.
    Start2 { sid: Sid, t: u64 },
    /// Stage 3: the answer to session `number`'s `AskOutside`, the outside address to offer (fresh,
    /// or the one kept from a session that linked over it), or None: home addresses only. The
    /// asker always answers, at the latest when its own wait ends; the prepare wait runs meanwhile.
    Outside { number: u64, address: Option<Ipv4Addr> },
    /// Stage 3, step 2: how session `number`'s forwarded socket went: None when it was bound, else
    /// why not, one word for the tray (reading 5). The offer then names home addresses only.
    Forward { number: u64, problem: Option<ForwardWhy> },
    /// Stage 3: the door of session `number`'s first packet that is no link check, as the link read
    /// it where packets leave. Again when a home session turns away.
    Path { number: u64, door: Door },
    /// Stage 3: the switch Allow away from home, ticked or not, as screen-away.json holds it (plan
    /// reading 2): read at the core's start, and told again when it changes. A start reads it as it
    /// is accepted.
    Away { on: bool },
    /// Lock the PC after away control, ticked (`by` `menu`) or unticked (`by` `ask`, whose yes alone
    /// unticks). It ends nothing and gives nothing; the change is one `end_lock` line.
    EndLock { on: bool, by: &'static str },
    /// Stage 3, step 2, Part G (reading 20): the switch is unticked `by` the bond going or Stop
    /// RigWake Screen; `Away { on: false }` is the tray's, by `menu`. A grant ends at once, an away
    /// session ends with `bye` `away_off`, and a home session keeps its picture.
    Untick { by: away::By },
    /// Stage 3, step 2: the code file as read for session `number`'s code `sent` (`ReadCode`): None
    /// when it is missing or can't be read, so every code is wrong.
    CodeRead { number: u64, sent: SentCode, kept: Option<AwayCode> },
    /// Stage 3, step 2: the away file was written and flushed, or not (`SaveAway`).
    AwaySaved { ok: bool },
    /// An `answer` from the phone, opened and read. The session checks it.
    Answer { sid: Sid, t: u64, sdp: String },
    /// The publisher's result for a message of the session.
    Published { number: u64, outcome: Result<(), PublishFailure> },
    /// Sealing refused the session's offer: the body would be over 4,096 bytes.
    TooLarge { number: u64 },
    /// The video is prepared: the picture's size, and whether the monitor shows HDR. It
    /// comes again when the size changes. 0 x 0: there is no monitor.
    VideoReady { number: u64, width: u32, height: u32, hdr: bool },
    /// There is no encoder this PC can use.
    VideoNoEncoder { number: u64 },
    /// The video couldn't be prepared, or failed and couldn't be rebuilt. The executor logs why.
    VideoFailed { number: u64 },
    /// What the capture shows: Live, Secure or NoSignal. Locked comes from Windows instead.
    Capture { number: u64, showing: Showing },
    /// A new pointer shape.
    Shape { number: u64, shape: Shape },
    /// The encoder's bitrate in force after a change was asked for; `refused` when the
    /// encoder refused the change.
    Bitrate { number: u64, in_force: u32, refused: bool },
    /// The link couldn't be started.
    LinkCouldntStart { number: u64 },
    /// The link's offer, as SDP text.
    Offer { number: u64, sdp: String },
    /// The two fingerprints the link's handshake checked, for the bond; None when they couldn't
    /// be read. Just before `Connected`.
    Prints { number: u64, prints: Option<Prints> },
    /// The link is up. The video must use this profile.
    Connected { number: u64, profile: Profile },
    /// A data channel opened: "ctl" or "fast".
    ChannelOpen { number: u64, label: String },
    /// A message from the page on `ctl`, read.
    Phone { number: u64, message: PhoneMessage },
    /// The page asked for a key frame.
    KeyframeWanted { number: u64 },
    /// The link's new bandwidth estimate, in bits per second.
    Estimate { number: u64, bps: u64 },
    /// The link is over. Always its last event.
    LinkClosed { number: u64, reason: CloseReason },
    /// The PC was locked or unlocked: Windows' notices, or the development `lock on|off`.
    Locked(bool),
    /// The pairing file changed: a new pairing, or none. In a build with the bond, what the new
    /// pairing's bond starts from (None: a pairing never seen, with no bond file), and the Allow
    /// control tick kept for it, which counts only with a bond.
    PairingChanged { paired: bool, bond: Option<BondSetup>, allow: bool },
    /// Stop watching: the tray, or the development `stop`.
    StopWatching,
    /// The helper is closing: the tray's Quit, signing out, or the development `quit`.
    Quit,
    /// The clock. `totals` are the running session's counters, None when there is none.
    Tick { totals: Option<Totals> },
    /// Allow control ticked or unticked at the PC: the tray, or the development `allow on|off`.
    AllowControl { on: bool },
    /// Control stopped at the PC: the stop hotkey or the tray's Stop control, or the
    /// development `control stop`.
    StopControl(StopBy),
    /// Windows' session was disconnected, switched, taken over by Remote Desktop or signed
    /// out: one of the four session notices beyond the lock.
    SessionAway,
    /// The sink's self-check for grant `g`: passed, with the PC's double-click time when the
    /// sink can say, or the part (1, 2 or 3) that failed.
    SelfChecked { g: u64, result: Result<Option<u32>, u8> },
    /// The stop thread of `desk` registered grant `g`'s hotkey: the forms Windows refused, none when
    /// all four were given.
    HotkeyRegistered { g: u64, desk: StopDesk, missing: Forms },
    /// The stop thread of `desk` gave grant `g`'s hotkey back, so the other desktop's can be taken.
    HotkeyRoom { g: u64, desk: StopDesk },
    /// The secure desktop's stop thread registered the hotkey with no grant, for the first press. In
    /// a build with no core, neither this nor the next two ever come.
    FirstHeld { missing: Forms },
    /// The stop hotkey was pressed on the secure desktop: a stop, and the first press there. Only a
    /// stop thread says it, and `stopkey heard` in the development build. No word of the face, the
    /// page or a part becomes one.
    SecureStopKey,
    /// The mark of the first press was saved, or not.
    StopHeardSaved { ok: bool },
    /// The stop thread of `desk` ended by itself: no key is heard there any more. It raised the stopped
    /// mark as it went. In a build with no core this never comes.
    StopThreadEnded { desk: StopDesk },
    /// Grant `g`'s `inp` was added on session `number`'s link, or not (`apply()` gave an offer).
    InpAdded { number: u64, g: u64, added: bool },
    /// The input thread ended grant `g` itself, and released all.
    InputEnded { g: u64, why: InputEnd },
    /// Code window `window` is up, hidden from capture this way; None: Windows wouldn't hide it,
    /// so nothing was shown.
    CodeShown { window: u64, hidden: Option<Hidden> },
    /// The owner's answer at code window `window`: `bond matches` and `bond no` in the
    /// development build, which answer the window up at the time.
    CodeAnswer { window: u64, answer: CodeAnswer },
    /// The bond file was written, or not.
    BondWritten { ok: bool },
    /// The core's own read of the lock, 2 s after Lock PC for grant `g` of session `number` told
    /// the face `lock` (`asked`: the face took it): whether the PC is locked.
    LockChecked { number: u64, g: u64, asked: bool, locked: bool },
    /// Stage 3, step 2, Part F: the core's own read 2 s after the lock owed (`LockAgain`, with its
    /// word `why`) told the face `lock` (`asked`: the face took it): whether the PC is locked, and
    /// whether nobody is signed in. Either clears the mark.
    LockAgainRead { why: &'static str, asked: bool, locked: bool, nobody: bool },
    /// Stage 3, step 2, Part F: the core started, or a face started: a lock owed outside a chain is
    /// paid now, if none is out.
    PayOwed,
    /// The Timer's answer to the phone, to be published. It belongs to no session, so it goes under
    /// number 0, which no session has: how it went ends none. It counts in the day's count.
    TimerAnswer(Down),
    /// Stage 3, step 2, Part I: the development build's `away end`: the switch's end time is now.
    #[cfg(feature = "dev")]
    AwayEnd,
    /// Part I: the development build's `pass late`: the 90 s of the chain's pass are over now.
    #[cfg(feature = "dev")]
    PassLate,
    /// Part I: the development build's `still soon`: "Still there?" in 10 s and 5 s, until the core
    /// ends.
    #[cfg(feature = "dev")]
    StillSoon,
    /// The split build: the face reports what it shows, the red icon or another.
    #[cfg(any(feature = "dev", feature = "inject"))]
    FaceShown { red: bool },
    /// The split build: the face ended; `third`, the third end inside a minute.
    #[cfg(any(feature = "dev", feature = "inject"))]
    FaceGone { third: bool },
    /// The input desktop reads as another, by the watcher and the core's own read of the lock
    /// (`desk::Feed`). No word of the face is in it.
    #[cfg(any(feature = "dev", feature = "inject"))]
    Desktop(Desk),
    /// The input thread's word for move `n` (`InputOrder::Move`): it stands on that desktop, or
    /// Windows' number for why not.
    #[cfg(any(feature = "dev", feature = "inject"))]
    InputMoved { n: u64, result: Result<(), u32> },
    /// The capture's word for move `n` (`Action::MoveCapture`): the pictures show that desktop now,
    /// or Windows' number, or the helper's, for why not. `rebuilt`: the first try was refused, so the
    /// graphics device and the encoder were dropped too.
    #[cfg(any(feature = "dev", feature = "inject"))]
    CaptureMoved { number: u64, n: u64, result: Result<(), u32>, rebuilt: bool },
    /// The input thread's word on the lock picture's press `n` (`InputOrder::LockOpen`): pressed, or
    /// why not. It never brings control back.
    #[cfg(any(feature = "dev", feature = "inject"))]
    LockPressed { n: u64, key: LockKey, result: LockPress },
    /// The capture was lost and opened again by itself, on the desktop it was on, with no move asked
    /// and no `Capture` between. On the secure desktop one screen may have followed another.
    #[cfg(any(feature = "dev", feature = "inject"))]
    CaptureAgain { number: u64 },
}

/// What the owner did at the code window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeAnswer {
    /// Matches.
    Matches,
    /// Doesn't match.
    Mismatch,
    /// Its close box.
    Closed,
}

/// An order for a session's video thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoOrder {
    /// Make the next picture a key frame.
    ForceKey,
    /// Give the encoder this bitrate, in bits per second.
    SetBitrate(u32),
    /// Stage 3, step 2, Part H (reading 16): make `fps` pictures a second at this bitrate: an away
    /// mode's rate.
    Rate { fps: u32, bitrate: u32 },
    /// The page went to the background: stop making pictures.
    Pause,
    /// The page came back: pictures again, starting with a key frame.
    Resume,
    /// The PC was locked (true) or unlocked (false).
    Locked(bool),
}

/// What the executor is to do. Actions about a session carry its number.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Start the video thread: it prepares the picture and the encoder, says Ready, and
    /// waits for Begin. `locked`: the PC is locked now.
    StartVideo { number: u64, locked: bool },
    /// The link is up: the pictures begin, with the profile the page picked.
    BeginVideo { number: u64, profile: Profile },
    /// An order for the video thread.
    Video { number: u64, order: VideoOrder },
    /// The input thread stands on `to`: the video thread's capture moves there too. The result comes
    /// back as `CaptureMoved` with the same `n`. Ok for a desktop it shows already.
    #[cfg(any(feature = "dev", feature = "inject"))]
    MoveCapture { number: u64, n: u64, to: Desk },
    /// Stop the video thread.
    StopVideo { number: u64 },
    /// Start the link. It makes the offer. `outside`, stage 3: the outside address the forwarded
    /// socket is offered under; None: today's link, the home socket only, home addresses only.
    StartLink { number: u64, outside: Option<Ipv4Addr> },
    /// Stage 3: ask the app's own site for the PC's outside address, for session `number`. Only for
    /// a form 2 start with away on, after the acceptance rules and the day's count. The answer comes
    /// back as `Outside`, and only then does the link start.
    AskOutside { number: u64 },
    /// Hand the phone's answer to the link.
    ApplyAnswer { number: u64, sdp: String },
    /// Send a message on `ctl`.
    SendCtl { number: u64, message: HelperMessage },
    /// Close the link. A link that was up tells the peer.
    CloseLink { number: u64 },
    /// Seal the message with `K_down` and publish it on `d`. The result comes back as
    /// `Published`, or as `TooLarge` if sealing refused it.
    Publish { number: u64, message: Down },
    /// Save the newest accepted `t` (screen-state.json).
    SaveNewestT(Option<u64>),
    /// Save the mark of the first press: the stop keys were heard on the secure desktop
    /// (screen-state.json). The result comes back as `StopHeardSaved`.
    #[cfg(any(feature = "dev", feature = "inject"))]
    SaveStopHeard,
    /// Save the day's counts (screen-counts.json).
    SaveCounts(Counts),
    /// Show this in the tray. Only when it changed.
    Tray(TrayView),
    /// Show the notice "Your phone started watching this screen".
    Notify,
    /// Keep the PC and the display awake, or let them sleep again.
    KeepAwake(bool),
    /// Write a line to the log. Never content: no keys, bodies, descriptions or addresses.
    Log(LogLine),
    /// End the helper. Comes last, after Quit's `bye` and close.
    Exit,
    /// Publish grant number `g` as the newest asked for (the kill switch's `granted`), before
    /// the ask's checks. A stop from then on shuts that grant's gate before it opens.
    PublishGrant(u64),
    /// Raise the kill switch's `stopped` mark to the newest grant, now: `lock_pc`, before the
    /// grant ends and the PC locks. The stops heard at the PC raise it before the session hears them.
    RaiseStop,
    /// An order for the input thread.
    Input { number: u64, order: InputOrder },
    /// An order for the stop threads, which own the stop hotkey: `HotkeyOrder::is_for` says which.
    Hotkey(HotkeyOrder),
    /// Open `inp` on the session's link for grant `g`, by the link's own offer-free means. The
    /// result comes back as `InpAdded`.
    AddInp { number: u64, g: u64 },
    /// Close grant `g`'s `inp`, if it is still open.
    CloseInp { number: u64, g: u64 },
    /// Show the notice at a grant: its words, for each build, are the tray's.
    NotifyControl,
    /// Lock Windows for `lock_pc`, after grant `g` ended. Logged as `lock_pc` with whether it worked.
    LockPc { number: u64, g: u64 },
    /// Keep the unbonded pairing's record: when it was first seen, its starts and tries, and
    /// whether it is dead.
    KeepRecord(Record),
    /// Open code window `window` for session `number`'s bond. The result comes back as
    /// `CodeShown`, then the owner's answer as `CodeAnswer`, each with the window's number.
    ShowCode { number: u64, window: u64, code: Code, again: bool },
    /// Close the code window if it is up.
    CloseCode,
    /// Write the bond file. The result comes back as `BondWritten`.
    WriteBond(Made),
    /// The bond file is written: from now on only keys from its secret open a `start`, and the
    /// helper listens on its new up channel and publishes on its new down channel.
    Bonded(Made),
    /// Show a tray notice of the bond's.
    BondNotice(bond::Notice),
    /// The pairing is dead: its keys are wiped, and no `start` opens until a new pairing.
    PairingDead,
    /// A bond message that didn't fit was dropped: count it in `ctl_unread`.
    CtlUnread { number: u64 },
    /// Allow control's tick changed, `by` the word for `allow_control`: keep it, then log
    /// `allow_control` with whether it was saved.
    Allow { on: bool, by: &'static str },
    /// Stage 3, step 2: read the code file for session `number`'s code, at this try. The answer comes
    /// back as `CodeRead`.
    ReadCode { number: u64, sent: SentCode },
    /// Stage 3, step 2: write and flush the away file with this, then say `AwaySaved`.
    SaveAway(away::Record),
    /// Stage 3, step 2: delete the code file.
    ForgetCode,
    /// Stage 3, step 2: the code was right, or the pass good: session `number`'s link sends the
    /// picture on its away path from now on (`ToLink::CodeOk`).
    CodeOk { number: u64 },
    /// Stage 3, step 2, Part H (reading 16): session `number`'s link keeps to this away mode's cap
    /// and looks for room up to it (`ToLink::Mode`).
    Mode { number: u64, mode: AwayMode },
    /// Stage 3, step 2: show the notice "Your phone started watching this screen from outside your
    /// home.", after the right code only.
    NotifyAway,
    /// Stage 3, step 2, Part G: show the notice "A wrong away code was tried.", after a wrong code's
    /// save, unless that code reached a limit (the limit's notice says it).
    NotifyAwayWrong,
    /// Stage 3, step 2: the switch is unticked now, by this.
    AwayOff(away::By),
    /// Stage 3, step 2, Part F: control's word that grant `g` of session `number` needs the mark of
    /// the lock owed. The session hands it to the rules of away, so it never reaches the executor.
    OweLock { number: u64, g: u64 },
    /// Stage 3, step 2, Part F: pay the lock owed, `why` the word for `lock_again`: tell the face
    /// `lock` once grant `g`'s release is counted, or 1 s on (`LockWait`; None: at once), and read the
    /// lock 2 s after. The read comes back as `LockAgainRead`.
    LockAgain { why: &'static str, g: Option<u64> },
}

/// The helper's sessions, one at a time.
pub struct Session {
    config: SessionConfig,
    /// A pairing is loaded, so starts can come.
    paired: bool,
    /// The PC is locked.
    locked: bool,
    /// Windows' own lock picture is up (`Scene::lock_picture`), as the reader said last.
    lock_picture: bool,
    remembered: Remembered,
    budget: Budget,
    /// The newest session's number. 0 before the first.
    number: u64,
    phase: Phase,
    /// Why the last session failed, for the tray, until a session links or the pairing changes.
    problem: Option<&'static str>,
    /// What the tray shows.
    tray: TrayView,
    /// The newest session's video thread was started and not stopped.
    video_on: bool,
    /// The PC is being kept awake.
    awake: bool,
    /// Control, in a build that can do it. None: stage 1's session, which never speaks it.
    control: Option<Control>,
    /// The bond's rules are on: a build that speaks control. Each pairing then has a bond.
    bonds: bool,
    /// The bond of the pairing the helper holds. None without a pairing, or without the rules.
    bond: Option<Bond>,
    /// The last code window's number of the bonds gone before: a new bond's go on from it.
    windows: u64,
    /// When the bond next needs a tick, as it said after the last event.
    bond_due: Option<Instant>,
    /// The newest session's two fingerprints, from its link, for `bond_ask`.
    prints: Option<Prints>,
    /// Stage 3: the newest session's path, as its link last said it. Once forwarded, it stays.
    path: Option<Door>,
    /// The path the page was last told on `ctl`.
    path_told: Option<Door>,
    /// Stage 3: the rules of away, the switch Allow away from home among them, from the away file as
    /// the core last read or wrote it (`set_away`). Off until told.
    away: Away,
    /// Stage 3, step 2, Part I: the clocks of "Still there?" and the pass the rules run on, kept
    /// when they start again from the file. The design's, unless the development build's
    /// `still soon` made them short.
    away_timing: away::Timing,
    /// Stage 3, step 2, Part G: when the rules of away next need the clock, as they said after the
    /// last event (`Away::next_due`): the end time, the 2 minutes, "Still there?" and the pass's
    /// 90 s, also with no session running.
    away_due: Option<Instant>,
    /// Stage 3, step 2 (rule 5): what the newest session may have of the PC.
    gate: Gate,
    /// Stage 3, step 2: why the last session's forwarded socket was not made, for the tray. None
    /// when it was, or when no session asked for one.
    forward_problem: Option<ForwardWhy>,
    /// Stage 3, step 2, Part F: a lock owed is out (`LockAgain`), its read still to come: no other
    /// is asked for outside a chain's end until it comes.
    lock_out: bool,
    /// The word of the last lock owed whose read found the PC not locked, for its next try.
    unpaid: Option<&'static str>,
    /// What the gate lets through, so which rows of the change of desktop apply.
    #[cfg(any(feature = "dev", feature = "inject"))]
    reach: Reach,
    /// The desktop in force: the one both threads stand on, or Unreachable when one can't.
    #[cfg(any(feature = "dev", feature = "inject"))]
    desk: Desk,
    /// The desktop as last read.
    #[cfg(any(feature = "dev", feature = "inject"))]
    read: Desk,
    /// The move under way, and the number of the newest.
    #[cfg(any(feature = "dev", feature = "inject"))]
    moving: Option<Moving>,
    #[cfg(any(feature = "dev", feature = "inject"))]
    moves: u64,
    /// When a move that failed is tried again.
    #[cfg(any(feature = "dev", feature = "inject"))]
    again_at: Option<Instant>,
    /// What the log last heard of each thread's move, the input thread's first: a try that ends the
    /// same way isn't written again.
    #[cfg(any(feature = "dev", feature = "inject"))]
    move_said: [Option<Result<(), MoveFault>>; 2],
}

/// A move of the two threads to another desktop. The gate is shut from its start, and nothing that
/// waits on the desktop is said before its end.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Clone, Copy, Debug)]
struct Moving {
    n: u64,
    to: Desk,
    stage: Stage,
    /// When the thread it waits for is late.
    by: Instant,
}

/// Which thread a move waits for. The input thread goes first.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Input,
    /// This session's capture.
    Capture(u64),
}

/// Why a thread isn't on the new desktop.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MoveFault {
    /// Windows' number.
    Windows(u32),
    /// No word from it in `MOVE_WAIT`.
    Late,
}

/// Stage 3, step 2, rule 5: what a session may have of the PC, by the way its link went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gate {
    /// A home session: its video from its start, as today, or from the moment its path read home.
    Home,
    /// A forwarded socket was offered and the path is not read yet: no video, nothing of the PC.
    Unread,
    /// The path read direct: the session waits for its code or its pass. No video, nothing of the PC.
    Code,
    /// The right code or a good pass: the video, and all as in a home session.
    Open,
}

enum Phase {
    Idle,
    Offered(Offered),
    /// Paused is Live with `paused_since` set (R33).
    Live(Live),
    /// The picture failed before `ctl` opened: the link is up, and a `bye` waits for `ctl`.
    Ending(Ending),
}

/// A start was accepted. The video and the link are being made; then the offer goes out and
/// the answer comes back.
struct Offered {
    sid: Sid,
    /// When the start was accepted: the prepare wait counts from here.
    accepted: Instant,
    /// The video's size and HDR, once it is ready.
    ready: Option<(u32, u32, bool)>,
    /// The link's offer, until it is handed to the publisher.
    offer: Option<String>,
    /// When the offer was handed to the publisher. From then on an answer is waited for.
    sent: Option<Instant>,
    /// When ntfy took the offer, if that came before the answer: the connect wait counts
    /// from here, else from `sent` (R3).
    published: Option<Instant>,
    /// The answer was accepted: no other is.
    answered: bool,
    /// The picture failed after the offer went out: the page hears this once linked.
    bye: Option<ByeReason>,
    /// The start was opened under the QR key: the bond's own session, with no video thread.
    qr: bool,
    /// The start's form: a form 2 start gets a form 2 offer.
    form: Form,
    /// A form 2 start with away on: its offer says `"away":true`.
    away: bool,
    /// The outside address was asked for and hasn't answered: the link and the video wait for it.
    asking: bool,
    /// Stage 3, step 2: `ready` stands in for a video not started (rule 5), so the offer goes out
    /// once the link alone is ready. Cleared when a video says its size.
    placeholder: bool,
}

/// The link is up.
struct Live {
    /// The picture's size and HDR, for `hello`.
    size: (u32, u32, bool),
    /// What the capture shows.
    capture: Showing,
    /// The last `state` sent, with its `d`.
    shown: Option<(Showing, Option<Screen>)>,
    /// `ctl` is open, and `hello` went out on it.
    ctl_open: bool,
    /// The newest pointer shape. It waits for `ctl` (R8).
    shape: Option<Shape>,
    limiter: KeyframeLimiter,
    /// A key frame was asked for inside the limiter's gap: it is made when the gap ends (R18).
    key_pending: bool,
    steps: BitrateSteps,
    /// The newest estimate, in bits per second.
    estimate: u64,
    /// The encoder's bitrate as last asked for, or as the video reported it.
    target: u32,
    /// When a bitrate was last asked for.
    bitrate_at: Option<Instant>,
    meter: Meter,
    /// When the page said `pause`, until it says `resume`.
    paused_since: Option<Instant>,
    /// The session's id, for the bond's code.
    sid: Sid,
    /// An unbonded link: started under the QR key, for the bond only. No video, no picture,
    /// no pointer; Live for `stats`, `pong` and the pause limit only.
    qr: bool,
    /// Stage 3, step 2 (rule 5): the page may hear of the PC: its `ctl_state`, its `state`, the
    /// pointer, true `stats`. False before the code, and while a late video has not said its size.
    pc: bool,
    /// The video started after the link came up: its first `VideoReady` brings the size, the
    /// picture, and what the page hears of the PC.
    fresh: bool,
    /// The profile the link picked, for a video that begins after the link came up.
    profile: Profile,
    /// Stage 3, step 2, Part H (reading 16): the away mode, set at the code or the pass. None in a
    /// home session, and before the code.
    mode: Option<AwayMode>,
    /// Reading 17: the socket bytes already added to the away chain.
    data_counted: u64,
}

/// The picture failed before `ctl` opened.
struct Ending {
    /// What the `bye` says.
    reason: ByeReason,
    /// When the link is closed if `ctl` hasn't opened.
    by: Instant,
}

/// Works out each second of the stream from the session's counters, against the time that
/// really passed since the last.
struct Meter {
    /// The counters at the last measure, and when it was.
    last: Totals,
    at: Instant,
    /// When the next `stats` is due.
    next: Instant,
    /// What the stream sent in the last second measured, in bits per second.
    sent_bps: u64,
}

impl Meter {
    /// Measures from `now`, from zero: nothing is encoded or sent before the link is up.
    fn new(now: Instant) -> Meter {
        Meter { last: Totals::default(), at: now, next: now + STATS_EVERY, sent_bps: 0 }
    }

    /// The `stats` for the time since the last measure, per second: the video sent, the
    /// frames sent and the mean encode time. No counters: the same as the last ones.
    fn stats(&mut self, totals: Option<Totals>, estimate: u64, now: Instant) -> HelperMessage {
        let totals = totals.unwrap_or(self.last);
        let seconds = now.saturating_duration_since(self.at).as_secs_f64();
        let per_second = |count: u64| if seconds > 0.0 { count as f64 / seconds } else { 0.0 };
        let bytes = totals.video_bytes.saturating_sub(self.last.video_bytes);
        let sent = totals.frames_sent.saturating_sub(self.last.frames_sent);
        let encoded = totals.frames_encoded.saturating_sub(self.last.frames_encoded);
        let encode_us = totals.encode_us.saturating_sub(self.last.encode_us);
        let bps = per_second(bytes.saturating_mul(8));
        self.sent_bps = bps.round() as u64;
        self.last = totals;
        self.at = now;
        self.next = now + STATS_EVERY;
        HelperMessage::Stats {
            mbps: bps / 1_000_000.0,
            est: estimate,
            enc_ms: if encoded == 0 { 0.0 } else { encode_us as f64 / encoded as f64 / 1000.0 },
            fps: per_second(sent).round() as u32,
        }
    }
}

impl Live {
    /// Sends `state` when what the page should see changed: `locked` while the PC is locked,
    /// else what the capture shows, and with a live picture which of Windows' own screens it is
    /// (`screen`). Only once `ctl` is open.
    fn show_state(&mut self, number: u64, locked: bool, screen: Option<Screen>, out: &mut Vec<Action>) {
        // An unbonded link shows nothing, locked or not, and says so.
        let showing = if self.qr {
            Showing::Unbonded
        } else if locked {
            Showing::Locked
        } else {
            self.capture
        };
        let shown = (showing, screen.filter(|_| showing == Showing::Live));
        if self.ctl_open && self.pc && self.shown != Some(shown) {
            self.shown = Some(shown);
            out.push(ctl(number, shown.1.map_or(HelperMessage::State(showing), HelperMessage::LiveOn)));
        }
    }

    /// The encoder's target for an estimate: away, the mode's (reading 16); at home, today's.
    fn target_for(&self, estimate: u64) -> u32 {
        match self.mode {
            Some(mode) => away_target(estimate, mode),
            None => target_bitrate(estimate),
        }
    }

    /// Part H (reading 16): session `number` is now in `mode`, by `by`: the link's cap, the
    /// pictures and the target for the newest estimate, the page told, the line logged. The target
    /// goes at once with the rate, and the next step waits its second.
    fn set_mode(&mut self, number: u64, mode: AwayMode, by: &'static str, now: Instant, out: &mut Vec<Action>) {
        self.mode = Some(mode);
        let bitrate = self.target_for(self.estimate);
        self.target = bitrate;
        self.steps = BitrateSteps::new(bitrate);
        self.bitrate_at = Some(now);
        out.push(Action::Mode { number, mode });
        out.push(video(number, VideoOrder::Rate { fps: mode.fps(), bitrate }));
        if self.ctl_open {
            out.push(ctl(number, HelperMessage::Mode(mode)));
        }
        out.push(log("mode", vec![("session", number.into()), ("m", mode.word().into()), ("by", by.into())]));
    }

    /// Gives the encoder the target for the newest estimate, if that is worth it now: the
    /// stream sends enough for it to matter (R19), the target moved by 250 kb/s or more, and
    /// the last change was a second ago or more.
    fn step_bitrate(&mut self, number: u64, now: Instant, out: &mut Vec<Action>) {
        if self.bitrate_at.is_some_and(|at| now.saturating_duration_since(at) < BITRATE_EVERY) {
            return;
        }
        let next = self.target_for(self.estimate);
        if !worth_changing(self.meter.sent_bps, self.target, next) {
            return;
        }
        if let Some(bitrate) = self.steps.next(next, now) {
            self.target = bitrate;
            self.bitrate_at = Some(now);
            out.push(video(number, VideoOrder::SetBitrate(bitrate)));
        }
    }
}

impl Session {
    /// The helper's state at start-up: paired or not, locked or not, the remembered starts
    /// and the day's budget. The app shows `tray_view()` once at start; after that the
    /// actions say when it changes.
    pub fn new(config: SessionConfig, paired: bool, locked: bool, remembered: Remembered, budget: Budget) -> Session {
        let away = Away::new(away::Record::default(), (config.away_draw)());
        let mut session = Session {
            config,
            paired,
            locked,
            lock_picture: false,
            remembered,
            budget,
            number: 0,
            phase: Phase::Idle,
            problem: None,
            tray: TrayView { icon: Icon::Idle, status: String::new() },
            video_on: false,
            awake: false,
            control: None,
            bonds: false,
            bond: None,
            windows: 0,
            bond_due: None,
            prints: None,
            path: None,
            path_told: None,
            away,
            away_timing: away::Timing::REAL,
            away_due: None,
            gate: Gate::Home,
            forward_problem: None,
            lock_out: false,
            unpaid: None,
            #[cfg(any(feature = "dev", feature = "inject"))]
            reach: Reach::Normal,
            #[cfg(any(feature = "dev", feature = "inject"))]
            desk: Desk::Normal,
            #[cfg(any(feature = "dev", feature = "inject"))]
            read: Desk::Normal,
            #[cfg(any(feature = "dev", feature = "inject"))]
            moving: None,
            #[cfg(any(feature = "dev", feature = "inject"))]
            moves: 0,
            #[cfg(any(feature = "dev", feature = "inject"))]
            again_at: None,
            #[cfg(any(feature = "dev", feature = "inject"))]
            move_said: [None; 2],
        };
        session.tray = session.tray_view();
        session
    }

    /// The bond's rules, in a build that speaks control: the pairing held at start gets its bond,
    /// from what was kept of it. Called once, after `enable_control`, before any event.
    pub fn enable_bond(&mut self, setup: BondSetup, now: Now) -> Vec<Action> {
        let mut out = Vec::new();
        self.bonds = true;
        if self.paired {
            let mut said = Vec::new();
            self.bond = Some(Bond::new(setup, (self.config.random)(), now, &mut said));
            self.carry(said, now, &mut out);
        }
        self.bond_due = self.bond.as_ref().and_then(|bond| bond.next_deadline(now));
        self.show_tray(&mut out);
        out
    }

    /// Whether a `start` now would be one under the QR key: a pairing with a bond's rules and no
    /// bond yet. Such a session is the bond's own, and carries no picture.
    fn under_qr(&self) -> bool {
        self.bond.as_ref().is_some_and(|bond| !bond.bonded())
    }

    /// Gives the bond something to do, and carries out what it says.
    fn with_bond(&mut self, now: Now, out: &mut Vec<Action>, act: impl FnOnce(&mut Bond, &mut Vec<bond::Out>)) {
        let Some(bond) = self.bond.as_mut() else {
            return;
        };
        let mut said = Vec::new();
        act(bond, &mut said);
        self.carry(said, now, out);
    }

    /// Carries out the bond's orders, in the order given.
    fn carry(&mut self, said: Vec<bond::Out>, now: Now, out: &mut Vec<Action>) {
        for order in said {
            match order {
                bond::Out::Send { session, say } => {
                    let open = session == self.number && matches!(&self.phase, Phase::Live(live) if live.ctl_open);
                    if open {
                        out.push(ctl(session, HelperMessage::Bond(say)));
                    }
                }
                bond::Out::Log(line) => out.push(Action::Log(line)),
                bond::Out::Save(record) => out.push(Action::KeepRecord(record)),
                bond::Out::ShowCode { session, window, code, again } => out.push(Action::ShowCode { number: session, window, code, again }),
                bond::Out::CloseCode => out.push(Action::CloseCode),
                bond::Out::WriteBond(made) => out.push(Action::WriteBond(made)),
                bond::Out::Bonded(made) => {
                    // Nothing sealed under the QR key opens any more, and nothing under the bond
                    // exists yet: the seen list and the newest `t` go, as at a pairing change.
                    if let Some(control) = self.control.as_mut() {
                        control.bond_made();
                    }
                    self.remembered.forget();
                    out.push(Action::Bonded(made));
                    out.push(Action::SaveNewestT(None));
                }
                bond::Out::Tick => {
                    if let Some(control) = self.control.as_mut() {
                        control.bond_tick(out);
                    }
                }
                bond::Out::Notice(notice) => out.push(Action::BondNotice(notice)),
                bond::Out::Dead(_) => {
                    self.finish(Some(ByeReason::Expired), now, out);
                    out.push(Action::PairingDead);
                }
                bond::Out::End { session } => {
                    if session == self.number {
                        self.finish(Some(ByeReason::Stopped), now, out);
                    }
                }
                bond::Out::Unread => out.push(Action::CtlUnread { number: self.number }),
            }
        }
    }

    /// A build that can do control: `hello` says `"ctl":1`, `ctl_state` follows it, and the
    /// page's control messages are acted on. Called once, at start, before any event.
    pub fn enable_control(&mut self, setup: ControlSetup) {
        self.control = Some(Control::new(setup));
        self.tray = self.tray_view();
    }

    /// Development only, `pause old` and `pause new`: whether the page's `pause` ends the grant
    /// as helper 0.2.0 does, or holds it.
    #[cfg(feature = "dev")]
    pub fn pause_as_old(&mut self, old: bool) {
        if let Some(control) = self.control.as_mut() {
            control.pause_as_old(old);
        }
    }

    /// The split build: control is on the normal desktop only while a face has reported the red
    /// icon shown (`Control::need_face`). Called once, at start, after `enable_control`.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn need_face(&mut self) {
        if let Some(control) = self.control.as_mut() {
            control.need_face();
        }
    }

    /// The mark of the first press was read at start: the stop keys were heard on the secure desktop.
    /// Called once, at start.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn stop_keys_heard(&mut self) {
        if let Some(control) = self.control.as_mut() {
            control.stop_keys_heard();
        }
    }

    /// The reach the change of desktop applies under, for control too. The core sets full at
    /// start, as its input thread's; the development build's `reach normal|full` sets it again.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn set_reach(&mut self, reach: Reach) {
        self.reach = reach;
        if let Some(control) = self.control.as_mut() {
            control.set_reach(reach);
        }
    }

    /// Whether Windows' own lock picture is up, by the core's own read and the watcher
    /// (`NoteReader::lock_picture`). Said before each event.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn set_lock_picture(&mut self, up: bool) {
        self.lock_picture = up;
    }

    /// The desktop in force: the one both threads stand on. Unreachable when one of them can't, and
    /// the one before while a move is under way.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn desk(&self) -> Desk {
        self.desk
    }

    /// The input desktop reads as `to`. Under full the two threads move there, unless it is one that
    /// is never tried. Under normal nothing moves.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn desktop(&mut self, to: Desk, now: Now, out: &mut Vec<Action>) {
        if to == self.read {
            return;
        }
        self.read = to;
        // A `lock_open` under way is answered at this read: the PIN box, or another desktop.
        if let Some(control) = self.control.as_mut() {
            control.lock_desk(to, out);
        }
        self.move_said = [None; 2];
        if self.reach == Reach::Normal || to == Desk::Unreachable {
            self.stand(to, now, out);
        } else {
            self.begin_move(to, now, out);
        }
    }

    /// A move begins, in the design's order: the gate shuts and the input thread moves, with release
    /// all on the new desktop (one order, the first thing done), then the capture, and only once both
    /// stand there is anything said of the new desktop. A lock's grant ends at once.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn begin_move(&mut self, to: Desk, now: Now, out: &mut Vec<Action>) {
        self.moves += 1;
        self.again_at = None;
        self.moving = Some(Moving { n: self.moves, to, stage: Stage::Input, by: now.at + MOVE_WAIT });
        let Some(control) = self.control.as_mut() else {
            // No control, so no input thread to move: the picture alone.
            return self.move_capture(now, out);
        };
        out.push(Action::Input { number: self.number, order: InputOrder::Move { n: self.moves, to } });
        control.moves(to, now, out);
    }

    /// The input thread stands on the new desktop: the capture's turn, if a session has one.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn move_capture(&mut self, now: Now, out: &mut Vec<Action>) {
        let (number, video_on) = (self.number, self.video_on);
        let Some(moving) = self.moving.as_mut() else { return };
        let (n, to) = (moving.n, moving.to);
        if !video_on {
            return self.stand(to, now, out);
        }
        moving.stage = Stage::Capture(number);
        moving.by = now.at + MOVE_WAIT;
        out.push(Action::MoveCapture { number, n, to });
    }

    /// A thread's word on move `n`, or that it was late. Nothing for an older move, or from a thread
    /// the move doesn't wait for. `rebuilt` is the capture's word alone, for the line.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn move_done(&mut self, n: u64, stage: Stage, result: Result<(), MoveFault>, rebuilt: Option<bool>, now: Now, out: &mut Vec<Action>) {
        let Some(Moving { to, .. }) = self.moving.filter(|moving| moving.n == n && moving.stage == stage) else {
            return;
        };
        let (at, thread) = if stage == Stage::Input { (0, "input") } else { (1, "capture") };
        if self.move_said[at] != Some(result) {
            self.move_said[at] = Some(result);
            let mut fields = vec![("thread", thread.into()), ("to", to.word().into()), ("ok", result.is_ok().into())];
            match result {
                Ok(()) => {}
                Err(MoveFault::Windows(number)) => fields.push(("err", number.into())),
                Err(MoveFault::Late) => fields.push(("err", "late".into())),
            }
            fields.extend(rebuilt.map(|rebuilt| ("rebuilt", rebuilt.into())));
            out.push(log("desk_move", fields));
        }
        match (result, stage) {
            (Err(_), _) => {
                // As a desktop out of reach, until a later try works.
                self.stand(Desk::Unreachable, now, out);
                self.again_at = Some(now.at + MOVE_AGAIN);
            }
            (Ok(()), Stage::Input) => self.move_capture(now, out),
            (Ok(()), Stage::Capture(_)) => {
                if let Phase::Live(live) = &mut self.phase
                    && !live.qr
                    && live.size.0 > 0
                    && live.size.1 > 0
                {
                    live.capture = Showing::Live;
                }
                self.stand(to, now, out);
            }
        }
    }

    /// The clock for the moves: a thread that said nothing in time, and the next try after one that
    /// failed.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn move_tick(&mut self, now: Now, out: &mut Vec<Action>) {
        if let Some(moving) = self.moving
            && now.at >= moving.by
        {
            self.move_done(moving.n, moving.stage, Err(MoveFault::Late), None, now, out);
        } else if self.again_at.is_some_and(|at| now.at >= at) {
            match self.reach {
                Reach::Full => self.begin_move(self.read, now, out),
                // The test command took the reach back meanwhile: nothing moves under normal.
                Reach::Normal => self.stand(self.read, now, out),
            }
        }
    }

    /// A move that waits for a capture that is gone: the newest session's is asked, and with none
    /// the input thread's move is enough.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn move_follows(&mut self, now: Now, out: &mut Vec<Action>) {
        if let Some(Moving { stage: Stage::Capture(number), .. }) = self.moving
            && (number != self.number || !self.video_on)
        {
            self.move_capture(now, out);
        }
    }

    /// The desktop is in force from now on. Under normal, stage 2's own events: a prompt is the
    /// capture's Secure, the lock screen and the sign-in screen are a lock, the normal desktop is the
    /// unlock and the capture back. Under full, control's table (`Control::desktop`), and the page
    /// hears which screen it is before control comes on there; on the way to a desktop out of reach
    /// control goes first, then the page sees Locked. At a move back to the normal desktop the tray
    /// is told again, so a face says what it shows.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn stand(&mut self, to: Desk, now: Now, out: &mut Vec<Action>) {
        let from = mem::replace(&mut self.desk, to);
        self.moving = None;
        self.again_at = None;
        if self.reach == Reach::Normal {
            match to {
                _ if to == from => {}
                Desk::Prompt | Desk::Unreachable => self.capture(Showing::Secure, now, out),
                Desk::Lock | Desk::Signin => self.lock(true, now, out),
                Desk::Normal => {
                    self.lock(false, now, out);
                    self.capture(Showing::Live, now, out);
                }
            }
            return;
        }
        if to != Desk::Unreachable {
            self.show_state(out);
        }
        let scene = self.scene();
        if let Some(control) = self.control.as_mut() {
            control.desktop(to, scene, now, out);
        }
        if to == Desk::Unreachable {
            self.show_state(out);
        }
        if to == Desk::Normal && from != to {
            let view = self.tray_view();
            self.tray = view.clone();
            out.push(Action::Tray(view));
        }
    }

    /// The page's `state`, if it changed. Not while a move is under way: what the capture says then
    /// is the change's own doing. Locked always goes.
    fn show_state(&mut self, out: &mut Vec<Action>) {
        let (number, locked, screen, held) = (self.number, self.shows_locked(), self.screen(), self.is_moving());
        if let Phase::Live(live) = &mut self.phase
            && (locked || !held)
        {
            live.show_state(number, locked, screen, out);
        }
    }

    /// Which of Windows' own screens the picture shows, under full.
    fn screen(&self) -> Option<Screen> {
        #[cfg(any(feature = "dev", feature = "inject"))]
        if self.reach == Reach::Full {
            return self.desk.screen();
        }
        None
    }

    fn is_moving(&self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        return self.moving.is_some();
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        false
    }

    /// The PC is locked, or nobody is signed in: under full that is a screen of its own, read before
    /// the threads stand on it.
    fn pc_locked(&self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        if matches!(self.read, Desk::Lock | Desk::Signin) {
            return true;
        }
        self.locked
    }

    /// The page is to see Locked: the PC is locked, or (under full) the input thread can't reach
    /// the desktop.
    fn shows_locked(&self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        if self.reach == Reach::Full && self.desk == Desk::Unreachable {
            return true;
        }
        self.locked
    }

    /// A grant is live or being set up (`Control::granting`): the split build puts no question to
    /// its ask then.
    #[cfg(any(feature = "dev", feature = "inject"))]
    pub fn granting(&self) -> bool {
        self.control.as_ref().is_some_and(Control::granting)
    }

    /// Whether a sleep of the Timer has to wait: a session runs, an away chain lives between two, or a
    /// lock is owed.
    pub fn busy(&self) -> bool {
        !matches!(self.phase, Phase::Idle) || self.away.chain_bytes().is_some() || self.away.lock_due()
    }

    /// Whether the day's count has room for one more message at `now`.
    pub fn room(&self, now: u64) -> Result<(), Held> {
        self.budget.check(now)
    }

    /// What the PC should show about control. None in a session without it.
    pub fn control_view(&self) -> Option<ControlView> {
        self.control.as_ref().map(Control::view)
    }

    /// What control is to know of the session's link: only once it is Live and `ctl` is open.
    fn scene(&self) -> Option<Scene> {
        let Phase::Live(live) = &self.phase else {
            return None;
        };
        let (w, h, _) = live.size;
        // Before the code there is no scene: control knows nothing of the session (rule 5).
        (live.ctl_open && live.pc).then_some(Scene {
            number: self.number,
            w,
            h,
            locked: self.locked,
            lock_picture: self.lock_picture,
            capture: live.capture,
            paused: live.paused_since.is_some(),
            under_bond: !live.qr,
            away: self.gate == Gate::Open,
        })
    }

    /// Control's part of an event that isn't about the session's phases: the tick at the PC, a
    /// stop there, Windows' session going away, and the results of setting up.
    fn control_event(&mut self, event: Event, now: Now, out: &mut Vec<Action>) {
        let scene = self.scene();
        let Some(control) = self.control.as_mut() else {
            return;
        };
        // An untick or a stop at the PC: a `bond_kept` still to come ticks nothing. A press on the
        // secure desktop with nothing to stop is the first press alone, and unticks nothing.
        #[cfg(any(feature = "dev", feature = "inject"))]
        let stopped = matches!(event, Event::SecureStopKey) && control.granting();
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        let stopped = false;
        if (stopped || matches!(event, Event::AllowControl { on: false } | Event::StopControl(_)))
            && let Some(bond) = self.bond.as_mut()
        {
            bond.untick();
        }
        match event {
            Event::AllowControl { on } => control.allow(on, AllowBy::Tray, now, out),
            Event::StopControl(by) => control.stop(by, now, out),
            Event::SessionAway => control.locked(now, out),
            Event::SelfChecked { g, result } => control.self_checked(g, result, out),
            Event::HotkeyRegistered { g, desk, missing } => control.hotkey_registered(g, desk, missing, scene, now, out),
            Event::HotkeyRoom { g, desk } => control.hotkey_room(g, desk, scene, now, out),
            #[cfg(any(feature = "dev", feature = "inject"))]
            Event::FirstHeld { missing } => control.first_held(missing, now),
            #[cfg(any(feature = "dev", feature = "inject"))]
            Event::SecureStopKey => control.secure_stop(now, out),
            #[cfg(any(feature = "dev", feature = "inject"))]
            Event::StopHeardSaved { ok } => control.heard_saved(ok, out),
            #[cfg(any(feature = "dev", feature = "inject"))]
            Event::StopThreadEnded { desk } => control.stop_thread_ended(desk, now, out),
            Event::InpAdded { number, g, added } => {
                let from = out.len();
                control.inp_added(number, g, added, scene, now, out);
                // Step 6 of the grant's flow: the red icon and the notice, then `grant`. The tray
                // isn't told again at the end of `handle`.
                if let Some(at) = out[from..].iter().position(|action| matches!(action, Action::NotifyControl)) {
                    let view = self.tray_view();
                    self.tray = view.clone();
                    out.insert(from + at, Action::Tray(view));
                }
            }
            Event::InputEnded { g, why } => control.input_ended(g, why, now, out),
            #[cfg(any(feature = "dev", feature = "inject"))]
            Event::FaceShown { red } => control.face_shown(red, scene, now, out),
            #[cfg(any(feature = "dev", feature = "inject"))]
            Event::FaceGone { third } => control.face_gone(third, now, out),
            _ => {}
        }
    }

    /// Acts on one event, at `now`. Gives the actions in the order they are to be done.
    pub fn handle(&mut self, event: Event, now: Now) -> Vec<Action> {
        let mut out = Vec::new();
        let current = self.number;
        let void = pass_void(&event);
        match event {
            Event::Start { sid, t } => self.start(sid, t, Form::One, now, &mut out),
            Event::Start2 { sid, t } => self.start(sid, t, Form::Two, now, &mut out),
            Event::Outside { number, address } if number == current => self.outside(address, &mut out),
            Event::Forward { number, problem } if number == current => {
                self.forward_problem = problem;
                // No forwarded socket after all: a home session, its video now (rule 5).
                if problem.is_some() && self.gate == Gate::Unread {
                    self.home_video(&mut out);
                }
            }
            Event::Path { number, door } if number == current => self.path(door, now, &mut out),
            // The tick as told: the rules start from the away file the core gave (`set_away`), on.
            Event::Away { on: true } => {
                if !self.away.is_on() {
                    self.set_away(away::Record { on: true, ..self.away.record() });
                }
            }
            Event::Away { on: false } => self.untick(away::By::Menu, now, &mut out),
            Event::Untick { by } => self.untick(by, now, &mut out),
            Event::EndLock { on, by } => self.tell_away(away::Event::EndLock { on, by }, now, &mut out),
            Event::CodeRead { number, sent, kept } if number == current => {
                self.tell_away(away::Event::Code { session: number, sent, kept }, now, &mut out);
            }
            Event::AwaySaved { ok } => self.tell_away(away::Event::Saved { ok }, now, &mut out),
            Event::Answer { sid, t, sdp } => self.answer(sid, t, sdp, now, &mut out),
            Event::Published { number, outcome } => self.published(number, outcome, now, &mut out),
            Event::TooLarge { number } if number == current => {
                self.not_started(NoReason::Error, "offer_too_large", now, &mut out);
            }
            Event::VideoReady { number, width, height, hdr } if number == current => {
                self.video_ready((width, height, hdr), now, &mut out);
            }
            Event::VideoNoEncoder { number } if number == current => self.video_failed(NoReason::NoEncoder, now, &mut out),
            Event::VideoFailed { number } if number == current => self.video_failed(NoReason::Error, now, &mut out),
            Event::LinkCouldntStart { number } if number == current => {
                self.not_started(NoReason::Error, "link_couldnt_start", now, &mut out);
            }
            Event::Offer { number, sdp } if number == current => self.offer(sdp, now, &mut out),
            Event::Prints { number, prints } if number == current => self.prints = prints,
            Event::Connected { number, profile } if number == current => self.connected(profile, now, &mut out),
            Event::ChannelOpen { number, label } if number == current => self.channel_open(&label, now, &mut out),
            Event::Shape { number, shape } if number == current => self.shape(shape, &mut out),
            Event::Phone { number, message } if number == current => self.phone(message, now, &mut out),
            Event::KeyframeWanted { number } if number == current => self.keyframe_wanted(now, &mut out),
            Event::Estimate { number, bps } if number == current => self.estimate(bps, now, &mut out),
            Event::Bitrate { number, in_force, refused } if number == current => self.bitrate(in_force, refused, &mut out),
            Event::Capture { number, showing } if number == current => self.capture(showing, now, &mut out),
            Event::LinkClosed { number, reason } if number == current => self.link_closed(reason, now, &mut out),
            Event::Locked(locked) => self.lock(locked, now, &mut out),
            Event::PairingChanged { paired, bond, allow } => self.pairing_changed(paired, bond, allow, now, &mut out),
            Event::StopWatching => self.finish(Some(ByeReason::Stopped), now, &mut out),
            Event::Quit => self.quit(now, &mut out),
            Event::Tick { totals } => {
                #[cfg(any(feature = "dev", feature = "inject"))]
                let scene = self.scene();
                if let Some(control) = self.control.as_mut() {
                    control.tick(now, &mut out);
                    #[cfg(any(feature = "dev", feature = "inject"))]
                    control.lock_tick(scene, now, &mut out);
                }
                #[cfg(any(feature = "dev", feature = "inject"))]
                self.move_tick(now, &mut out);
                // The rules' clocks first: the 2 minutes for the code, the end time.
                self.tell_away(away::Event::Tick, now, &mut out);
                self.tick(totals, now, &mut out);
                self.with_bond(now, &mut out, |bond, said| bond.tick(now, said));
            }
            Event::CodeShown { window, hidden } => self.with_bond(now, &mut out, |bond, said| bond.code_shown(window, hidden, now, said)),
            Event::CodeAnswer { window, answer } => self.with_bond(now, &mut out, |bond, said| match answer {
                CodeAnswer::Matches => {
                    bond.matches(window, now, said);
                }
                CodeAnswer::Mismatch => {
                    bond.mismatch(window, now, said);
                }
                CodeAnswer::Closed => bond.closed(window, now, said),
            }),
            Event::BondWritten { ok } => self.with_bond(now, &mut out, |bond, said| bond.written(ok, now, said)),
            Event::LockChecked { number, g, asked, locked } => {
                if let Some(control) = self.control.as_mut() {
                    control.lock_checked(number, g, asked, locked, &mut out);
                }
            }
            Event::LockAgainRead { why, asked, locked, nobody } => self.lock_again_read(why, asked, locked, nobody, now, &mut out),
            Event::PayOwed => self.pay_owed(&mut out),
            Event::TimerAnswer(message) => {
                out.push(Action::Publish { number: 0, message });
                out.push(Action::SaveCounts(self.budget.charge(now.unix)));
            }
            // Part I: the development build's own three. Each goes the way of what it stands in for.
            #[cfg(feature = "dev")]
            Event::AwayEnd => self.tell_away(away::Event::Off { by: away::By::EndTime }, now, &mut out),
            #[cfg(feature = "dev")]
            Event::PassLate => self.away.pass_late(),
            #[cfg(feature = "dev")]
            Event::StillSoon => {
                self.away_timing = away::Timing::SOON;
                self.away.set_timing(away::Timing::SOON);
            }
            event @ (Event::AllowControl { .. }
            | Event::StopControl(_)
            | Event::SessionAway
            | Event::SelfChecked { .. }
            | Event::HotkeyRegistered { .. }
            | Event::HotkeyRoom { .. }
            | Event::InpAdded { .. }
            | Event::InputEnded { .. }) => self.control_event(event, now, &mut out),
            #[cfg(any(feature = "dev", feature = "inject"))]
            event @ (Event::FaceShown { .. }
            | Event::FaceGone { .. }
            | Event::FirstHeld { .. }
            | Event::SecureStopKey
            | Event::StopHeardSaved { .. }
            | Event::StopThreadEnded { .. }) => self.control_event(event, now, &mut out),
            #[cfg(any(feature = "dev", feature = "inject"))]
            Event::Desktop(to) => self.desktop(to, now, &mut out),
            #[cfg(any(feature = "dev", feature = "inject"))]
            Event::InputMoved { n, result } => self.move_done(n, Stage::Input, result.map_err(MoveFault::Windows), None, now, &mut out),
            #[cfg(any(feature = "dev", feature = "inject"))]
            Event::CaptureMoved { number, n, result, rebuilt } => {
                self.move_done(n, Stage::Capture(number), result.map_err(MoveFault::Windows), Some(rebuilt), now, &mut out);
            }
            #[cfg(any(feature = "dev", feature = "inject"))]
            Event::LockPressed { n, key, result } => {
                if let Some(control) = self.control.as_mut() {
                    control.lock_pressed(n, key, result, &mut out);
                }
            }
            #[cfg(any(feature = "dev", feature = "inject"))]
            Event::CaptureAgain { number } if number == current => {
                if let (Some(scene), Some(control)) = (self.scene(), self.control.as_mut()) {
                    control.capture_again(scene, now, &mut out);
                }
            }
            _ => {}
        }
        // The lock picture is gone, and no change of desktop above said it was the PIN box: a
        // `lock_open` under way is over at once, not only when its Space is due.
        if !self.lock_picture && let Some(control) = self.control.as_mut() {
            control.lock_dropped(&mut out);
        }
        // The rules of away hear an event at the PC that voids the pass after control did, so a
        // chain it ends pays its lock with every key let go (Part F).
        if let Some(void) = void {
            self.tell_away(away::Event::Void(void), now, &mut out);
        }
        // Part G: a grant given in the chain's session marks the chain as one with control, for the
        // last away session.
        if self.away.in_chain(self.number) && self.control_view().is_some_and(|view| view.since.is_some()) {
            self.tell_away(away::Event::Control { session: self.number }, now, &mut out);
        }
        #[cfg(any(feature = "dev", feature = "inject"))]
        self.move_follows(now, &mut out);
        self.bond_due = self.bond.as_ref().and_then(|bond| bond.next_deadline(now));
        let base = self.config.time_base;
        self.away_due = self.away.next_due(self.away_now(now)).map(|ms| base + Duration::from_millis(ms));
        self.show_tray(&mut out);
        out
    }

    /// When the session next needs a tick: the prepare or connect wait, the next `stats`,
    /// the pause limit, a held key frame, the end of a `bye`'s wait, the end of an ask's 2 s, the
    /// end of a move's wait or the next try of one, or a clock of the rules of away (Part G). None
    /// while idle and nothing waits.
    pub fn next_deadline(&self) -> Option<Instant> {
        let control = self.control.as_ref().and_then(Control::next_deadline);
        #[cfg(any(feature = "dev", feature = "inject"))]
        let moves = self.moving.map(|moving| moving.by).or(self.again_at);
        #[cfg(not(any(feature = "dev", feature = "inject")))]
        let moves = None;
        let phase = match &self.phase {
            Phase::Idle => None,
            Phase::Offered(offered) => Some(match offered.sent {
                None => offered.accepted + self.config.prepare_wait,
                Some(sent) => offered.published.unwrap_or(sent) + self.config.connect_wait,
            }),
            Phase::Live(live) => {
                let key = if live.key_pending { live.limiter.next_allowed() } else { None };
                let pause = live.paused_since.map(|since| since + self.config.pause_limit);
                [Some(live.meter.next), key, pause].into_iter().flatten().min()
            }
            Phase::Ending(ending) => Some(ending.by),
        };
        [phase, control, self.bond_due, moves, self.away_due].into_iter().flatten().min()
    }

    /// What the tray should show now.
    pub fn tray_view(&self) -> TrayView {
        let control = self.control_view();
        // Why control is off, said in place of "Ready" and "Someone is watching": started as
        // administrator, for the whole run; the stop hotkey taken, until the next grant or the
        // session's end.
        let off = control.and_then(|view| {
            if view.elevated {
                Some(ELEVATED_STATUS)
            } else {
                view.hotkey_taken.then_some(HOTKEY_TAKEN_STATUS)
            }
        });
        let (icon, status) = if !self.paired {
            (Icon::NotPaired, "Not paired")
        } else if let Some(dead) = self.bond.as_ref().and_then(Bond::dead) {
            (Icon::NotPaired, dead.status())
        } else if let Some(problem) = self.problem {
            (Icon::Error, problem)
        } else if let Phase::Live(live) = &self.phase
            && live.qr
        {
            // Nobody is watching: the link carries only the bond.
            (Icon::Idle, FINISHING_PAIRING)
        } else if matches!(self.gate, Gate::Unread | Gate::Code) {
            // Review finding 2 (rule 5): before the code nobody sees anything and nothing is told,
            // at the PC either: the tray is as before a session.
            (Icon::Idle, off.unwrap_or("Ready"))
        } else if let Phase::Live(live) = &self.phase {
            // A grant stands, suspended included, held while the page is paused too: a lock ends
            // it first.
            if let Some(since) = control.and_then(|view| view.since) {
                let status = in_control_since((self.config.local_time)(since));
                return TrayView { icon: Icon::Controlled, status };
            }
            if self.locked {
                (Icon::Paused, "PC locked")
            } else if live.paused_since.is_some() {
                (Icon::Paused, "Paused")
            } else {
                (Icon::Watching, off.unwrap_or("Someone is watching"))
            }
        } else {
            (Icon::Idle, off.unwrap_or("Ready"))
        };
        TrayView { icon, status: status.into() }
    }

    /// Stage 3: the switch is ticked. Unticked, every form 2 offer says `"away":false` and no outside
    /// address is asked for (rule 1).
    pub fn away_on(&self) -> bool {
        self.away.is_on()
    }

    /// Lock the PC after away control is ticked, as the rules of away have it now.
    pub fn end_lock(&self) -> bool {
        !self.away.record().no_lock
    }

    /// The away record as the rules have it now.
    pub fn away_record(&self) -> away::Record {
        self.away.record()
    }

    /// The page is to hear that the lock at the end is off: an away session after its right code or
    /// good pass, with the tick off. The page keeps nothing between two sessions, so each is told.
    fn says_no_end_lock(&self) -> bool {
        self.gate == Gate::Open && !self.end_lock()
    }

    /// Stage 3, step 2: the away file as the core read or wrote it, at its start, at a new pairing
    /// and when the tick stands: the rules start from it again. Nothing is ended and nothing said.
    pub fn set_away(&mut self, record: away::Record) {
        self.away = Away::new(record, (self.config.away_draw)());
        self.away.set_timing(self.away_timing);
    }

    /// The clock as the rules of away read it: ms since the time base, and unix seconds.
    fn away_now(&self, now: Now) -> away::Now {
        let ms = now.at.saturating_duration_since(self.config.time_base).as_millis();
        away::Now { ms: u64::try_from(ms).unwrap_or(u64::MAX), unix: now.unix }
    }

    /// Tells the rules of away, and carries out what they say, in their order.
    fn tell_away(&mut self, event: away::Event, now: Now, out: &mut Vec<Action>) {
        let said = self.away.on(event, self.away_now(now));
        let mut off = false;
        for order in said {
            match order {
                away::Action::Save(record) => out.push(Action::SaveAway(record)),
                away::Action::ForgetCode => out.push(Action::ForgetCode),
                away::Action::Answer { session, answer } => self.answer_away(session, answer, out),
                away::Action::Open { session, by } => self.open(session, by, now, out),
                away::Action::SendPass { session, pass } => {
                    if self.on_ctl(session) {
                        out.push(ctl(session, HelperMessage::Pass(pass)));
                    }
                }
                away::Action::End { session, bye } => {
                    if session == self.number {
                        let bye = match bye {
                            away::Bye::Idle => ByeReason::Idle,
                            away::Bye::AwayOff => ByeReason::AwayOff,
                            away::Bye::Unsaved => ByeReason::Error,
                        };
                        self.finish(Some(bye), now, out);
                    }
                }
                away::Action::ChainEnded(end) => self.chain_ended(end, now, out),
                away::Action::Off(by) => {
                    off = true;
                    out.push(Action::AwayOff(by));
                }
                away::Action::LockOwed { g, owed } => {
                    let scene = self.scene();
                    if let Some(control) = self.control.as_mut() {
                        control.lock_owed(g, owed, scene, out);
                    }
                }
                away::Action::EndLockSet { on, by, saved } => {
                    out.push(log("end_lock", vec![("on", on.into()), ("by", by.into()), ("saved", saved.into())]));
                    // The page of an away session after its code hears the tick as it stands.
                    if self.gate == Gate::Open && self.on_ctl(self.number) {
                        out.push(ctl(self.number, HelperMessage::EndLock { on }));
                    }
                }
            }
        }
        // Review finding 1: whatever took the switch off, a session whose path is not read yet
        // goes too, so its forwarded socket is closed now (S1, rule 9).
        if off {
            self.end_unread(now, out);
        }
    }

    /// Review finding 1 (S1, rule 9): a session whose path is not read yet has its forwarded socket
    /// bound from its link's start, and the rules of away don't know it yet. Unticked, it ends as a
    /// waiting one does, with `bye` `away_off` if `ctl` is open, and its link closes.
    fn end_unread(&mut self, now: Now, out: &mut Vec<Action>) {
        if self.gate == Gate::Unread {
            self.finish(Some(ByeReason::AwayOff), now, out);
        }
    }

    /// Part G (reading 20, rule 9): the switch goes off `by`. A grant ends first, released, and an ask
    /// setting up is refused, as at Stop control, with Allow control left as it is; the stopped mark
    /// went up already (`raises_stop`). Then the rules of away end an away session, waiting or
    /// opened, with `bye` `away_off`, and one whose path is not read yet (review finding 1). A home
    /// session keeps its picture.
    fn untick(&mut self, by: away::By, now: Now, out: &mut Vec<Action>) {
        if let Some(control) = self.control.as_mut() {
            control.away_off(now, out);
        }
        self.tell_away(away::Event::Off { by }, now, out);
        // Also when the rules were off already and said nothing.
        self.end_unread(now, out);
    }

    /// Part G: the last away session, as the away file keeps it, for the tray's second line.
    pub fn away_last(&self) -> away::Last {
        self.away.record().last
    }

    /// Stage 3, step 2, Part F: the lock owed is due now, the mark standing and no chain living.
    pub fn lock_due(&self) -> bool {
        self.away.lock_due()
    }

    /// Reading 13: a chain ended. Part I: the log keeps it as one away session (design: when, how
    /// long, direct or relay, control or not; no address): its last session, the seconds it ran,
    /// the path's kind (an away chain runs only by the forwarded socket), control or not, its
    /// megabytes both ways and why it ended. With the mark standing, its lock is paid now: a grant
    /// that still stands is let go first (rule 13), and the executor waits for the newest grant's
    /// release before it tells the face.
    fn chain_ended(&mut self, end: away::ChainEnd, now: Now, out: &mut Vec<Action>) {
        // The megabytes with one decimal, rounded half up, from whole bytes.
        let tenths = end.bytes.saturating_add(50_000) / 100_000;
        out.push(log(
            "away_session",
            vec![
                ("session", end.session.into()),
                ("s", end.ran_s.into()),
                ("kind", path_of(Door::Forwarded).word().into()),
                ("ctl", end.ctl.into()),
                ("mb", (tenths as f64 / 10.0).into()),
                ("why", end.why.word().into()),
            ],
        ));
        if !self.away.record().owed {
            return;
        }
        let g = self.control.as_mut().map(|control| {
            control.end_for_lock(now, out);
            control.newest_grant()
        });
        self.lock_out = true;
        out.push(Action::LockAgain { why: end.why.word(), g });
    }

    /// Reading 13: the lock owed outside a chain's end, at the core's start, when a face starts and
    /// at the orderly end: paid if the mark stands, no chain lives and none is out. Its word is the
    /// last one that didn't lock, or `start` for a mark found in the file.
    fn pay_owed(&mut self, out: &mut Vec<Action>) {
        if self.lock_out || !self.away.lock_due() {
            return;
        }
        self.lock_out = true;
        out.push(Action::LockAgain { why: self.unpaid.unwrap_or("start"), g: None });
    }

    /// The core's read 2 s after the lock owed told the face `lock`: logged as `lock_again`. Locked,
    /// or nobody signed in: the mark is cleared. Else it stays, for the next face and the next start.
    fn lock_again_read(&mut self, why: &'static str, asked: bool, locked: bool, nobody: bool, now: Now, out: &mut Vec<Action>) {
        self.lock_out = false;
        out.push(log("lock_again", vec![("why", why.into()), ("asked", asked.into()), ("locked", locked.into())]));
        if locked || nobody {
            self.unpaid = None;
            self.tell_away(away::Event::LockPaid, now, out);
        } else {
            self.unpaid = Some(why);
        }
    }

    /// Session `number` is the running one and its `ctl` is open.
    fn on_ctl(&self, number: u64) -> bool {
        number == self.number && matches!(&self.phase, Phase::Live(live) if live.ctl_open)
    }

    /// The answer to a code or a pass, and its line: no code, no pass, only what was counted.
    fn answer_away(&mut self, session: u64, answer: away::Answer, out: &mut Vec<Action>) {
        let record = self.away.record();
        let counts = |ok: bool, saved: bool| {
            vec![
                ("session", session.into()),
                ("ok", ok.into()),
                ("row", record.row.into()),
                ("all", record.all.into()),
                ("saved", saved.into()),
            ]
        };
        out.push(match answer {
            away::Answer::Wrong(away::Tried::Code) => log("away_code", counts(false, true)),
            away::Answer::Wrong(away::Tried::Pass(why)) => {
                log("pass", vec![("session", session.into()), ("ok", false.into()), ("why", why.word().into())])
            }
            away::Answer::Right { wrong, .. } => log("away_code", counts(true, wrong > 0)),
        });
        if self.on_ctl(session) {
            out.push(ctl(session, HelperMessage::Code(answer)));
        }
        // Part G: a wrong code shows a notice at the PC. One that reached a limit has unticked the
        // switch already, and the limit's notice says it.
        if answer == away::Answer::Wrong(away::Tried::Code) && self.away.is_on() {
            out.push(Action::NotifyAwayWrong);
        }
    }

    /// The right code or a good pass: the session gets its picture. The video starts, the link sends
    /// the picture on its away path, and the PC stays awake; the size's `hello`, `ctl_state` and
    /// `state` follow the video's first `VideoReady`. After a pass the page hears a right answer
    /// first, so it keeps the next pass, and no notice shows: that is the right code's only.
    /// Part H (reading 16): every away session starts in Saver, its estimate at the away start.
    fn open(&mut self, session: u64, by: away::Opened, now: Now, out: &mut Vec<Action>) {
        if session != self.number || self.gate != Gate::Code {
            return;
        }
        let Phase::Live(live) = &mut self.phase else {
            return;
        };
        live.fresh = true;
        let profile = live.profile;
        self.gate = Gate::Open;
        if by == away::Opened::Pass {
            let record = self.away.record();
            if self.on_ctl(session) {
                out.push(ctl(session, HelperMessage::Code(away::Answer::Right { wrong: record.row, last: record.last })));
            }
            out.push(log("pass", vec![("session", session.into()), ("ok", true.into())]));
        }
        self.video_on = true;
        out.push(Action::StartVideo { number: session, locked: self.locked });
        out.push(Action::CodeOk { number: session });
        if let Phase::Live(live) = &mut self.phase {
            live.estimate = AWAY_START_ESTIMATE;
            live.set_mode(session, AwayMode::Saver, "start", now.at, out);
        }
        out.push(Action::BeginVideo { number: session, profile });
        self.keep_awake(true, out);
        if by == away::Opened::Code {
            out.push(Action::NotifyAway);
        }
    }

    /// A session that had a forwarded socket is a home one after all: its path read home, or its
    /// forwarded socket couldn't be made. Its video starts now, and all is as today.
    fn home_video(&mut self, out: &mut Vec<Action>) {
        let number = self.number;
        self.gate = Gate::Home;
        self.video_on = true;
        out.push(Action::StartVideo { number, locked: self.locked });
        let begin = match &mut self.phase {
            Phase::Offered(offered) => {
                // An offer not yet out waits for the video, as today's does.
                if offered.sent.is_none() {
                    offered.ready = None;
                    offered.placeholder = false;
                }
                None
            }
            Phase::Live(live) => {
                live.fresh = true;
                Some(live.profile)
            }
            Phase::Idle | Phase::Ending(_) => None,
        };
        if let Some(profile) = begin {
            out.push(Action::BeginVideo { number, profile });
            self.keep_awake(true, out);
            out.push(Action::Notify);
        }
    }

    /// The path read direct (rule 4): the rules hear the session waits for its code, which unticked
    /// ends it. A session with a picture loses it, and its grant: `hello` says 0 by 0. Then the path,
    /// and the code is asked.
    fn turned_away(&mut self, now: Now, out: &mut Vec<Action>) {
        let number = self.number;
        self.tell_away(away::Event::Began { session: number }, now, out);
        if self.number != number || matches!(self.phase, Phase::Idle) {
            return;
        }
        self.gate = Gate::Code;
        self.control_link_gone(false, now, out);
        self.stop_video(out);
        self.keep_awake(false, out);
        let control = self.control.is_some();
        if let Phase::Live(live) = &mut self.phase {
            let pictured = live.pc;
            live.pc = false;
            live.fresh = false;
            live.shown = None;
            live.key_pending = false;
            live.size = (0, 0, false);
            if live.ctl_open && pictured {
                out.push(ctl(number, hello(&self.config, control, (0, 0, false))));
            }
        }
        self.tell_path(out);
        self.ask_code(out);
    }

    /// `state` `code`, once `ctl` is open, for a session that waits for its code.
    fn ask_code(&mut self, out: &mut Vec<Action>) {
        if self.gate == Gate::Code && self.on_ctl(self.number) {
            out.push(ctl(self.number, HelperMessage::State(Showing::Code)));
            out.push(log("code_ask", vec![("session", self.number.into())]));
        }
    }

    /// Stage 3, step 2: why the last session's forwarded socket was not made, for the tray.
    pub fn forward_problem(&self) -> Option<ForwardWhy> {
        self.forward_problem
    }

    /// Stage 3: the outside address answered, or failed. Only the ask the running session made
    /// counts, once. The link starts now, with the forwarded socket if there is an address to offer
    /// it under, and then the video, which sends on that link.
    fn outside(&mut self, address: Option<Ipv4Addr>, out: &mut Vec<Action>) {
        let Phase::Offered(offered) = &mut self.phase else {
            return;
        };
        if !offered.asking {
            return;
        }
        offered.asking = false;
        let qr = offered.qr;
        out.push(Action::StartLink { number: self.number, outside: address });
        if qr {
            return;
        }
        if address.is_some() {
            // Rule 5: with the forwarded socket offered, no video until the path is read. The offer
            // goes out once the link alone is ready.
            offered.ready = Some((0, 0, false));
            offered.placeholder = true;
            self.gate = Gate::Unread;
        } else {
            self.video_on = true;
            out.push(Action::StartVideo { number: self.number, locked: self.locked });
        }
    }

    /// Stage 3: the door the session's link goes by, as the link read it. Away sticks: once by the
    /// forwarded socket, a session never turns back into a home one. A new path is logged, and the
    /// page hears it once `ctl` is open. Home: the video of a session that had a forwarded socket
    /// starts now. Direct: the session waits for its code (rule 5), whatever its form (rule 4).
    fn path(&mut self, door: Door, now: Now, out: &mut Vec<Action>) {
        if matches!(self.phase, Phase::Idle) || self.path == Some(door) || self.path == Some(Door::Forwarded) {
            return;
        }
        self.path = Some(door);
        out.push(log("path", vec![("session", self.number.into()), ("kind", path_of(door).word().into())]));
        match door {
            Door::Home => {
                self.tell_path(out);
                self.tell_away(away::Event::Home { session: self.number }, now, out);
                if self.gate == Gate::Unread {
                    self.home_video(out);
                }
            }
            Door::Forwarded => self.turned_away(now, out),
        }
    }

    /// Tells the page the path, if `ctl` is open and it hasn't heard this one.
    fn tell_path(&mut self, out: &mut Vec<Action>) {
        let open = matches!(&self.phase, Phase::Live(live) if live.ctl_open);
        if let Some(door) = self.path
            && open
            && self.path_told != self.path
        {
            self.path_told = self.path;
            out.push(ctl(self.number, HelperMessage::Path(path_of(door))));
        }
    }

    /// A `start`: the acceptance rules, then the budget, then the newest start wins. A form 2 start
    /// with away on asks for the outside address in place of starting the link and the video.
    fn start(&mut self, sid: Sid, t: u64, form: Form, now: Now, out: &mut Vec<Action>) {
        if !self.paired {
            out.push(log("start_refused", vec![("why", "not_paired".into())]));
            return;
        }
        if let Err(refusal) = envelope::accept_start(sid, t, now.unix, &self.remembered) {
            out.push(log("start_refused", vec![("why", refusal_word(refusal).into())]));
            return;
        }
        // Pairing and the bond stay at home: a start under the QR key never gets form 2. It is
        // refused before the bond's rules count it, and isn't remembered.
        if form == Form::Two && self.under_qr() {
            out.push(log("start_refused", vec![("why", "form".into())]));
            return;
        }
        // The cap is checked before a running session is ended: a held start changes nothing
        // and isn't remembered.
        if let Err(held) = self.budget.check(now.unix) {
            out.push(log("start_held", vec![("why", held_word(held).into())]));
            return;
        }
        // Under the QR key, the bond's rules come next: at most 4 starts, none while a bond runs
        // (the running session stays), none once the pairing is dead.
        let qr = self.under_qr();
        if qr {
            let mut said = Vec::new();
            let answered = self.bond.as_mut().map(|bond| bond.start(now, &mut said));
            self.carry(said, now, out);
            if answered != Some(StartIs::Answered) {
                return;
            }
        }
        // The newest start wins.
        self.finish(Some(ByeReason::Replaced), now, out);
        self.remembered.remember(sid, t);
        out.push(Action::SaveNewestT(self.remembered.newest_t));
        self.number += 1;
        self.prints = None;
        self.path = None;
        self.path_told = None;
        self.forward_problem = None;
        // A session is a home one until a forwarded socket is offered for it (rule 5).
        self.gate = Gate::Home;
        // Read as the start is accepted, after the acceptance rules and the day's count (rule 6).
        let away = form == Form::Two && self.away_on();
        self.phase = Phase::Offered(Offered {
            sid,
            accepted: now.at,
            // An unbonded link has no video to wait for: its offer goes out when the link alone is
            // ready, and its `hello` says 0 x 0.
            ready: qr.then_some((0, 0, false)),
            offer: None,
            sent: None,
            published: None,
            answered: false,
            bye: None,
            qr,
            form,
            away,
            asking: away,
            placeholder: false,
        });
        // Away: the link and the video wait for the outside address (`outside`).
        if away {
            out.push(Action::AskOutside { number: self.number });
        }
        if !away {
            // No video thread for an unbonded link: no capture, no encoder, no pointer, nothing on `fast`.
            if !qr {
                self.video_on = true;
                out.push(Action::StartVideo { number: self.number, locked: self.locked });
            }
            out.push(Action::StartLink { number: self.number, outside: None });
        }
        out.push(log("start", vec![("session", self.number.into()), ("form", form.number().into())]));
    }

    /// An `answer`: only the first good one for the offer that went out.
    fn answer(&mut self, sid: Sid, t: u64, sdp: String, now: Now, out: &mut Vec<Action>) {
        let waiting = match &self.phase {
            Phase::Offered(offered) if offered.sent.is_some() && !offered.answered => Some(offered.sid),
            _ => None,
        };
        match envelope::accept_answer(sid, t, now.unix, waiting) {
            Ok(()) => {
                if let Phase::Offered(offered) = &mut self.phase {
                    offered.answered = true;
                }
                out.push(Action::ApplyAnswer { number: self.number, sdp });
            }
            Err(refusal) => out.push(log("answer_refused", vec![("why", refusal_word(refusal).into())])),
        }
    }

    /// The publisher's result. A 429 stops the budget whichever message met it; a failed
    /// offer ends its session, unless the answer already came.
    fn published(&mut self, number: u64, outcome: Result<(), PublishFailure>, now: Now, out: &mut Vec<Action>) {
        if let Err(failure) = outcome {
            if let PublishFailure::Limited(kind) = failure {
                out.push(Action::SaveCounts(self.budget.limited(kind, now.unix)));
            }
            out.push(log("publish_failed", failure_fields(number, failure)));
        }
        if number != self.number {
            return;
        }
        let Phase::Offered(offered) = &mut self.phase else {
            return;
        };
        if offered.sent.is_none() || offered.answered {
            return;
        }
        match outcome {
            Ok(()) => offered.published = Some(now.at),
            Err(_) => self.end(now, out),
        }
    }

    /// The session couldn't start: the link and the video go, the phone hears `no` if the
    /// budget allows, and the tray shows the problem.
    fn not_started(&mut self, reason: NoReason, why: &'static str, now: Now, out: &mut Vec<Action>) {
        let Phase::Offered(offered) = &self.phase else {
            return;
        };
        let sid = offered.sid;
        self.end(now, out);
        let said_no = self.budget.check(now.unix).is_ok();
        if said_no {
            out.push(Action::Publish { number: self.number, message: Down::No { sid, t: now.unix, reason } });
            out.push(Action::SaveCounts(self.budget.charge(now.unix)));
        }
        self.problem = Some(match reason {
            NoReason::NoEncoder => NO_ENCODER,
            NoReason::Error => COULDNT_START,
        });
        out.push(log("not_started", vec![("session", self.number.into()), ("why", why.into()), ("no", said_no.into())]));
    }

    /// The video can't go on. Before the offer went out, the phone hears `no`; after, `bye` /
    /// `error` as soon as `ctl` is open.
    fn video_failed(&mut self, reason: NoReason, now: Now, out: &mut Vec<Action>) {
        match &mut self.phase {
            Phase::Offered(offered) if offered.sent.is_none() => {
                let why = match reason {
                    NoReason::NoEncoder => "no_encoder",
                    NoReason::Error => "video_failed",
                };
                self.not_started(reason, why, now, out);
            }
            Phase::Offered(offered) => {
                offered.bye = Some(ByeReason::Error);
                self.stop_video(out);
                self.problem = Some(PICTURE_FAILED);
            }
            Phase::Live(live) if live.ctl_open => {
                self.problem = Some(PICTURE_FAILED);
                self.finish(Some(ByeReason::Error), now, out);
            }
            Phase::Live(_) => {
                self.phase = Phase::Ending(Ending { reason: ByeReason::Error, by: now.at + BYE_WAIT });
                self.stop_video(out);
                self.keep_awake(false, out);
                self.problem = Some(PICTURE_FAILED);
            }
            Phase::Idle | Phase::Ending(_) => {}
        }
    }

    /// The video is ready, or its size changed: a new `hello` if one went out (R6). With
    /// control on, a new epoch starts before it, and `control` on / `back` follows it.
    fn video_ready(&mut self, size: (u32, u32, bool), now: Now, out: &mut Vec<Action>) {
        let number = self.number;
        let (locked, screen) = (self.shows_locked(), self.screen());
        let no_end_lock = self.says_no_end_lock();
        // An unbonded link has no video: nothing it says counts. Nor does any before the code.
        match &mut self.phase {
            Phase::Offered(offered) if !offered.qr => {
                offered.ready = Some(size);
                offered.placeholder = false;
                self.try_offer(now, out);
            }
            // A video that began after the link came up: its first size brings the picture, and
            // what the page hears of the PC, as at `ctl`'s opening.
            Phase::Live(live) if live.fresh && self.video_on => {
                live.fresh = false;
                live.size = size;
                live.capture = if size.0 == 0 || size.1 == 0 { Showing::NoSignal } else { Showing::Live };
                live.pc = true;
                if live.ctl_open {
                    out.push(ctl(number, hello(&self.config, self.control.is_some(), size)));
                    if let Some(control) = self.control.as_mut() {
                        control.ctl_opened(number, out);
                    }
                    if no_end_lock {
                        out.push(ctl(number, HelperMessage::EndLock { on: false }));
                    }
                    live.show_state(number, locked, screen, out);
                    if let Some(shape) = &live.shape {
                        out.push(ctl(number, HelperMessage::Shape(shape.clone())));
                    }
                }
            }
            Phase::Live(live) if live.size != size && !live.qr && self.video_on => {
                live.size = size;
                if !live.ctl_open {
                    return;
                }
                let message = hello(&self.config, self.control.is_some(), size);
                match (self.scene(), self.control.as_mut()) {
                    (Some(scene), Some(control)) => control.resize(scene, message, now, out),
                    _ => out.push(ctl(number, message)),
                }
            }
            Phase::Offered(_) | Phase::Live(_) | Phase::Idle | Phase::Ending(_) => {}
        }
    }

    /// The link's offer.
    fn offer(&mut self, sdp: String, now: Now, out: &mut Vec<Action>) {
        if let Phase::Offered(offered) = &mut self.phase
            && offered.sent.is_none()
            && offered.offer.is_none()
        {
            offered.offer = Some(sdp);
            self.try_offer(now, out);
        }
    }

    /// Once the video is ready and the link has its offer, the offer goes out (R4), if the
    /// budget still allows; else the session ends without a word, as at the cap.
    fn try_offer(&mut self, now: Now, out: &mut Vec<Action>) {
        let Phase::Offered(offered) = &mut self.phase else {
            return;
        };
        if offered.sent.is_some() || offered.ready.is_none() || offered.offer.is_none() {
            return;
        }
        if let Err(held) = self.budget.check(now.unix) {
            out.push(log("offer_held", vec![("session", self.number.into()), ("why", held_word(held).into())]));
            self.end(now, out);
            return;
        }
        let sdp = offered.offer.take().unwrap_or_default();
        offered.sent = Some(now.at);
        // A form 2 start gets a form 2 offer; a form 1 start today's, byte for byte.
        let away = (offered.form == Form::Two).then_some(offered.away);
        let message = Down::Offer { sid: offered.sid, t: now.unix, sdp, away };
        out.push(Action::Publish { number: self.number, message });
        out.push(Action::SaveCounts(self.budget.charge(now.unix)));
    }

    /// The link is up: Live, the pictures begin, and the PC stays awake. If the picture
    /// failed after the offer went out, only its `bye` waits, for `ctl`.
    fn connected(&mut self, profile: Profile, now: Now, out: &mut Vec<Action>) {
        let Phase::Offered(offered) = &self.phase else {
            return;
        };
        out.push(log("connected", vec![("session", self.number.into()), ("profile", profile_word(profile).into())]));
        if let Some(reason) = offered.bye {
            self.phase = Phase::Ending(Ending { reason, by: now.at + BYE_WAIT });
            return;
        }
        // The offer went out only once the video was ready, so the size is known. An unbonded
        // link's is 0 x 0, and so is that of a session with no video before its path or its code
        // (rule 5). A video started late says its size later (`fresh`).
        let waits = matches!(self.gate, Gate::Unread | Gate::Code);
        let fresh = self.gate == Gate::Home && offered.placeholder;
        let size = if waits || fresh { (0, 0, false) } else { offered.ready.unwrap_or((0, 0, false)) };
        let (sid, qr) = (offered.sid, offered.qr);
        let target = target_bitrate(START_ESTIMATE);
        let capture = if qr {
            Showing::Unbonded
        } else if size.0 == 0 || size.1 == 0 {
            Showing::NoSignal
        } else {
            Showing::Live
        };
        self.phase = Phase::Live(Live {
            size,
            capture,
            shown: None,
            ctl_open: false,
            shape: None,
            limiter: KeyframeLimiter::default(),
            key_pending: false,
            steps: BitrateSteps::new(target),
            estimate: START_ESTIMATE,
            target,
            bitrate_at: None,
            meter: Meter::new(now.at),
            paused_since: None,
            sid,
            qr,
            pc: !waits && !fresh,
            fresh,
            profile,
            mode: None,
            data_counted: 0,
        });
        // An unbonded link is Live for `stats`, `pong` and the pause limit only: no pictures, no
        // keep-awake, no notice. Nobody is watching. Before its path or its code, nor is anybody.
        if !qr && !waits {
            out.push(Action::BeginVideo { number: self.number, profile });
            self.keep_awake(true, out);
            out.push(Action::Notify);
        }
        self.problem = None;
    }

    /// `ctl` opened: `hello`, then `ctl_state` in a build that speaks control, then `state`,
    /// then the newest shape; or the waiting `bye`.
    fn channel_open(&mut self, label: &str, now: Now, out: &mut Vec<Action>) {
        if label != "ctl" {
            return;
        }
        let (number, locked, screen) = (self.number, self.shows_locked(), self.screen());
        let no_end_lock = self.says_no_end_lock();
        match &mut self.phase {
            Phase::Live(live) if !live.ctl_open => {
                live.ctl_open = true;
                out.push(ctl(number, hello(&self.config, self.control.is_some(), live.size)));
                // Before the code, or before a late video's size, nothing of the PC (rule 5).
                if live.pc {
                    if let Some(control) = self.control.as_mut() {
                        control.ctl_opened(number, out);
                    }
                    if no_end_lock {
                        out.push(ctl(number, HelperMessage::EndLock { on: false }));
                    }
                    live.show_state(number, locked, screen, out);
                    if let Some(shape) = &live.shape {
                        out.push(ctl(number, HelperMessage::Shape(shape.clone())));
                    }
                }
            }
            Phase::Ending(ending) => {
                let reason = ending.reason;
                out.push(ctl(number, HelperMessage::Bye(reason)));
                self.finish(Some(reason), now, out);
            }
            Phase::Live(_) | Phase::Idle | Phase::Offered(_) => {}
        }
        // Stage 3: the path, after `hello`, if the link has said it; then, direct, the code is asked.
        self.tell_path(out);
        self.ask_code(out);
    }

    /// What the capture shows now: Live, Secure or NoSignal. Control hears it first: away from
    /// the desktop it releases all before the page hears `state`.
    fn capture(&mut self, showing: Showing, now: Now, out: &mut Vec<Action>) {
        let Phase::Live(live) = &mut self.phase else {
            return;
        };
        if live.qr {
            return;
        }
        live.capture = showing;
        if let (Some(scene), Some(control)) = (self.scene(), self.control.as_mut()) {
            control.capture(scene, now, out);
        }
        self.show_state(out);
    }

    /// The PC was locked or unlocked. A running video is told; the page hears `locked`, or
    /// `live` again. What the capture said around the lock was the lock's doing (Windows
    /// takes the capture as it locks, often before the notice comes): the video counts the
    /// capture as live again at the unlock too, and tells any real trouble afresh. A lock ends
    /// control first.
    fn lock(&mut self, locked: bool, now: Now, out: &mut Vec<Action>) {
        if locked == self.locked {
            return;
        }
        self.locked = locked;
        let number = self.number;
        if let Some(control) = self.control.as_mut() {
            if locked {
                control.locked(now, out);
            } else {
                // Unlocked at the PC: no other key goes out for a `lock_open` under way.
                control.lock_dropped(out);
            }
        }
        if self.video_on {
            out.push(video(number, VideoOrder::Locked(locked)));
        }
        if let Phase::Live(live) = &mut self.phase
            && !locked
            && !live.qr
        {
            live.capture = Showing::Live;
        }
        self.show_state(out);
    }

    /// A new pointer shape: kept, and sent once `ctl` is open. Never on an unbonded link, nor before
    /// the code (rule 5): then it is sent with the picture.
    fn shape(&mut self, shape: Shape, out: &mut Vec<Action>) {
        let number = self.number;
        let Phase::Live(live) = &mut self.phase else {
            return;
        };
        if live.qr {
            return;
        }
        if live.ctl_open && live.pc {
            out.push(ctl(number, HelperMessage::Shape(shape.clone())));
        }
        live.shape = Some(shape);
    }

    /// A message from the page.
    fn phone(&mut self, message: PhoneMessage, now: Now, out: &mut Vec<Action>) {
        let number = self.number;
        if !matches!(self.phase, Phase::Live(_)) {
            return;
        }
        // Rule 5: before the code only `ping`, `bye`, `code` and `pass` are read; the code and the
        // pass are read only then. Anything else is dropped and counted.
        let waits = matches!(self.gate, Gate::Unread | Gate::Code);
        match (waits, &message) {
            (true, PhoneMessage::Ping { .. } | PhoneMessage::Bye(_)) => {}
            (true, PhoneMessage::Code(_) | PhoneMessage::Pass(_)) | (false, _) => {}
            (true, _) => {
                out.push(Action::CtlUnread { number });
                return;
            }
        }
        match message {
            PhoneMessage::Code(sent) => {
                // The code file is read only for a try that would be taken now.
                if !waits {
                    out.push(Action::CtlUnread { number });
                } else if self.away.takes_a_try(number, self.away_now(now)) {
                    out.push(Action::ReadCode { number, sent });
                }
                return;
            }
            PhoneMessage::Pass(sent) => {
                if waits {
                    self.tell_away(away::Event::Pass { session: number, sent }, now, out);
                } else {
                    out.push(Action::CtlUnread { number });
                }
                return;
            }
            // Part G, reading 15: a real touch feeds the chain's "Still there?", one in 5 s at most
            // (the rules drop the rest). Only an away session after its code or pass has one: a
            // home session reads none.
            PhoneMessage::Touch => {
                if self.away.in_chain(number) {
                    self.tell_away(away::Event::Touch { session: number }, now, out);
                } else {
                    out.push(Action::CtlUnread { number });
                }
                return;
            }
            _ => {}
        }
        let scene = self.scene();
        let granting = self.control.as_ref().is_some_and(Control::granting);
        let pc_locked = self.pc_locked();
        let Phase::Live(live) = &mut self.phase else {
            return;
        };
        // What the bond is told, carried out after.
        let mut said = Vec::new();
        // The page came back from `pause`: control hears it once the pause is cleared.
        let mut resumed = false;
        // Part F: the grant whose mark is to be saved, and a Lock PC that voids the pass.
        let mut owe = None;
        let mut void_lock = false;
        match message {
            PhoneMessage::Ping { id, .. } => {
                // In ms since the time base, as the frames' stamps (R17).
                let since = now.at.saturating_duration_since(self.config.time_base);
                let t1 = since.as_micros() as f64 / 1000.0;
                out.push(ctl(number, HelperMessage::Pong { id, t1 }));
            }
            PhoneMessage::Pause => {
                if live.paused_since.is_none() {
                    live.paused_since = Some(now.at);
                    // Control is held (suspended) before the pictures stop.
                    if let Some(control) = self.control.as_mut() {
                        control.pause(now, out);
                    }
                    if !live.qr {
                        out.push(video(number, VideoOrder::Pause));
                    }
                }
            }
            PhoneMessage::Resume => {
                if live.paused_since.take().is_some() {
                    if !live.qr {
                        out.push(video(number, VideoOrder::Resume));
                    }
                    resumed = true;
                }
            }
            PhoneMessage::Bye(word) => {
                // One plain word, checked when it was read.
                out.push(log("phone_bye", vec![("session", number.into()), ("why", word.into())]));
                self.finish(None, now, out);
            }
            // Control's messages, once `ctl` is open: only a build that speaks control acts on them.
            PhoneMessage::CtlAsk { a, want } => {
                // An ask ends a `lock_open` under way, so a grant never stands with one.
                if let Some(control) = self.control.as_mut() {
                    control.lock_dropped(out);
                }
                if let (Some(scene), Some(control)) = (scene, self.control.as_mut()) {
                    let from = out.len();
                    control.ask(a, want, scene, now, out);
                    // An away ask's mark goes to the rules of away, which keep the away file (rule 12).
                    if let Some(at) = out[from..].iter().position(|action| matches!(action, Action::OweLock { .. }))
                        && let Action::OweLock { g, .. } = out.remove(from + at)
                    {
                        owe = Some(g);
                    }
                }
            }
            PhoneMessage::CtlEnd => {
                if let Some(control) = self.control.as_mut() {
                    control.ctl_end(now, out);
                }
            }
            PhoneMessage::LockPc => {
                if let Some(control) = self.control.as_mut() {
                    control.lock_pc(now, out);
                }
                void_lock = true;
            }
            // Unlock: the helper opens the lock picture itself. It gives no control and owes no lock.
            PhoneMessage::LockOpen => {
                if let Some(control) = self.control.as_mut() {
                    control.lock_open(scene, now, out);
                }
            }
            // The bond's messages, in a build with its rules. The bond itself checks that each
            // fits the bond as it stands.
            PhoneMessage::BondAsk { c } => {
                if let Some(bond) = self.bond.as_mut() {
                    let asked = Asked { session: number, sid: live.sid, c: c.text(), prints: self.prints, locked: pc_locked, granting };
                    bond.ask(asked, now, &mut said);
                }
            }
            PhoneMessage::BondOpen { n } => {
                if let Some(bond) = self.bond.as_mut() {
                    bond.open(number, n.text(), now, &mut said);
                }
            }
            PhoneMessage::BondKept => {
                if let Some(bond) = self.bond.as_mut() {
                    bond.kept(number, now, &mut said);
                }
            }
            PhoneMessage::BondEnd => {
                if let Some(bond) = self.bond.as_mut() {
                    bond.cancel(number, now, &mut said);
                }
            }
            // Part H (reading 16): only an away session after its code has a mode. The one in force
            // asked again is only said again.
            PhoneMessage::Mode(mode) => match live.mode {
                None => out.push(Action::CtlUnread { number }),
                Some(running) if running == mode => out.push(ctl(number, HelperMessage::Mode(mode))),
                Some(_) => live.set_mode(number, mode, "page", now.at, out),
            },
            // Read above.
            PhoneMessage::Code(_) | PhoneMessage::Pass(_) | PhoneMessage::Touch => {}
        }
        // Inside stage 1's 60 s: a grant held while the app was away comes back, after the
        // pictures, if the picture is one where control may be.
        if resumed && let (Some(scene), Some(control)) = (self.scene(), self.control.as_mut()) {
            control.resume(scene, now, out);
        }
        if let Some(g) = owe {
            self.tell_away(away::Event::OweLock { session: number, g }, now, out);
        }
        if void_lock {
            self.tell_away(away::Event::Void(away::Void::LockPc), now, out);
        }
        self.carry(said, now, out);
    }

    /// The page asked for a key frame: at once if the limiter allows, else when it does.
    fn keyframe_wanted(&mut self, now: Now, out: &mut Vec<Action>) {
        let number = self.number;
        let Phase::Live(live) = &mut self.phase else {
            return;
        };
        if live.qr {
            return;
        }
        if live.limiter.allow(now.at) {
            live.key_pending = false;
            out.push(video(number, VideoOrder::ForceKey));
        } else {
            live.key_pending = true;
        }
    }

    /// A new estimate.
    fn estimate(&mut self, bps: u64, now: Now, out: &mut Vec<Action>) {
        let number = self.number;
        let Phase::Live(live) = &mut self.phase else {
            return;
        };
        live.estimate = bps;
        if !live.qr {
            live.step_bitrate(number, now.at, out);
        }
    }

    /// The encoder's bitrate in force: the target follows it, and the steps start again from it.
    fn bitrate(&mut self, in_force: u32, refused: bool, out: &mut Vec<Action>) {
        let number = self.number;
        let Phase::Live(live) = &mut self.phase else {
            return;
        };
        live.target = in_force;
        live.steps = BitrateSteps::new(in_force);
        if refused {
            out.push(log("bitrate_refused", vec![("session", number.into()), ("in_force", in_force.into())]));
        }
    }

    /// The clock: the waits, a held key frame, and each second's `stats` and bitrate step.
    fn tick(&mut self, totals: Option<Totals>, now: Now, out: &mut Vec<Action>) {
        let number = self.number;
        // Part H (reading 17): the socket bytes of this second, for the away chain.
        let mut counted = None;
        match &mut self.phase {
            Phase::Idle => {}
            Phase::Offered(offered) => match offered.sent {
                None if now.at >= offered.accepted + self.config.prepare_wait => {
                    self.not_started(NoReason::Error, "prepare_wait", now, out);
                }
                Some(sent) if now.at >= offered.published.unwrap_or(sent) + self.config.connect_wait => {
                    out.push(log("not_connected", vec![("session", number.into())]));
                    self.end(now, out);
                }
                _ => {}
            },
            Phase::Ending(ending) => {
                if now.at >= ending.by {
                    let reason = ending.reason;
                    self.finish(Some(reason), now, out);
                }
            }
            Phase::Live(live) => {
                if let Some(since) = live.paused_since
                    && now.at >= since + self.config.pause_limit
                {
                    self.finish(Some(ByeReason::Hidden), now, out);
                    return;
                }
                if live.key_pending && live.limiter.allow(now.at) {
                    live.key_pending = false;
                    out.push(video(number, VideoOrder::ForceKey));
                }
                if now.at >= live.meter.next {
                    let stats = live.meter.stats(totals, live.estimate, now.at);
                    // Before the code the page hears no number of the PC: `stats` all zeros (rule 5).
                    let stats = if live.pc || live.qr { stats } else { HelperMessage::Stats { mbps: 0.0, est: 0, enc_ms: 0.0, fps: 0 } };
                    if live.ctl_open {
                        out.push(ctl(number, stats));
                    }
                    // A step held back is tried again each second, also without a new estimate.
                    // An unbonded link has no encoder to step, nor a session with no video.
                    if !live.qr && self.video_on {
                        live.step_bitrate(number, now.at, out);
                    }
                    // Away after the code: every byte at the sockets since the last count, both ways,
                    // the bytes before the code included. A home session counts none.
                    if let Some(totals) = totals
                        && live.mode.is_some()
                        && self.away.in_chain(number)
                    {
                        counted = Some(totals.socket_bytes.saturating_sub(live.data_counted));
                        live.data_counted = totals.socket_bytes.max(live.data_counted);
                    }
                }
            }
        }
        if let Some(bytes) = counted {
            self.tell_away(away::Event::Data { bytes }, now, out);
            if self.on_ctl(number)
                && let Some(chain) = self.away.chain_bytes()
            {
                out.push(ctl(number, HelperMessage::Data { mb: chain as f64 / 1_000_000.0 }));
            }
        }
    }

    /// Ends the running session, if there is one, without a word to the page.
    fn end(&mut self, now: Now, out: &mut Vec<Action>) {
        self.finish(None, now, out);
    }

    /// Ends the running session, if there is one: control ends first, without a word of its
    /// own; then the page hears `bye` if one is given and `ctl` is open, the link closes, the
    /// video stops and the PC may sleep again. Idle after.
    fn finish(&mut self, bye: Option<ByeReason>, now: Now, out: &mut Vec<Action>) {
        let number = self.number;
        if matches!(self.phase, Phase::Idle) {
            return;
        }
        // A `lock_open` under way gets its answer while the page can still hear one.
        if bye.is_some() && let Some(control) = self.control.as_mut() {
            control.lock_dropped(out);
        }
        self.control_link_gone(matches!(bye, Some(ByeReason::Quit)), now, out);
        match mem::replace(&mut self.phase, Phase::Idle) {
            Phase::Idle => return,
            Phase::Live(live) => {
                if let Some(reason) = bye
                    && live.ctl_open
                {
                    out.push(ctl(number, HelperMessage::Bye(reason)));
                }
            }
            Phase::Offered(_) | Phase::Ending(_) => {}
        }
        out.push(Action::CloseLink { number });
        self.stop_video(out);
        self.keep_awake(false, out);
        if let Some(reason) = bye {
            out.push(log("ended", vec![("session", number.into()), ("why", reason.word().into())]));
        }
        self.bond_link_gone(number, now, out);
        // The rules of away hear how it went: a newer start carries a chain on; anything else the
        // helper ends on purpose, or the page's `bye`, ends it.
        let gone = match bye {
            Some(ByeReason::Replaced) => away::Gone::Replaced,
            Some(ByeReason::Stopped) => away::Gone::Void(away::Void::StopWatching),
            // The core's orderly end: `stop`, not the phone's `bye` (pane check).
            Some(ByeReason::Quit) => away::Gone::Void(away::Void::Quit),
            _ => away::Gone::Void(away::Void::Bye),
        };
        self.away_gone(number, gone, now, out);
    }

    /// Session `number` is over: the rules of away hear it, and the session gate is a home one's
    /// again until the next start says otherwise.
    fn away_gone(&mut self, number: u64, gone: away::Gone, now: Now, out: &mut Vec<Action>) {
        self.gate = Gate::Home;
        self.tell_away(away::Event::Ended { session: number, gone }, now, out);
    }

    /// Session `number` is over: before Matches its bond's try ends, after it the bond waits out
    /// its 75 s. Called once the phase is Idle, so what the bond says can end nothing twice.
    fn bond_link_gone(&mut self, number: u64, now: Now, out: &mut Vec<Action>) {
        self.with_bond(now, out, |bond, said| bond.link_gone(number, now, said));
    }

    /// The session's link is gone: a grant ends and an ask is dropped, released with `quit`
    /// when the helper is closing, else `link`.
    fn control_link_gone(&mut self, quitting: bool, now: Now, out: &mut Vec<Action>) {
        if let Some(control) = self.control.as_mut() {
            control.link_gone(if quitting { Trigger::Quit } else { Trigger::Link }, now, out);
        }
    }

    /// The link is over: the session ends with it, control first. The phone hears nothing more.
    fn link_closed(&mut self, reason: CloseReason, now: Now, out: &mut Vec<Action>) {
        if matches!(self.phase, Phase::Idle) {
            return;
        }
        self.control_link_gone(false, now, out);
        self.phase = Phase::Idle;
        self.stop_video(out);
        self.keep_awake(false, out);
        let silent = matches!(reason, CloseReason::Silent);
        let why = match &reason {
            CloseReason::Asked => "asked",
            CloseReason::Silent => "silent",
            CloseReason::HungUp => "hung_up",
            CloseReason::Failed(_) => "failed",
        };
        let mut fields = vec![("session", self.number.into()), ("why", why.into())];
        // `Log::line` scrubs it: str0m's texts could hold an address (R13). Free text, and some of it
        // from what the phone sent, so not in the installed build's log (step 2's security review,
        // finding 5): there `why` says it failed, in a fixed word.
        if let CloseReason::Failed(text) = reason
            && crate::log::FREE_TEXT
        {
            fields.push(("text", text.into()));
        }
        out.push(log("link_closed", fields));
        self.bond_link_gone(self.number, now, out);
        // A link that fell silent was silent from `SILENCE_LIMIT` before; a pass may carry its chain
        // on. Any other end ends the chain.
        let gone = if silent {
            let since = self.away_now(now).ms.saturating_sub(u64::try_from(SILENCE_LIMIT.as_millis()).unwrap_or(u64::MAX));
            away::Gone::Silent { since }
        } else {
            away::Gone::Void(away::Void::Bye)
        };
        self.away_gone(self.number, gone, now, out);
    }

    /// The pairing file changed: the running session ends with `unpaired`, and the starts
    /// remembered for the old pairing are forgotten. With the bond's rules, the old pairing's bond
    /// goes first (its code window closes), and a new pairing gets its own. A pairing that comes
    /// back with its bond kept (its file couldn't be used for a while) is bonded again, with the
    /// tick as it was kept, as at a restart.
    fn pairing_changed(&mut self, paired: bool, setup: Option<BondSetup>, allow: bool, now: Now, out: &mut Vec<Action>) {
        // The new bond's code windows are numbered on from the old ones'.
        if let Some(mut old) = self.bond.take() {
            self.windows = self.windows.max(old.windows());
            let mut said = Vec::new();
            old.pairing_gone(&mut said);
            self.carry(said, now, out);
        }
        self.finish(Some(ByeReason::Unpaired), now, out);
        // The bond goes with the pairing, and Allow control with it.
        if let Some(control) = self.control.as_mut() {
            control.pairing_changed(out);
        }
        self.remembered.forget();
        out.push(Action::SaveNewestT(None));
        self.paired = paired;
        self.problem = None;
        out.push(log("pairing_changed", vec![("paired", paired.into())]));
        if self.bonds && paired {
            // A pairing never seen, with no bond file, when nothing was said of it.
            let setup = setup.unwrap_or(BondSetup { saved: None, bonded: false, file_time: None, unreadable: false });
            if let Some(control) = self.control.as_mut() {
                control.kept(setup.bonded, allow);
            }
            let mut said = Vec::new();
            let mut bond = Bond::new(setup, (self.config.random)(), now, &mut said);
            bond.windows_after(self.windows);
            self.bond = Some(bond);
            self.carry(said, now, out);
        }
    }

    /// The helper is closing: `bye`, close, and exit last. The tray goes with the helper,
    /// so it isn't changed first.
    fn quit(&mut self, now: Now, out: &mut Vec<Action>) {
        self.finish(Some(ByeReason::Quit), now, out);
        // Reading 13: at the orderly end a lock owed is sent before the core goes.
        self.pay_owed(out);
        self.tray = self.tray_view();
        out.push(Action::Exit);
    }

    fn stop_video(&mut self, out: &mut Vec<Action>) {
        if self.video_on {
            self.video_on = false;
            out.push(Action::StopVideo { number: self.number });
        }
    }

    fn keep_awake(&mut self, on: bool, out: &mut Vec<Action>) {
        if self.awake != on {
            self.awake = on;
            out.push(Action::KeepAwake(on));
        }
    }

    /// Tells the tray, if what it should show changed.
    fn show_tray(&mut self, out: &mut Vec<Action>) {
        let view = self.tray_view();
        if view != self.tray {
            self.tray = view.clone();
            out.push(Action::Tray(view));
        }
    }
}

/// The `hello` for a picture of this size; with `"ctl":1` when the build speaks control.
fn hello(config: &SessionConfig, control: bool, (w, h, hdr): (u32, u32, bool)) -> HelperMessage {
    let (fps, src, ver) = (config.fps, config.src, config.version);
    if control {
        HelperMessage::HelloCtl { w, h, fps, src, hdr, ver }
    } else {
        HelperMessage::Hello { w, h, fps, src, hdr, ver }
    }
}

/// Stage 3, step 2: the events at the PC that void the pass, as the rules of away name them: the
/// stop keys (the tray's Stop control too), Allow control unticked, and a lock at the PC or
/// Windows' session going away. The phone's Lock PC is read with its message.
fn pass_void(event: &Event) -> Option<away::Void> {
    match event {
        Event::StopControl(_) => Some(away::Void::StopKeys),
        #[cfg(any(feature = "dev", feature = "inject"))]
        Event::SecureStopKey => Some(away::Void::StopKeys),
        Event::AllowControl { on: false } => Some(away::Void::ControlOff),
        Event::Locked(true) | Event::SessionAway => Some(away::Void::Locked),
        _ => None,
    }
}

fn ctl(number: u64, message: HelperMessage) -> Action {
    Action::SendCtl { number, message }
}

/// The page's word for the door a link goes by.
fn path_of(door: Door) -> Path {
    match door {
        Door::Home => Path::Home,
        Door::Forwarded => Path::Direct,
    }
}

fn video(number: u64, order: VideoOrder) -> Action {
    Action::Video { number, order }
}

fn log(event: &'static str, fields: Vec<(&'static str, Value)>) -> Action {
    Action::Log(LogLine { event, fields })
}

/// A publish failure for the log.
fn failure_fields(number: u64, failure: PublishFailure) -> Vec<(&'static str, Value)> {
    let why = match failure {
        PublishFailure::Network => "network",
        PublishFailure::Status(_) => "status",
        PublishFailure::Limited(LimitKind::Daily) => "daily_limit",
        PublishFailure::Limited(LimitKind::Rate) => "rate_limit",
    };
    let mut fields = vec![("session", number.into()), ("why", why.into())];
    if let PublishFailure::Status(status) = failure {
        fields.push(("status", status.into()));
    }
    fields
}

pub(crate) fn refusal_word(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::Stale => "stale",
        Refusal::NotNewer => "not_newer",
        Refusal::BeforeStart => "before_start",
        Refusal::Replayed => "replayed",
        Refusal::NotWaiting => "not_waiting",
    }
}

pub(crate) fn held_word(held: Held) -> &'static str {
    match held {
        Held::Cap => "cap",
        Held::DailyLimit => "daily_limit",
        Held::RateLimit => "rate_limit",
    }
}

fn profile_word(profile: Profile) -> &'static str {
    match profile {
        Profile::High => "high",
        Profile::ConstrainedBaseline => "baseline",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::away::{Answer, AwayCode, Last, PassWhy, SentCode, SentPass, Tried};
    use crate::base64;
    use crate::bond::{self, BondNo, Code, Holds, Keep, Made, Say, Secret};
    use crate::store::{FileKeep, Found, Store, TempFolder};
    use crate::channel::{ControlNow, CtlNo, OffReason, OnReason, Unshown};
    use crate::control::{ControlSetup, Forms, InputEnd, StopBy};
    use crate::cursor::Rgba;
    use crate::input::gate::{Can, Trigger};
    #[cfg(feature = "dev")]
    use crate::channel::LockWord;
    use crate::link::policy::{AWAY_FLOOR, AWAY_START_TARGET};
    use crate::signal::budget::DAILY_CAP;

    /// 2026-12-09, as UTC days since 1970, and its noon in unix seconds: the made-up clock's zero.
    const DAY: u64 = 20_796;
    const NOON: u64 = DAY * 86_400 + 43_200;
    /// When the helper process started: ten minutes before the clock's zero.
    const PROCESS_START: u64 = NOON - 600;
    /// A made-up picture size.
    const WIDTH: u32 = 1280;
    const HEIGHT: u32 = 720;
    /// Stand-ins for the descriptions: the session never reads them.
    const OFFER: &str = "v=0 the link's offer";
    const ANSWER: &str = "v=0 the page's answer";

    /// A made-up clock. Its zero is `NOON`.
    struct Clock {
        zero: Instant,
    }

    impl Clock {
        fn new() -> Clock {
            Clock { zero: Instant::now() }
        }

        /// The moment `ms` after the zero.
        fn instant(&self, ms: u64) -> Instant {
            self.zero + Duration::from_millis(ms)
        }

        /// The clock as an event sees it, `ms` after the zero.
        fn at(&self, ms: u64) -> Now {
            Now { at: self.instant(ms), unix: NOON + ms / 1000 }
        }
    }

    /// The test pattern at 60 frames a second, the standard waits, and the clock's zero as
    /// the time base.
    fn config(clock: &Clock) -> SessionConfig {
        SessionConfig {
            src: Src::Pattern,
            fps: 60,
            version: "0.1.0",
            time_base: clock.zero,
            prepare_wait: PREPARE_WAIT,
            connect_wait: CONNECT_WAIT,
            pause_limit: PAUSE_LIMIT,
            local_time,
            random: counting,
            away_draw: counting_draw,
        }
    }

    /// Made-up random bytes for each pass: a count that runs on from call to call, from 1.
    fn counting_draw() -> away::Draw {
        let mut next = 1u8;
        Box::new(move |bytes: &mut [u8]| {
            for byte in bytes {
                *byte = next;
                next = next.wrapping_add(1);
            }
            true
        })
    }

    /// Made-up random bytes for each new bond: a count that runs on from call to call, from 1.
    fn counting() -> Random {
        let mut next = 1u8;
        Box::new(move |bytes: &mut [u8]| {
            for byte in bytes {
                *byte = next;
                next = next.wrapping_add(1);
            }
            Ok(())
        })
    }

    /// A made-up local time, 2 h 2 min ahead of UTC: the grant at NOON + 1 s is at 14:02.
    fn local_time(unix: u64) -> Option<(u8, u8)> {
        let minutes = (unix + 2 * 3_600 + 2 * 60) / 60;
        Some(((minutes / 60 % 24) as u8, (minutes % 60) as u8))
    }

    /// A paired, unlocked helper with nothing accepted yet and these counts.
    fn new_session(clock: &Clock, counts: Counts) -> Session {
        Session::new(config(clock), true, false, Remembered::new(None, PROCESS_START), Budget::new(counts))
    }

    fn sid(n: u64) -> Sid {
        Sid::parse(&format!("{n:016x}")).expect("16 lowercase hex digits")
    }

    fn shape(id: u16) -> Shape {
        Shape { id, rgba: Rgba { width: 1, height: 1, pixels: vec![255, 255, 255, 255] }, hot_x: 0, hot_y: 0 }
    }

    /// A log line as "event why", or the event alone when it has no "why".
    fn describe(line: &LogLine) -> String {
        match line.fields.iter().find(|(name, _)| *name == "why") {
            Some((_, Value::String(why))) => format!("{} {why}", line.event),
            _ => line.event.to_string(),
        }
    }

    /// The actions apart from the log lines, and the log lines described. A change of the tick is
    /// its `allow_control` line, which the helper writes once it has tried to save it.
    fn split(actions: Vec<Action>) -> (Vec<Action>, Vec<String>) {
        let mut rest = Vec::new();
        let mut lines = Vec::new();
        for action in actions {
            match action {
                Action::Log(line) => lines.push(describe(&line)),
                Action::Allow { .. } => lines.push("allow_control".into()),
                other => rest.push(other),
            }
        }
        (rest, lines)
    }

    /// Handles an event and gives the actions apart from the log lines.
    fn act(session: &mut Session, event: Event, now: Now) -> Vec<Action> {
        split(session.handle(event, now)).0
    }

    /// Handles an event and gives its log lines only.
    fn logs(session: &mut Session, event: Event, now: Now) -> Vec<String> {
        split(session.handle(event, now)).1
    }

    fn ready(number: u64, width: u32, height: u32) -> Event {
        Event::VideoReady { number, width, height, hdr: false }
    }

    fn offer(number: u64) -> Event {
        Event::Offer { number, sdp: OFFER.into() }
    }

    fn answer(n: u64, t: u64) -> Event {
        Event::Answer { sid: sid(n), t, sdp: ANSWER.into() }
    }

    fn tick(totals: Totals) -> Event {
        Event::Tick { totals: Some(totals) }
    }

    fn bytes(video_bytes: u64) -> Totals {
        Totals { video_bytes, ..Totals::default() }
    }

    fn ctl(message: HelperMessage) -> Action {
        Action::SendCtl { number: 1, message }
    }

    fn video(order: VideoOrder) -> Action {
        Action::Video { number: 1, order }
    }

    fn hello(w: u32, h: u32) -> HelperMessage {
        HelperMessage::Hello { w, h, fps: 60, src: Src::Pattern, hdr: false, ver: "0.1.0" }
    }

    fn stats(mbps: f64, est: u64, enc_ms: f64, fps: u32) -> Action {
        ctl(HelperMessage::Stats { mbps, est, enc_ms, fps })
    }

    fn view(icon: Icon, status: &str) -> TrayView {
        TrayView { icon, status: status.into() }
    }

    fn counts(sent: u32) -> Counts {
        Counts { day: DAY, sent, stopped_day: None }
    }

    /// Session 1: its start (sid 1, t = the zero) accepted at 0 ms.
    fn started(clock: &Clock) -> Session {
        let mut session = new_session(clock, Counts::default());
        session.handle(Event::Start { sid: sid(1), t: NOON }, clock.at(0));
        session
    }

    /// Session 1, its video ready at 50 ms, its offer handed over at 100 ms and taken by
    /// ntfy at 150 ms.
    fn offered(clock: &Clock) -> Session {
        let mut session = started(clock);
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(50));
        session.handle(offer(1), clock.at(100));
        session.handle(Event::Published { number: 1, outcome: Ok(()) }, clock.at(150));
        session
    }

    /// Session 1, answered at 200 ms and linked at 300 ms.
    fn live(clock: &Clock) -> Session {
        let mut session = offered(clock);
        session.handle(answer(1, NOON), clock.at(200));
        session.handle(Event::Connected { number: 1, profile: Profile::High }, clock.at(300));
        session
    }

    /// Session 1, its `ctl` open at 400 ms.
    fn watched(clock: &Clock) -> Session {
        let mut session = live(clock);
        session.handle(Event::ChannelOpen { number: 1, label: "ctl".into() }, clock.at(400));
        session
    }

    #[test]
    fn an_accepted_start_starts_video_and_link() {
        let clock = Clock::new();
        let mut session = new_session(&clock, Counts::default());
        assert_eq!(session.tray_view(), view(Icon::Idle, "Ready"));
        assert_eq!(session.next_deadline(), None);

        let (actions, lines) = split(session.handle(Event::Start { sid: sid(1), t: NOON }, clock.at(0)));
        assert_eq!(
            actions,
            vec![
                Action::SaveNewestT(Some(NOON)),
                Action::StartVideo { number: 1, locked: false },
                Action::StartLink { number: 1, outside: None },
            ]
        );
        assert_eq!(lines, ["start"]);
        // Nothing is published or charged yet: the offer waits for the video and the link,
        // for at most the prepare wait. The tray doesn't change: a start that never links
        // shows nothing.
        assert_eq!(session.next_deadline(), Some(clock.instant(6_000)));
        assert_eq!(session.tray_view(), view(Icon::Idle, "Ready"));

        // A start up to 60 s ahead of the helper's clock is fresh too; t is saved as it came.
        let mut session = new_session(&clock, Counts::default());
        let actions = act(&mut session, Event::Start { sid: sid(9), t: NOON + 60 }, clock.at(0));
        assert_eq!(actions[0], Action::SaveNewestT(Some(NOON + 60)));
    }

    #[test]
    fn refused_starts_change_nothing() {
        let clock = Clock::new();
        let start = |n: u64, t: u64| Event::Start { sid: sid(n), t };

        // Not paired: there is nobody to start for.
        let mut session = Session::new(
            config(&clock),
            false,
            false,
            Remembered::new(None, PROCESS_START),
            Budget::new(Counts::default()),
        );
        assert_eq!(session.tray_view(), view(Icon::NotPaired, "Not paired"));
        assert_eq!(split(session.handle(start(1, NOON), clock.at(0))), (vec![], vec!["start_refused not_paired".into()]));

        // The acceptance rules, with session 1 running: each refusal leaves it as it was.
        let mut session = started(&clock);
        for (event, why) in [
            (start(2, NOON + 61), "stale"),
            (start(2, NOON - 61), "stale"),
            (start(2, NOON), "not_newer"),
            (start(2, NOON - 1), "not_newer"),
            (start(1, NOON + 1), "replayed"),
        ] {
            assert_eq!(split(session.handle(event, clock.at(500))), (vec![], vec![format!("start_refused {why}")]));
        }
        assert_eq!(session.next_deadline(), Some(clock.instant(6_000)));
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(600));
        let actions = act(&mut session, offer(1), clock.at(700));
        assert!(matches!(actions[0], Action::Publish { number: 1, .. }), "{actions:?}");

        // A start from before this process started.
        let mut session =
            Session::new(config(&clock), true, false, Remembered::new(None, NOON), Budget::new(Counts::default()));
        assert_eq!(logs(&mut session, start(1, NOON - 1), clock.at(0)), ["start_refused before_start"]);

        // The budget: the helper's cap, ntfy's daily stop, ntfy's short-term stop. A held
        // start isn't remembered: the same sid passes once the budget allows.
        for (saved, why) in [
            (counts(DAILY_CAP), "cap"),
            (Counts { day: DAY, sent: 0, stopped_day: Some(DAY) }, "daily_limit"),
        ] {
            let mut session = new_session(&clock, saved);
            assert_eq!(split(session.handle(start(1, NOON), clock.at(0))), (vec![], vec![format!("start_held {why}")]));
            assert_eq!(session.next_deadline(), None);
        }
        let mut session = new_session(&clock, Counts::default());
        let limited = Event::Published { number: 0, outcome: Err(PublishFailure::Limited(LimitKind::Rate)) };
        assert_eq!(act(&mut session, limited, clock.at(0)), [Action::SaveCounts(counts(0))]);
        assert_eq!(logs(&mut session, start(5, NOON + 1), clock.at(1_000)), ["start_held rate_limit"]);
        let actions = act(&mut session, start(5, NOON + 60), clock.at(60_000));
        assert_eq!(actions[1], Action::StartVideo { number: 1, locked: false }, "{actions:?}");
    }

    #[test]
    fn the_offer_goes_out_once_both_are_ready() {
        let clock = Clock::new();
        // The video first, then the offer.
        let mut session = started(&clock);
        assert_eq!(act(&mut session, ready(1, WIDTH, HEIGHT), clock.at(50)), []);
        assert_eq!(
            act(&mut session, offer(1), clock.at(100)),
            [
                Action::Publish { number: 1, message: Down::Offer { sid: sid(1), t: NOON, sdp: OFFER.into(), away: None } },
                Action::SaveCounts(counts(1)),
            ]
        );
        // Once only.
        assert_eq!(act(&mut session, ready(1, WIDTH, HEIGHT), clock.at(120)), []);
        assert_eq!(act(&mut session, offer(1), clock.at(130)), []);
        // From the hand-over the connect wait runs.
        assert_eq!(session.next_deadline(), Some(clock.instant(15_100)));

        // The offer first, then the video. `t` is the time of the publish.
        let mut session = started(&clock);
        assert_eq!(act(&mut session, offer(1), clock.at(1_500)), []);
        assert_eq!(
            act(&mut session, ready(1, WIDTH, HEIGHT), clock.at(2_600)),
            [
                Action::Publish { number: 1, message: Down::Offer { sid: sid(1), t: NOON + 2, sdp: OFFER.into(), away: None } },
                Action::SaveCounts(counts(1)),
            ]
        );

        // Another session's events are not this one's.
        let mut session = started(&clock);
        assert_eq!(act(&mut session, offer(7), clock.at(50)), []);
        assert_eq!(act(&mut session, ready(0, WIDTH, HEIGHT), clock.at(60)), []);
        assert_eq!(act(&mut session, offer(1), clock.at(70)), []);
        assert_eq!(act(&mut session, ready(1, WIDTH, HEIGHT), clock.at(80)).len(), 2);
    }

    #[test]
    fn no_encoder_publishes_no() {
        let clock = Clock::new();
        let mut session = started(&clock);
        let (actions, lines) = split(session.handle(Event::VideoNoEncoder { number: 1 }, clock.at(800)));
        assert_eq!(
            actions,
            [
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                Action::Publish { number: 1, message: Down::No { sid: sid(1), t: NOON, reason: NoReason::NoEncoder } },
                Action::SaveCounts(counts(1)),
                Action::Tray(view(Icon::Error, "No supported graphics card encoder")),
            ]
        );
        assert_eq!(lines, ["not_started no_encoder"]);
        assert_eq!(session.next_deadline(), None);
        // The session is over: its link's offer, coming late, goes nowhere.
        assert_eq!(act(&mut session, offer(1), clock.at(900)), []);
        assert_eq!(act(&mut session, ready(1, WIDTH, HEIGHT), clock.at(950)), []);

        // While the budget holds, the phone hears nothing; the tray still shows the problem.
        let mut session = started(&clock);
        let limited = Event::Published { number: 0, outcome: Err(PublishFailure::Limited(LimitKind::Rate)) };
        session.handle(limited, clock.at(100));
        assert_eq!(
            act(&mut session, Event::VideoNoEncoder { number: 1 }, clock.at(800)),
            [
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                Action::Tray(view(Icon::Error, "No supported graphics card encoder")),
            ]
        );
    }

    #[test]
    fn a_link_that_cant_start_publishes_error() {
        let clock = Clock::new();
        let no_error = |t: u64| Action::Publish { number: 1, message: Down::No { sid: sid(1), t, reason: NoReason::Error } };
        let mut session = started(&clock);
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(50));
        let (actions, lines) = split(session.handle(Event::LinkCouldntStart { number: 1 }, clock.at(1_200)));
        assert_eq!(
            actions,
            [
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                no_error(NOON + 1),
                Action::SaveCounts(counts(1)),
                Action::Tray(view(Icon::Error, "The picture couldn't start")),
            ]
        );
        assert_eq!(lines, ["not_started link_couldnt_start"]);

        // The video failing before the offer is the same.
        let mut session = started(&clock);
        let (actions, lines) = split(session.handle(Event::VideoFailed { number: 1 }, clock.at(300)));
        assert_eq!(actions[2], no_error(NOON));
        assert_eq!(lines, ["not_started video_failed"]);
    }

    #[test]
    fn a_too_large_offer_publishes_error() {
        let clock = Clock::new();
        let mut session = started(&clock);
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(50));
        assert_eq!(act(&mut session, offer(1), clock.at(100)).len(), 2);
        let (actions, lines) = split(session.handle(Event::TooLarge { number: 1 }, clock.at(120)));
        assert_eq!(
            actions,
            [
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                Action::Publish { number: 1, message: Down::No { sid: sid(1), t: NOON, reason: NoReason::Error } },
                // The offer's charge isn't given back: an offer over 4,096 bytes is a bug.
                Action::SaveCounts(counts(2)),
                Action::Tray(view(Icon::Error, "The picture couldn't start")),
            ]
        );
        assert_eq!(lines, ["not_started offer_too_large"]);
        // Another session's refusal changes nothing.
        let mut session = started(&clock);
        assert_eq!(act(&mut session, Event::TooLarge { number: 3 }, clock.at(120)), []);
    }

    #[test]
    fn prepare_wait_runs_out() {
        let clock = Clock::new();
        // The video is ready, but the link never makes its offer. The `no` must reach the
        // page inside its 8 s from publishing `start`, with the trips through ntfy.
        let mut session = started(&clock);
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(500));
        assert_eq!(session.next_deadline(), Some(clock.instant(6_000)));
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(5_999)), []);
        let (actions, lines) = split(session.handle(Event::Tick { totals: None }, clock.at(6_000)));
        assert_eq!(
            actions,
            [
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                Action::Publish { number: 1, message: Down::No { sid: sid(1), t: NOON + 6, reason: NoReason::Error } },
                Action::SaveCounts(counts(1)),
                Action::Tray(view(Icon::Error, "The picture couldn't start")),
            ]
        );
        assert_eq!(lines, ["not_started prepare_wait"]);
        assert_eq!(session.next_deadline(), None);
    }

    #[test]
    fn the_answer_must_be_for_the_waiting_session() {
        let clock = Clock::new();
        // No session: no answer is waited for.
        let mut session = new_session(&clock, Counts::default());
        assert_eq!(split(session.handle(answer(1, NOON), clock.at(0))), (vec![], vec!["answer_refused not_waiting".into()]));
        // Before the offer has gone out, neither.
        let mut session = started(&clock);
        assert_eq!(logs(&mut session, answer(1, NOON), clock.at(50)), ["answer_refused not_waiting"]);
        // Once it has: only the session's own sid.
        let mut session = offered(&clock);
        assert_eq!(split(session.handle(answer(2, NOON), clock.at(200))), (vec![], vec!["answer_refused not_waiting".into()]));
        assert_eq!(act(&mut session, answer(1, NOON), clock.at(210)), [Action::ApplyAnswer { number: 1, sdp: ANSWER.into() }]);
    }

    #[test]
    fn a_late_answer_is_dropped() {
        let clock = Clock::new();
        // More than 60 s from the helper's clock, either way.
        let mut session = offered(&clock);
        assert_eq!(split(session.handle(answer(1, NOON - 61), clock.at(200))), (vec![], vec!["answer_refused stale".into()]));
        assert_eq!(logs(&mut session, answer(1, NOON + 61), clock.at(200)), ["answer_refused stale"]);
        // The first good answer wins; a second one is not waited for.
        assert_eq!(act(&mut session, answer(1, NOON), clock.at(300)), [Action::ApplyAnswer { number: 1, sdp: ANSWER.into() }]);
        assert_eq!(logs(&mut session, answer(1, NOON), clock.at(400)), ["answer_refused not_waiting"]);

        // After the connect wait the session is gone; an answer then is for nobody.
        let mut session = offered(&clock);
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(15_150)).len(), 2);
        assert_eq!(split(session.handle(answer(1, NOON + 15), clock.at(15_200))), (vec![], vec!["answer_refused not_waiting".into()]));
    }

    #[test]
    fn junk_doesnt_use_up_the_first_answer() {
        let clock = Clock::new();
        let mut session = offered(&clock);
        for junk in [answer(2, NOON), answer(1, NOON - 61), answer(1, NOON + 61), answer(3, NOON + 1)] {
            assert_eq!(act(&mut session, junk, clock.at(200)), []);
        }
        assert_eq!(act(&mut session, answer(1, NOON), clock.at(300)), [Action::ApplyAnswer { number: 1, sdp: ANSWER.into() }]);
    }

    #[test]
    fn connect_wait_counts_from_the_publish() {
        let clock = Clock::new();
        let handed_over = |clock: &Clock| {
            let mut session = started(clock);
            session.handle(ready(1, WIDTH, HEIGHT), clock.at(50));
            session.handle(offer(1), clock.at(100));
            session
        };
        let closed = vec![Action::CloseLink { number: 1 }, Action::StopVideo { number: 1 }];

        // ntfy took the offer at 3 s: the 15 s count from there.
        let mut session = handed_over(&clock);
        assert_eq!(session.next_deadline(), Some(clock.instant(15_100)));
        assert_eq!(act(&mut session, Event::Published { number: 1, outcome: Ok(()) }, clock.at(3_000)), []);
        assert_eq!(session.next_deadline(), Some(clock.instant(18_000)));
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(17_999)), []);
        assert_eq!(split(session.handle(Event::Tick { totals: None }, clock.at(18_000))), (closed.clone(), vec!["not_connected".into()]));
        assert_eq!(session.next_deadline(), None);
        assert_eq!(session.tray_view(), view(Icon::Idle, "Ready"));

        // The answer came before ntfy's 200: the wait counts from the hand-over.
        let mut session = handed_over(&clock);
        assert_eq!(act(&mut session, answer(1, NOON + 2), clock.at(2_000)).len(), 1);
        assert_eq!(act(&mut session, Event::Published { number: 1, outcome: Ok(()) }, clock.at(3_000)), []);
        assert_eq!(session.next_deadline(), Some(clock.instant(15_100)));
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(15_100)), closed);

        // No 200 at all: from the hand-over too.
        let mut session = handed_over(&clock);
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(15_100)), closed);

        // A failed publish before the answer ends the session at once.
        for (failure, why) in [(PublishFailure::Network, "network"), (PublishFailure::Status(500), "status")] {
            let mut session = handed_over(&clock);
            let published = Event::Published { number: 1, outcome: Err(failure) };
            assert_eq!(split(session.handle(published, clock.at(500))), (closed.clone(), vec![format!("publish_failed {why}")]));
            assert_eq!(session.next_deadline(), None);
        }
    }

    #[test]
    fn connected_begins_video_and_lights_the_tray() {
        let clock = Clock::new();
        let mut session = offered(&clock);
        session.handle(answer(1, NOON), clock.at(200));
        let (actions, lines) = split(session.handle(Event::Connected { number: 1, profile: Profile::High }, clock.at(300)));
        assert_eq!(
            actions,
            [
                Action::BeginVideo { number: 1, profile: Profile::High },
                Action::KeepAwake(true),
                Action::Notify,
                Action::Tray(view(Icon::Watching, "Someone is watching")),
            ]
        );
        assert_eq!(lines, ["connected"]);
        // Once.
        assert_eq!(act(&mut session, Event::Connected { number: 1, profile: Profile::High }, clock.at(310)), []);

        // The page picked Constrained Baseline: the video begins with it.
        let mut session = offered(&clock);
        session.handle(answer(1, NOON), clock.at(200));
        let actions = act(&mut session, Event::Connected { number: 1, profile: Profile::ConstrainedBaseline }, clock.at(300));
        assert_eq!(actions[0], Action::BeginVideo { number: 1, profile: Profile::ConstrainedBaseline });

        // The tray shows a session's problem until the next one links.
        let mut session = started(&clock);
        session.handle(Event::VideoNoEncoder { number: 1 }, clock.at(100));
        assert_eq!(session.tray_view().icon, Icon::Error);
        session.handle(Event::Start { sid: sid(2), t: NOON + 1 }, clock.at(1_000));
        session.handle(ready(2, WIDTH, HEIGHT), clock.at(1_100));
        session.handle(offer(2), clock.at(1_200));
        session.handle(answer(2, NOON + 1), clock.at(1_300));
        assert_eq!(session.tray_view().icon, Icon::Error);
        let actions = act(&mut session, Event::Connected { number: 2, profile: Profile::High }, clock.at(1_400));
        assert_eq!(actions.last(), Some(&Action::Tray(view(Icon::Watching, "Someone is watching"))));
    }

    #[test]
    fn hello_then_state_then_shape_once_ctl_opens() {
        let clock = Clock::new();
        let mut session = live(&clock);
        // Before `ctl` is open shapes are kept, and only the newest is sent.
        assert_eq!(act(&mut session, Event::Shape { number: 1, shape: shape(1) }, clock.at(350)), []);
        assert_eq!(act(&mut session, Event::Shape { number: 1, shape: shape(2) }, clock.at(360)), []);
        assert_eq!(act(&mut session, Event::ChannelOpen { number: 1, label: "fast".into() }, clock.at(370)), []);
        assert_eq!(
            act(&mut session, Event::ChannelOpen { number: 1, label: "ctl".into() }, clock.at(400)),
            [
                ctl(hello(WIDTH, HEIGHT)),
                ctl(HelperMessage::State(Showing::Live)),
                ctl(HelperMessage::Shape(shape(2))),
            ]
        );
        assert_eq!(act(&mut session, Event::ChannelOpen { number: 1, label: "ctl".into() }, clock.at(410)), []);
        // From now on a new shape goes at once.
        assert_eq!(
            act(&mut session, Event::Shape { number: 1, shape: shape(3) }, clock.at(500)),
            [ctl(HelperMessage::Shape(shape(3)))]
        );

        // No shape yet: hello and state. No monitor: 0 x 0, and nothing to show (R6).
        let mut session = started(&clock);
        session.handle(ready(1, 0, 0), clock.at(50));
        session.handle(offer(1), clock.at(100));
        session.handle(answer(1, NOON), clock.at(200));
        session.handle(Event::Connected { number: 1, profile: Profile::High }, clock.at(300));
        assert_eq!(
            act(&mut session, Event::ChannelOpen { number: 1, label: "ctl".into() }, clock.at(400)),
            [ctl(hello(0, 0)), ctl(HelperMessage::State(Showing::NoSignal))]
        );
    }

    #[test]
    fn stats_every_second_in_every_state() {
        let clock = Clock::new();
        let still = HelperMessage::Stats { mbps: 0.0, est: 15_000_000, enc_ms: 0.0, fps: 0 };
        // While Offered: no stats.
        let mut session = offered(&clock);
        assert_eq!(act(&mut session, tick(Totals::default()), clock.at(180)), []);
        // Linked at 300 ms: a second later the first is due, but `ctl` isn't open yet.
        session.handle(answer(1, NOON), clock.at(200));
        session.handle(Event::Connected { number: 1, profile: Profile::High }, clock.at(300));
        assert_eq!(session.next_deadline(), Some(clock.instant(1_300)));
        assert_eq!(act(&mut session, tick(Totals::default()), clock.at(1_300)), []);
        session.handle(Event::ChannelOpen { number: 1, label: "ctl".into() }, clock.at(1_400));
        // Then once a second, whatever the video does: no frames still send stats.
        for second in 2..=4 {
            let due = 300 + second * 1_000;
            assert_eq!(session.next_deadline(), Some(clock.instant(due)));
            assert_eq!(act(&mut session, tick(Totals::default()), clock.at(due - 1)), []);
            assert_eq!(act(&mut session, tick(Totals::default()), clock.at(due)), [ctl(still.clone())]);
        }
        // A tick without counters still sends.
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(5_300)), [ctl(still.clone())]);
    }

    #[test]
    fn stats_measure_the_real_second() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        // The first second counts from the link coming up, at 300 ms. Its tick comes late,
        // 1.25 s after: the numbers are per second of the time that really passed.
        let first = Totals { video_bytes: 2_500_000, frames_sent: 75, frames_encoded: 75, encode_us: 150_000, ..Totals::default() };
        assert_eq!(act(&mut session, tick(first), clock.at(1_550)), [stats(16.0, 15_000_000, 2.0, 60)]);
        // The next second counts from that tick, with the newest estimate.
        session.handle(Event::Estimate { number: 1, bps: 20_000_000 }, clock.at(1_600));
        let second = Totals { video_bytes: 5_000_000, frames_sent: 135, frames_encoded: 136, encode_us: 333_000, ..Totals::default() };
        assert_eq!(session.next_deadline(), Some(clock.instant(2_550)));
        assert_eq!(act(&mut session, tick(second), clock.at(2_550)), [stats(20.0, 20_000_000, 3.0, 60)]);
    }

    #[test]
    fn ping_gets_pong_at_once() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        let ping = |id: u64| Event::Phone { number: 1, message: PhoneMessage::Ping { id, t0: 123.5 } };
        // t1 is in ms since the time base, the one the frames' stamps count from.
        assert_eq!(act(&mut session, ping(7), clock.at(2_500)), [ctl(HelperMessage::Pong { id: 7, t1: 2_500.0 })]);
        let at = Now { at: clock.zero + Duration::from_micros(3_000_250), unix: NOON + 3 };
        assert_eq!(act(&mut session, ping(8), at), [ctl(HelperMessage::Pong { id: 8, t1: 3_000.25 })]);
        // Another session's ping isn't answered.
        assert_eq!(act(&mut session, Event::Phone { number: 2, message: PhoneMessage::Ping { id: 9, t0: 1.0 } }, clock.at(3_100)), []);
    }

    #[test]
    fn keyframes_at_most_every_500_ms_and_none_lost() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        // The first second's stats, so that the next stats are due at 2.3 s.
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(1_300)).len(), 1);
        let wanted = Event::KeyframeWanted { number: 1 };
        assert_eq!(act(&mut session, wanted.clone(), clock.at(1_400)), [video(VideoOrder::ForceKey)]);
        // Asked for again inside 500 ms: held, not lost.
        assert_eq!(act(&mut session, wanted.clone(), clock.at(1_500)), []);
        assert_eq!(act(&mut session, wanted.clone(), clock.at(1_600)), []);
        assert_eq!(session.next_deadline(), Some(clock.instant(1_900)));
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(1_899)), []);
        // Made once the gap is over: one for the two requests.
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(1_900)), [video(VideoOrder::ForceKey)]);
        assert_eq!(session.next_deadline(), Some(clock.instant(2_300)));
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(2_000)), []);
        // A request once the gap is over goes at once.
        assert_eq!(act(&mut session, wanted, clock.at(2_400)), [video(VideoOrder::ForceKey)]);
    }

    #[test]
    fn bitrate_follows_the_estimate_but_not_on_a_still_screen() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        let estimate = |bps: u64| Event::Estimate { number: 1, bps };
        // Before a second was measured, nothing is known to be sent: the encoder is left alone.
        assert_eq!(act(&mut session, estimate(30_000_000), clock.at(500)), []);
        // A still screen: 0.4 Mb/s goes out, far under the target, so the estimate's
        // wandering doesn't reach the encoder (R19).
        assert_eq!(act(&mut session, tick(bytes(50_000)), clock.at(1_300)), [stats(0.4, 30_000_000, 0.0, 0)]);
        assert_eq!(act(&mut session, estimate(30_000_000), clock.at(1_400)), []);
        // The picture moves: 24 Mb/s goes out. The next second's tick gives the encoder the
        // target for the estimate, without a new estimate: 85 % of 30 Mb/s.
        assert_eq!(
            act(&mut session, tick(bytes(3_050_000)), clock.at(2_300)),
            [stats(24.0, 30_000_000, 0.0, 0), video(VideoOrder::SetBitrate(25_500_000))]
        );
        // At most once a second.
        assert_eq!(act(&mut session, estimate(40_000_000), clock.at(2_800)), []);
        assert_eq!(
            act(&mut session, tick(bytes(6_050_000)), clock.at(3_300)),
            [stats(24.0, 40_000_000, 0.0, 0), video(VideoOrder::SetBitrate(34_000_000))]
        );
        // A move under 250 kb/s isn't worth a change.
        assert_eq!(act(&mut session, estimate(40_200_000), clock.at(4_400)), []);
    }

    #[test]
    fn a_refused_bitrate_corrects_the_target() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        assert_eq!(act(&mut session, tick(bytes(3_000_000)), clock.at(1_300)).len(), 1);
        let estimate = |bps: u64| Event::Estimate { number: 1, bps };
        assert_eq!(act(&mut session, estimate(30_000_000), clock.at(1_400)), [video(VideoOrder::SetBitrate(25_500_000))]);
        // The encoder refused it, and stays at 12.75 Mb/s.
        let refused = Event::Bitrate { number: 1, in_force: 12_750_000, refused: true };
        assert_eq!(split(session.handle(refused, clock.at(1_450))), (vec![], vec!["bitrate_refused".into()]));
        // The next try waits for its second, then asks again from the bitrate in force.
        assert_eq!(act(&mut session, estimate(30_000_000), clock.at(2_000)), []);
        assert_eq!(act(&mut session, estimate(30_000_000), clock.at(2_400)), [video(VideoOrder::SetBitrate(25_500_000))]);
        // Taken this time: nothing to log.
        let taken = Event::Bitrate { number: 1, in_force: 25_500_000, refused: false };
        assert_eq!(split(session.handle(taken, clock.at(2_450))), (vec![], vec![]));
        // A move of under 250 kb/s from the bitrate in force asks for nothing.
        assert_eq!(act(&mut session, estimate(30_200_000), clock.at(3_500)), []);
    }

    #[test]
    fn a_429_on_the_offer_stops_the_budget() {
        let clock = Clock::new();
        let handed_over = |clock: &Clock| {
            let mut session = started(clock);
            session.handle(ready(1, WIDTH, HEIGHT), clock.at(50));
            assert_eq!(act(&mut session, offer(1), clock.at(100))[1], Action::SaveCounts(counts(1)));
            session
        };
        let limited = |kind: LimitKind| Event::Published { number: 1, outcome: Err(PublishFailure::Limited(kind)) };

        // The daily limit: saved, and it holds until UTC midnight. The session ends.
        let mut session = handed_over(&clock);
        let stopped = Counts { day: DAY, sent: 1, stopped_day: Some(DAY) };
        assert_eq!(
            split(session.handle(limited(LimitKind::Daily), clock.at(500))),
            (
                vec![Action::SaveCounts(stopped.clone()), Action::CloseLink { number: 1 }, Action::StopVideo { number: 1 }],
                vec!["publish_failed daily_limit".into()]
            )
        );
        assert_eq!(logs(&mut session, Event::Start { sid: sid(2), t: NOON + 1 }, clock.at(1_000)), ["start_held daily_limit"]);

        // The short-term limit: not saved; it holds 60 s.
        let mut session = handed_over(&clock);
        assert_eq!(
            act(&mut session, limited(LimitKind::Rate), clock.at(500)),
            [Action::SaveCounts(counts(1)), Action::CloseLink { number: 1 }, Action::StopVideo { number: 1 }]
        );
        assert_eq!(logs(&mut session, Event::Start { sid: sid(2), t: NOON + 59 }, clock.at(59_000)), ["start_held rate_limit"]);
        let actions = act(&mut session, Event::Start { sid: sid(2), t: NOON + 60 }, clock.at(60_000));
        assert_eq!(actions[1], Action::StartVideo { number: 2, locked: false });
        // A 429 for an older session still stops the budget, and leaves the new one be.
        assert_eq!(act(&mut session, limited(LimitKind::Daily), clock.at(61_000)), [Action::SaveCounts(stopped)]);
        assert_eq!(session.next_deadline(), Some(clock.instant(66_000)));
        // But its offer doesn't go out: it ends without a word.
        assert_eq!(act(&mut session, ready(2, WIDTH, HEIGHT), clock.at(61_100)), []);
        assert_eq!(
            split(session.handle(offer(2), clock.at(61_200))),
            (
                vec![Action::CloseLink { number: 2 }, Action::StopVideo { number: 2 }],
                vec!["offer_held daily_limit".into()]
            )
        );
        assert_eq!(session.next_deadline(), None);
    }

    // Task 20: the ends.

    /// Another made-up picture size.
    const NEW_WIDTH: u32 = 1000;
    const NEW_HEIGHT: u32 = 640;

    fn bye(reason: ByeReason) -> Action {
        ctl(HelperMessage::Bye(reason))
    }

    fn phone(message: PhoneMessage) -> Event {
        Event::Phone { number: 1, message }
    }

    fn capture(showing: Showing) -> Event {
        Event::Capture { number: 1, showing }
    }

    fn ctl_open(number: u64) -> Event {
        Event::ChannelOpen { number, label: "ctl".into() }
    }

    #[test]
    fn the_newest_start_wins_with_bye_replaced() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        let (actions, lines) = split(session.handle(Event::Start { sid: sid(2), t: NOON + 1 }, clock.at(1_000)));
        assert_eq!(
            actions,
            [
                bye(ByeReason::Replaced),
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                Action::KeepAwake(false),
                Action::SaveNewestT(Some(NOON + 1)),
                Action::StartVideo { number: 2, locked: false },
                Action::StartLink { number: 2, outside: None },
                Action::Tray(view(Icon::Idle, "Ready")),
            ]
        );
        assert_eq!(lines, ["ended replaced", "start"]);
        // The old session's last words change nothing.
        for event in [
            Event::LinkClosed { number: 1, reason: CloseReason::Asked },
            phone(PhoneMessage::Ping { id: 1, t0: 1.0 }),
            Event::VideoFailed { number: 1 },
            capture(Showing::NoSignal),
        ] {
            assert_eq!(split(session.handle(event, clock.at(1_100))), (vec![], vec![]));
        }
        // The new one runs: its wait counts from its own start.
        assert_eq!(session.next_deadline(), Some(clock.instant(7_000)));

        // Linked, `ctl` not open yet: no bye; the rest the same.
        let mut session = live(&clock);
        let actions = act(&mut session, Event::Start { sid: sid(2), t: NOON + 1 }, clock.at(1_000));
        assert_eq!(actions[..3], [Action::CloseLink { number: 1 }, Action::StopVideo { number: 1 }, Action::KeepAwake(false)]);

        // Still offered: the link and the video go; nothing was kept awake.
        let mut session = offered(&clock);
        assert_eq!(
            act(&mut session, Event::Start { sid: sid(2), t: NOON + 1 }, clock.at(1_000)),
            [
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                Action::SaveNewestT(Some(NOON + 1)),
                Action::StartVideo { number: 2, locked: false },
                Action::StartLink { number: 2, outside: None },
            ]
        );
    }

    #[test]
    fn the_cap_is_checked_before_ending_a_session() {
        let clock = Clock::new();
        // The day's last message goes on session 1's offer.
        let mut session = new_session(&clock, counts(DAILY_CAP - 1));
        session.handle(Event::Start { sid: sid(1), t: NOON }, clock.at(0));
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(50));
        assert_eq!(act(&mut session, offer(1), clock.at(100))[1], Action::SaveCounts(counts(DAILY_CAP)));
        session.handle(answer(1, NOON), clock.at(200));
        session.handle(Event::Connected { number: 1, profile: Profile::High }, clock.at(300));
        session.handle(ctl_open(1), clock.at(400));
        // A newer start is held, and the session being watched goes on as it was.
        let start = Event::Start { sid: sid(2), t: NOON + 1 };
        assert_eq!(split(session.handle(start, clock.at(1_000))), (vec![], vec!["start_held cap".into()]));
        assert_eq!(session.tray_view(), view(Icon::Watching, "Someone is watching"));
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(1_300)), [stats(0.0, 15_000_000, 0.0, 0)]);
        // The held start wasn't remembered: on the next UTC day the same sid starts.
        let next_day = 86_400_000;
        let actions = act(&mut session, Event::Start { sid: sid(2), t: NOON + 86_400 }, clock.at(next_day));
        assert_eq!(actions[0], bye(ByeReason::Replaced));
        assert_eq!(actions[5], Action::StartVideo { number: 2, locked: false });
    }

    #[test]
    fn lock_and_unlock() {
        let clock = Clock::new();
        let locked_view = view(Icon::Paused, "PC locked");
        let mut session = watched(&clock);
        // Windows takes the capture away as it locks, often before the lock's notice comes.
        assert_eq!(act(&mut session, capture(Showing::NoSignal), clock.at(900)), [ctl(HelperMessage::State(Showing::NoSignal))]);
        assert_eq!(
            act(&mut session, Event::Locked(true), clock.at(1_000)),
            [video(VideoOrder::Locked(true)), ctl(HelperMessage::State(Showing::Locked)), Action::Tray(locked_view.clone())]
        );
        // Said once.
        assert_eq!(act(&mut session, Event::Locked(true), clock.at(1_100)), []);
        // While locked the page hears `locked` whatever the capture says, and stats go on.
        assert_eq!(act(&mut session, capture(Showing::Secure), clock.at(1_200)), []);
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(1_300)), [stats(0.0, 15_000_000, 0.0, 0)]);
        // Unlocked: live. What the capture said around the lock was the lock's doing; the
        // video tells any real trouble afresh, after its 2 s grace (R26).
        assert_eq!(
            act(&mut session, Event::Locked(false), clock.at(2_000)),
            [
                video(VideoOrder::Locked(false)),
                ctl(HelperMessage::State(Showing::Live)),
                Action::Tray(view(Icon::Watching, "Someone is watching")),
            ]
        );
        assert_eq!(act(&mut session, capture(Showing::Live), clock.at(2_100)), []);
        assert_eq!(act(&mut session, capture(Showing::Secure), clock.at(4_100)), [ctl(HelperMessage::State(Showing::Secure))]);
        assert_eq!(act(&mut session, capture(Showing::Live), clock.at(4_200)), [ctl(HelperMessage::State(Showing::Live))]);

        // While offered the video is told, and the tray stays as it is.
        let mut session = offered(&clock);
        assert_eq!(act(&mut session, Event::Locked(true), clock.at(180)), [video(VideoOrder::Locked(true))]);
        // Linked while locked: the tray says so from the start.
        session.handle(answer(1, NOON), clock.at(200));
        let actions = act(&mut session, Event::Connected { number: 1, profile: Profile::High }, clock.at(300));
        assert_eq!(actions.last(), Some(&Action::Tray(locked_view)));

        // With no session the lock is only kept, for the next start.
        let mut session = new_session(&clock, Counts::default());
        assert_eq!(act(&mut session, Event::Locked(true), clock.at(0)), []);
        assert_eq!(session.tray_view(), view(Icon::Idle, "Ready"));
        let actions = act(&mut session, Event::Start { sid: sid(1), t: NOON }, clock.at(0));
        assert_eq!(actions[1], Action::StartVideo { number: 1, locked: true });
    }

    #[test]
    fn a_start_while_locked_says_locked_first() {
        let clock = Clock::new();
        // Locked when the helper started, as Windows said then.
        let mut session =
            Session::new(config(&clock), true, true, Remembered::new(None, PROCESS_START), Budget::new(Counts::default()));
        let actions = act(&mut session, Event::Start { sid: sid(1), t: NOON }, clock.at(0));
        assert_eq!(actions[1], Action::StartVideo { number: 1, locked: true });
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(50));
        session.handle(offer(1), clock.at(100));
        session.handle(answer(1, NOON), clock.at(200));
        assert_eq!(
            act(&mut session, Event::Connected { number: 1, profile: Profile::High }, clock.at(300)),
            [
                Action::BeginVideo { number: 1, profile: Profile::High },
                Action::KeepAwake(true),
                Action::Notify,
                Action::Tray(view(Icon::Paused, "PC locked")),
            ]
        );
        // The page hears `locked` straight after hello, before any picture.
        session.handle(Event::Shape { number: 1, shape: shape(1) }, clock.at(350));
        assert_eq!(
            act(&mut session, ctl_open(1), clock.at(400)),
            [
                ctl(hello(WIDTH, HEIGHT)),
                ctl(HelperMessage::State(Showing::Locked)),
                ctl(HelperMessage::Shape(shape(1))),
            ]
        );
    }

    #[test]
    fn capture_lost_and_back() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        assert_eq!(act(&mut session, capture(Showing::NoSignal), clock.at(1_000)), [ctl(HelperMessage::State(Showing::NoSignal))]);
        assert_eq!(act(&mut session, capture(Showing::NoSignal), clock.at(1_100)), []);
        assert_eq!(act(&mut session, capture(Showing::Secure), clock.at(1_200)), [ctl(HelperMessage::State(Showing::Secure))]);
        assert_eq!(act(&mut session, capture(Showing::Live), clock.at(1_250)), [ctl(HelperMessage::State(Showing::Live))]);
        // Someone is still watching, whatever the picture shows.
        assert_eq!(session.tray_view(), view(Icon::Watching, "Someone is watching"));

        // Before `ctl` opens only the newest is kept, and it follows hello.
        let mut session = live(&clock);
        assert_eq!(act(&mut session, capture(Showing::Secure), clock.at(340)), []);
        assert_eq!(act(&mut session, capture(Showing::NoSignal), clock.at(350)), []);
        assert_eq!(
            act(&mut session, ctl_open(1), clock.at(400)),
            [ctl(hello(WIDTH, HEIGHT)), ctl(HelperMessage::State(Showing::NoSignal))]
        );
    }

    #[test]
    fn pause_and_resume() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        assert_eq!(
            act(&mut session, phone(PhoneMessage::Pause), clock.at(1_000)),
            [video(VideoOrder::Pause), Action::Tray(view(Icon::Paused, "Paused"))]
        );
        assert_eq!(act(&mut session, phone(PhoneMessage::Pause), clock.at(1_100)), []);
        // Paused is still live: the stats go on.
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(1_300)), [stats(0.0, 15_000_000, 0.0, 0)]);
        assert_eq!(
            act(&mut session, phone(PhoneMessage::Resume), clock.at(30_000)),
            [video(VideoOrder::Resume), Action::Tray(view(Icon::Watching, "Someone is watching"))]
        );
        assert_eq!(act(&mut session, phone(PhoneMessage::Resume), clock.at(30_100)), []);
        // The pause limit went with the pause.
        assert_eq!(session.next_deadline(), Some(clock.instant(2_300)));
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(61_000)), [stats(0.0, 15_000_000, 0.0, 0)]);

        // The lock comes first in the tray.
        let mut session = watched(&clock);
        session.handle(Event::Locked(true), clock.at(500));
        assert_eq!(act(&mut session, phone(PhoneMessage::Pause), clock.at(1_000)), [video(VideoOrder::Pause)]);
        assert_eq!(session.tray_view(), view(Icon::Paused, "PC locked"));
        let actions = act(&mut session, Event::Locked(false), clock.at(1_100));
        assert_eq!(actions.last(), Some(&Action::Tray(view(Icon::Paused, "Paused"))));
    }

    #[test]
    fn paused_too_long_ends_with_hidden() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        session.handle(phone(PhoneMessage::Pause), clock.at(1_000));
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(60_999)), [stats(0.0, 15_000_000, 0.0, 0)]);
        assert_eq!(session.next_deadline(), Some(clock.instant(61_000)));
        let (actions, lines) = split(session.handle(Event::Tick { totals: None }, clock.at(61_000)));
        assert_eq!(
            actions,
            [
                bye(ByeReason::Hidden),
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                Action::KeepAwake(false),
                Action::Tray(view(Icon::Idle, "Ready")),
            ]
        );
        assert_eq!(lines, ["ended hidden"]);
        assert_eq!(session.next_deadline(), None);
    }

    #[test]
    fn pairing_changed_mid_session() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        let (actions, lines) = split(session.handle(Event::PairingChanged { paired: false, bond: None, allow: false }, clock.at(1_000)));
        assert_eq!(
            actions,
            [
                bye(ByeReason::Unpaired),
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                Action::KeepAwake(false),
                Action::SaveNewestT(None),
                Action::Tray(view(Icon::NotPaired, "Not paired")),
            ]
        );
        assert_eq!(lines, ["ended unpaired", "pairing_changed"]);
        assert_eq!(logs(&mut session, Event::Start { sid: sid(2), t: NOON + 1 }, clock.at(1_100)), ["start_refused not_paired"]);
        // A new pairing. The old phone's starts are forgotten, so the new one's may begin anywhere.
        assert_eq!(
            act(&mut session, Event::PairingChanged { paired: true, bond: None, allow: false }, clock.at(2_000)),
            [Action::SaveNewestT(None), Action::Tray(view(Icon::Idle, "Ready"))]
        );
        let actions = act(&mut session, Event::Start { sid: sid(1), t: NOON }, clock.at(2_000));
        assert_eq!(actions[1], Action::StartVideo { number: 2, locked: false });

        // While offered: closed without a word to the phone.
        let mut session = offered(&clock);
        assert_eq!(
            act(&mut session, Event::PairingChanged { paired: true, bond: None, allow: false }, clock.at(1_000)),
            [Action::CloseLink { number: 1 }, Action::StopVideo { number: 1 }, Action::SaveNewestT(None)]
        );
        // A problem in the tray goes with the old pairing.
        let mut session = started(&clock);
        session.handle(Event::VideoNoEncoder { number: 1 }, clock.at(100));
        assert_eq!(
            act(&mut session, Event::PairingChanged { paired: true, bond: None, allow: false }, clock.at(1_000)),
            [Action::SaveNewestT(None), Action::Tray(view(Icon::Idle, "Ready"))]
        );
    }

    #[test]
    fn an_encoder_failure_mid_session_says_error() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        let (actions, lines) = split(session.handle(Event::VideoFailed { number: 1 }, clock.at(5_000)));
        assert_eq!(
            actions,
            [
                bye(ByeReason::Error),
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                Action::KeepAwake(false),
                Action::Tray(view(Icon::Error, "The picture failed")),
            ]
        );
        assert_eq!(lines, ["ended error"]);
        assert_eq!(session.next_deadline(), None);
        // The tray shows it until a session links again.
        session.handle(Event::Start { sid: sid(2), t: NOON + 6 }, clock.at(6_000));
        assert_eq!(session.tray_view(), view(Icon::Error, "The picture failed"));
    }

    #[test]
    fn an_encoder_failure_before_ctl_waits_for_it() {
        let clock = Clock::new();
        let failed = view(Icon::Error, "The picture failed");
        // Linked, `ctl` not open yet: the video stops now; the bye waits for `ctl`.
        let mut session = live(&clock);
        assert_eq!(
            act(&mut session, Event::VideoFailed { number: 1 }, clock.at(350)),
            [Action::StopVideo { number: 1 }, Action::KeepAwake(false), Action::Tray(failed.clone())]
        );
        assert_eq!(act(&mut session, Event::Shape { number: 1, shape: shape(1) }, clock.at(360)), []);
        let (actions, lines) = split(session.handle(ctl_open(1), clock.at(400)));
        assert_eq!(actions, [bye(ByeReason::Error), Action::CloseLink { number: 1 }]);
        assert_eq!(lines, ["ended error"]);
        assert_eq!(session.next_deadline(), None);

        // The offer is out and the link not up yet: the bye waits for the link, then for `ctl`.
        let mut session = offered(&clock);
        assert_eq!(
            act(&mut session, Event::VideoFailed { number: 1 }, clock.at(180)),
            [Action::StopVideo { number: 1 }, Action::Tray(failed.clone())]
        );
        assert_eq!(act(&mut session, answer(1, NOON), clock.at(200)), [Action::ApplyAnswer { number: 1, sdp: ANSWER.into() }]);
        // Linked: no picture to begin, nothing to keep awake, no notice, no stats.
        assert_eq!(act(&mut session, Event::Connected { number: 1, profile: Profile::High }, clock.at(300)), []);
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(1_300)), []);
        assert_eq!(act(&mut session, ctl_open(1), clock.at(1_400)), [bye(ByeReason::Error), Action::CloseLink { number: 1 }]);

        // `ctl` never opens: 5 s after the failure the link is closed without it.
        let mut session = live(&clock);
        session.handle(Event::VideoFailed { number: 1 }, clock.at(350));
        assert_eq!(session.next_deadline(), Some(clock.instant(5_350)));
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(5_349)), []);
        assert_eq!(
            split(session.handle(Event::Tick { totals: None }, clock.at(5_350))),
            (vec![Action::CloseLink { number: 1 }], vec!["ended error".into()])
        );
        assert_eq!(session.tray_view(), failed);
    }

    #[test]
    fn silent_and_hung_up_end_the_session() {
        let clock = Clock::new();
        let failed = || CloseReason::Failed("a reason".into());
        for (reason, why) in [(CloseReason::Silent, "silent"), (CloseReason::HungUp, "hung_up"), (failed(), "failed")] {
            let mut session = watched(&clock);
            let (actions, lines) = split(session.handle(Event::LinkClosed { number: 1, reason }, clock.at(21_000)));
            assert_eq!(
                actions,
                [Action::StopVideo { number: 1 }, Action::KeepAwake(false), Action::Tray(view(Icon::Idle, "Ready"))]
            );
            assert_eq!(lines, [format!("link_closed {why}")]);
            assert_eq!(session.next_deadline(), None);
        }
        // The failure's text goes to the log, which scrubs it.
        let mut session = watched(&clock);
        let line = LogLine {
            event: "link_closed",
            fields: vec![("session", 1u64.into()), ("why", "failed".into()), ("text", "a reason".into())],
        };
        assert!(session.handle(Event::LinkClosed { number: 1, reason: failed() }, clock.at(1_000)).contains(&Action::Log(line)));

        // While offered: the video stops; the phone hears nothing more.
        let mut session = offered(&clock);
        session.handle(answer(1, NOON), clock.at(200));
        assert_eq!(act(&mut session, Event::LinkClosed { number: 1, reason: failed() }, clock.at(5_000)), [Action::StopVideo { number: 1 }]);
        assert_eq!(session.next_deadline(), None);

        // The close the session asked for comes back after it ended: nothing to do.
        let mut session = watched(&clock);
        session.handle(Event::StopWatching, clock.at(1_000));
        let closed = Event::LinkClosed { number: 1, reason: CloseReason::Asked };
        assert_eq!(split(session.handle(closed, clock.at(1_100))), (vec![], vec![]));
    }

    #[test]
    fn the_phones_bye_ends_it() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        let (actions, lines) = split(session.handle(phone(PhoneMessage::Bye("closed".into())), clock.at(1_000)));
        assert_eq!(
            actions,
            [
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                Action::KeepAwake(false),
                Action::Tray(view(Icon::Idle, "Ready")),
            ]
        );
        assert_eq!(lines, ["phone_bye closed"]);
        assert_eq!(session.next_deadline(), None);
        // The next start goes as usual.
        assert_eq!(
            act(&mut session, Event::Start { sid: sid(2), t: NOON + 2 }, clock.at(2_000)),
            [
                Action::SaveNewestT(Some(NOON + 2)),
                Action::StartVideo { number: 2, locked: false },
                Action::StartLink { number: 2, outside: None },
            ]
        );
    }

    #[test]
    fn stop_watching() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        let (actions, lines) = split(session.handle(Event::StopWatching, clock.at(1_000)));
        assert_eq!(
            actions,
            [
                bye(ByeReason::Stopped),
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                Action::KeepAwake(false),
                Action::Tray(view(Icon::Idle, "Ready")),
            ]
        );
        assert_eq!(lines, ["ended stopped"]);
        // Offered: closed without a word to the phone.
        let mut session = offered(&clock);
        assert_eq!(act(&mut session, Event::StopWatching, clock.at(1_000)), [Action::CloseLink { number: 1 }, Action::StopVideo { number: 1 }]);
        assert_eq!(session.next_deadline(), None);
        // Nothing running: nothing to do.
        assert_eq!(split(session.handle(Event::StopWatching, clock.at(1_100))), (vec![], vec![]));
    }

    #[test]
    fn quit_says_bye_and_exits() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        let (actions, lines) = split(session.handle(Event::Quit, clock.at(1_000)));
        assert_eq!(
            actions,
            [
                bye(ByeReason::Quit),
                Action::CloseLink { number: 1 },
                Action::StopVideo { number: 1 },
                Action::KeepAwake(false),
                Action::Exit,
            ]
        );
        assert_eq!(lines, ["ended quit"]);
        // Offered: the link and the video go first.
        let mut session = offered(&clock);
        assert_eq!(
            act(&mut session, Event::Quit, clock.at(1_000)),
            [Action::CloseLink { number: 1 }, Action::StopVideo { number: 1 }, Action::Exit]
        );
        // Nothing running.
        let mut session = new_session(&clock, Counts::default());
        assert_eq!(split(session.handle(Event::Quit, clock.at(0))), (vec![Action::Exit], vec![]));
    }

    #[test]
    fn newest_t_survives_a_restart() {
        let clock = Clock::new();
        // The phone's clock runs 20 s ahead. The first run accepts its start and saves its t.
        let mut first = new_session(&clock, Counts::default());
        let actions = act(&mut first, Event::Start { sid: sid(1), t: NOON + 20 }, clock.at(0));
        assert_eq!(actions[0], Action::SaveNewestT(Some(NOON + 20)));
        // The helper starts again 10 s later and loads it. A start the phone made before the
        // accepted one is refused, though this run never saw its sid; so is the same one again.
        let remembered = Remembered::new(Some(NOON + 20), NOON + 10);
        let mut second = Session::new(config(&clock), true, false, remembered, Budget::new(Counts::default()));
        assert_eq!(logs(&mut second, Event::Start { sid: sid(7), t: NOON + 15 }, clock.at(12_000)), ["start_refused not_newer"]);
        assert_eq!(logs(&mut second, Event::Start { sid: sid(1), t: NOON + 20 }, clock.at(12_000)), ["start_refused not_newer"]);
        // A newer one is accepted, and saved.
        let actions = act(&mut second, Event::Start { sid: sid(2), t: NOON + 21 }, clock.at(12_000));
        assert_eq!(actions[0], Action::SaveNewestT(Some(NOON + 21)));
    }

    #[test]
    fn a_new_size_sends_a_new_hello() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        assert_eq!(act(&mut session, ready(1, NEW_WIDTH, NEW_HEIGHT), clock.at(1_000)), [ctl(hello(NEW_WIDTH, NEW_HEIGHT))]);
        assert_eq!(act(&mut session, ready(1, NEW_WIDTH, NEW_HEIGHT), clock.at(1_100)), []);
        let hdr = Event::VideoReady { number: 1, width: NEW_WIDTH, height: NEW_HEIGHT, hdr: true };
        assert_eq!(
            act(&mut session, hdr, clock.at(1_200)),
            [ctl(HelperMessage::Hello { w: NEW_WIDTH, h: NEW_HEIGHT, fps: 60, src: Src::Pattern, hdr: true, ver: "0.1.0" })]
        );

        // No monitor at the start, then one: the size from the video's Ready, the picture
        // from its capture (R6).
        let mut session = started(&clock);
        session.handle(ready(1, 0, 0), clock.at(50));
        session.handle(offer(1), clock.at(100));
        session.handle(answer(1, NOON), clock.at(200));
        session.handle(Event::Connected { number: 1, profile: Profile::High }, clock.at(300));
        session.handle(ctl_open(1), clock.at(400));
        assert_eq!(act(&mut session, ready(1, WIDTH, HEIGHT), clock.at(3_000)), [ctl(hello(WIDTH, HEIGHT))]);
        assert_eq!(act(&mut session, capture(Showing::Live), clock.at(3_100)), [ctl(HelperMessage::State(Showing::Live))]);

        // A new size before `ctl` opens: the first hello has it.
        let mut session = live(&clock);
        assert_eq!(act(&mut session, ready(1, NEW_WIDTH, NEW_HEIGHT), clock.at(350)), []);
        assert_eq!(act(&mut session, ctl_open(1), clock.at(400))[0], ctl(hello(NEW_WIDTH, NEW_HEIGHT)));
    }

    // ---- Control: the helper's rows of the design's "State changes" ------------------------

    fn bonded() -> ControlSetup {
        ControlSetup { elevated: false, bonded: true, allow: true }
    }

    fn hello_ctl(w: u32, h: u32) -> HelperMessage {
        HelperMessage::HelloCtl { w, h, fps: 60, src: Src::Pattern, hdr: false, ver: "0.1.0" }
    }

    fn ctl_state(bonded: bool, allow: bool) -> Action {
        ctl(HelperMessage::CtlState { bonded, allow })
    }

    fn ask(a: u16) -> Event {
        phone(PhoneMessage::CtlAsk { a, want: Can::ALL })
    }

    fn input(order: InputOrder) -> Action {
        Action::Input { number: 1, order }
    }

    fn give_back(g: u64) -> Action {
        Action::Hotkey(HotkeyOrder::GiveBack { g })
    }

    fn on(g: u64, e: u16, r: OnReason) -> Action {
        ctl(HelperMessage::Control(ControlNow::On { g, e, r }))
    }

    fn off(g: u64, r: OffReason) -> Action {
        ctl(HelperMessage::Control(ControlNow::Off { g, r }))
    }

    fn no(a: u16, r: CtlNo) -> Action {
        ctl(HelperMessage::CtlNo { a, r })
    }

    /// What a grant's end gives, after the input thread's release with `trigger` (none when the
    /// input thread ended it itself): `control` off with `reason` (none at the link's end), `inp`
    /// closed, the hotkey given back.
    fn ended(g: u64, trigger: Option<Trigger>, reason: Option<OffReason>) -> Vec<Action> {
        let mut out: Vec<Action> = trigger.into_iter().map(|trigger| input(InputOrder::End(trigger))).collect();
        out.extend(reason.map(|reason| off(g, reason)));
        out.extend([Action::CloseInp { number: 1, g }, give_back(g)]);
        out
    }

    /// Session 1 watched from a build that speaks control, with this bond and tick.
    fn watched_with(clock: &Clock, setup: ControlSetup) -> Session {
        let mut session = live(clock);
        session.enable_control(setup);
        session.handle(ctl_open(1), clock.at(400));
        session
    }

    /// Session 1 with grant 1 on, asked at 1 s and set up by 1.1 s.
    fn controlled(clock: &Clock) -> Session {
        let mut session = watched_with(clock, bonded());
        session.handle(ask(1), clock.at(1_000));
        session.handle(Event::SelfChecked { g: 1, result: Ok(Some(500)) }, clock.at(1_020));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(1_040));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Secure, missing: Forms::NONE }, clock.at(1_050));
        session.handle(Event::InpAdded { number: 1, g: 1, added: true }, clock.at(1_100));
        assert_eq!(session.control_view().and_then(|view| view.since), Some(NOON + 1));
        session
    }

    #[test]
    fn a_build_that_speaks_control_says_ctl_in_hello_then_ctl_state() {
        let clock = Clock::new();
        let mut session = live(&clock);
        session.enable_control(ControlSetup { elevated: false, bonded: true, allow: false });
        assert_eq!(
            act(&mut session, ctl_open(1), clock.at(400)),
            [ctl(hello_ctl(WIDTH, HEIGHT)), ctl_state(true, false), ctl(HelperMessage::State(Showing::Live))]
        );
        // A new size: the hello says ctl too.
        assert_eq!(act(&mut session, ready(1, NEW_WIDTH, NEW_HEIGHT), clock.at(1_000)), [ctl(hello_ctl(NEW_WIDTH, NEW_HEIGHT))]);
        // The tick at the PC: the page hears it.
        assert_eq!(act(&mut session, Event::AllowControl { on: true }, clock.at(2_000)), [ctl_state(true, true)]);
    }

    #[test]
    fn a_session_without_control_ignores_controls_messages_and_events() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        assert_eq!(session.control_view(), None);
        for event in [
            ask(1),
            phone(PhoneMessage::CtlEnd),
            phone(PhoneMessage::LockPc),
            Event::AllowControl { on: false },
            Event::StopControl(StopBy::Hotkey),
            Event::SessionAway,
            Event::SelfChecked { g: 1, result: Ok(None) },
            Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: Forms::NONE },
            Event::InpAdded { number: 1, g: 1, added: true },
            Event::InputEnded { g: 1, why: InputEnd::Protocol },
        ] {
            assert_eq!(session.handle(event.clone(), clock.at(1_000)), [], "{event:?}");
        }
    }

    #[test]
    fn live_an_ask_is_granted_through_the_three_results() {
        let clock = Clock::new();
        let mut session = watched_with(&clock, bonded());
        let (actions, lines) = split(session.handle(ask(1), clock.at(1_000)));
        assert_eq!(actions, [Action::PublishGrant(1), input(InputOrder::SelfCheck { g: 1, w: WIDTH, h: HEIGHT })]);
        assert_eq!(lines, ["ctl_asked"]);
        assert_eq!(
            act(&mut session, Event::SelfChecked { g: 1, result: Ok(Some(500)) }, clock.at(1_020)),
            [Action::Hotkey(HotkeyOrder::Register { g: 1, desk: StopDesk::Normal, again: false })]
        );
        assert_eq!(
            act(&mut session, Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(1_040)),
            [Action::Hotkey(HotkeyOrder::Register { g: 1, desk: StopDesk::Secure, again: false }), Action::AddInp { number: 1, g: 1 }]
        );
        let (actions, lines) = split(session.handle(Event::InpAdded { number: 1, g: 1, added: true }, clock.at(1_100)));
        // Step 6 of the grant's flow: the red icon and the notice, then `grant`.
        assert_eq!(
            actions,
            [
                in_control(),
                Action::NotifyControl,
                ctl(HelperMessage::Grant { a: 1, g: 1, can: Can::ALL, dbl: Some(500) }),
                input(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 1, w: WIDTH, h: HEIGHT, quiet: Duration::ZERO }),
                on(1, 1, OnReason::Granted),
            ]
        );
        assert_eq!(lines, ["ctl_granted", "control"]);
    }

    /// The tray while grant 1, given at NOON + 1 s, stands.
    fn in_control() -> Action {
        Action::Tray(view(Icon::Controlled, "Phone in control since 14:02"))
    }

    /// The tray once a grant ends and viewing goes on.
    fn watching_again() -> Action {
        Action::Tray(view(Icon::Watching, "Someone is watching"))
    }

    #[test]
    fn the_tray_shows_the_phone_in_control_while_the_grant_stands() {
        let clock = Clock::new();
        let mut session = controlled(&clock);
        assert_eq!(session.tray_view(), view(Icon::Controlled, "Phone in control since 14:02"));
        // Suspended counts as live: the icon stays red, and the tray isn't told again.
        let actions = act(&mut session, capture(Showing::NoSignal), clock.at(2_000));
        assert!(!actions.iter().any(|action| matches!(action, Action::Tray(_))), "{actions:?}");
        assert_eq!(session.tray_view(), view(Icon::Controlled, "Phone in control since 14:02"));
        // Back, then a new size: the time is still the grant's, not the epoch's.
        session.handle(capture(Showing::Live), clock.at(125_000));
        let actions = act(&mut session, ready(1, NEW_WIDTH, NEW_HEIGHT), clock.at(126_000));
        assert!(!actions.iter().any(|action| matches!(action, Action::Tray(_))), "{actions:?}");
        // The grant ends, viewing goes on.
        assert_eq!(act(&mut session, phone(PhoneMessage::CtlEnd), clock.at(127_000)).last(), Some(&watching_again()));
        // A later grant shows its own time.
        session.handle(ask(2), clock.at(180_000));
        session.handle(Event::SelfChecked { g: 2, result: Ok(None) }, clock.at(180_020));
        session.handle(Event::HotkeyRegistered { g: 2, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(180_040));
        let actions = act(&mut session, Event::InpAdded { number: 1, g: 2, added: true }, clock.at(180_100));
        assert_eq!(actions.first(), Some(&Action::Tray(view(Icon::Controlled, "Phone in control since 14:05"))));
        assert_eq!(actions.iter().filter(|action| matches!(action, Action::Tray(_))).count(), 1);
    }

    #[test]
    fn the_tray_says_why_control_is_off() {
        let clock = Clock::new();
        let elevated = ControlSetup { elevated: true, ..bonded() };
        // Started as administrator: said while ready and while watching, for the whole run.
        let mut session = new_session(&clock, counts(0));
        session.enable_control(elevated);
        assert_eq!(session.tray_view(), view(Icon::Idle, ELEVATED_STATUS));
        let mut session = watched_with(&clock, elevated);
        assert_eq!(session.tray_view(), view(Icon::Watching, ELEVATED_STATUS));
        // A lock and a pause say so first, then the words come back.
        session.handle(Event::Locked(true), clock.at(500));
        assert_eq!(session.tray_view(), view(Icon::Paused, "PC locked"));
        assert_eq!(act(&mut session, Event::Locked(false), clock.at(600)).last(), Some(&Action::Tray(view(Icon::Watching, ELEVATED_STATUS))));
        session.handle(Event::StopWatching, clock.at(700));
        assert_eq!(session.tray_view(), view(Icon::Idle, ELEVATED_STATUS));
        // Not paired says its own.
        session.handle(Event::PairingChanged { paired: false, bond: None, allow: false }, clock.at(800));
        assert_eq!(session.tray_view(), view(Icon::NotPaired, "Not paired"));

        // The stop hotkey taken: said from the refusal until the next grant.
        let taken = Forms { plain: true, ..Forms::NONE };
        let mut session = watched_with(&clock, bonded());
        session.handle(ask(1), clock.at(1_000));
        session.handle(Event::SelfChecked { g: 1, result: Ok(None) }, clock.at(1_020));
        let actions = act(&mut session, Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: taken }, clock.at(1_040));
        assert_eq!(actions.last(), Some(&Action::Tray(view(Icon::Watching, HOTKEY_TAKEN_STATUS))));
        session.handle(ask(2), clock.at(5_000));
        session.handle(Event::SelfChecked { g: 2, result: Ok(None) }, clock.at(5_020));
        session.handle(Event::HotkeyRegistered { g: 2, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(5_040));
        session.handle(Event::InpAdded { number: 1, g: 2, added: true }, clock.at(5_100));
        assert_eq!(session.tray_view().icon, Icon::Controlled);
        session.handle(phone(PhoneMessage::CtlEnd), clock.at(6_000));
        assert_eq!(session.tray_view(), view(Icon::Watching, "Someone is watching"));
        // Or until the session's end.
        let mut session = watched_with(&clock, bonded());
        session.handle(ask(1), clock.at(1_000));
        session.handle(Event::SelfChecked { g: 1, result: Ok(None) }, clock.at(1_020));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: taken }, clock.at(1_040));
        assert_eq!(session.tray_view(), view(Icon::Watching, HOTKEY_TAKEN_STATUS));
        session.handle(Event::StopWatching, clock.at(2_000));
        assert_eq!(session.tray_view(), view(Icon::Idle, "Ready"));
    }

    #[test]
    fn a_session_without_control_shows_stage_1s_tray() {
        let clock = Clock::new();
        let session = watched(&clock);
        assert_eq!(session.control_view(), None);
        assert_eq!(session.tray_view(), view(Icon::Watching, "Someone is watching"));
    }

    #[test]
    fn an_ask_not_set_up_in_2_s_is_refused_at_the_sessions_tick() {
        let clock = Clock::new();
        let mut session = watched_with(&clock, bonded());
        session.handle(ask(1), clock.at(1_000));
        session.handle(Event::SelfChecked { g: 1, result: Ok(None) }, clock.at(1_100));
        // Control's 2 s end at 3 s; each tick before is the stats' own.
        for ms in [1_300, 2_300, 2_999] {
            let actions = act(&mut session, Event::Tick { totals: None }, clock.at(ms));
            assert!(!actions.iter().any(|action| matches!(action, Action::SendCtl { message: HelperMessage::CtlNo { .. }, .. })));
        }
        let (actions, lines) = split(session.handle(Event::Tick { totals: None }, clock.at(3_000)));
        assert!(actions.contains(&no(1, CtlNo::Error)), "{actions:?}");
        assert!(lines.contains(&"ctl_refused".to_string()));
        // The hotkey's late result is given back.
        assert_eq!(act(&mut session, Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(3_100)), [give_back(1)]);
    }

    #[test]
    fn the_session_hands_control_what_the_page_shows() {
        let clock = Clock::new();
        // Paused: an ask from a paused page is refused `state`.
        let mut session = watched_with(&clock, bonded());
        session.handle(phone(PhoneMessage::Pause), clock.at(500));
        assert_eq!(act(&mut session, ask(1), clock.at(1_000)), [Action::PublishGrant(1), no(1, CtlNo::State)]);
        // Locked: `locked`.
        let mut session = watched_with(&clock, bonded());
        session.handle(Event::Locked(true), clock.at(500));
        assert_eq!(act(&mut session, ask(1), clock.at(1_000)), [Action::PublishGrant(1), no(1, CtlNo::Locked)]);
        // A permission prompt: `state`.
        let mut session = watched_with(&clock, bonded());
        session.handle(capture(Showing::Secure), clock.at(500));
        assert_eq!(act(&mut session, ask(1), clock.at(1_000)), [Action::PublishGrant(1), no(1, CtlNo::State)]);
        // Allow control unticked: `off`; no bond: `not_bonded`; started as administrator: `elevated`.
        for (setup, reason) in [
            (ControlSetup { allow: false, ..bonded() }, CtlNo::Off),
            (ControlSetup { bonded: false, ..bonded() }, CtlNo::NotBonded),
            (ControlSetup { elevated: true, ..bonded() }, CtlNo::Elevated),
        ] {
            let mut session = watched_with(&clock, setup);
            assert_eq!(act(&mut session, ask(1), clock.at(1_000)), [Action::PublishGrant(1), no(1, reason)]);
        }
    }

    #[test]
    fn asking_and_linking_no_grant_can_exist() {
        let clock = Clock::new();
        for mut session in [started(&clock), offered(&clock), live(&clock)] {
            session.enable_control(bonded());
            assert_eq!(session.handle(ask(1), clock.at(1_000)), []);
            assert_eq!(session.handle(Event::InpAdded { number: 1, g: 1, added: true }, clock.at(1_000)), [Action::CloseInp { number: 1, g: 1 }]);
        }
    }

    #[test]
    fn no_signal_and_a_permission_prompt_suspend_the_grant_and_live_brings_it_back() {
        let clock = Clock::new();
        for (showing, reason) in [(Showing::NoSignal, OffReason::NoSignal), (Showing::Secure, OffReason::Secure)] {
            let mut session = controlled(&clock);
            // Release all, `control` off with keep true, then stage 1's `state`. `inp` stays.
            assert_eq!(
                act(&mut session, capture(showing), clock.at(2_000)),
                [input(InputOrder::Suspend(Trigger::NotLive)), off(1, reason), ctl(HelperMessage::State(showing))]
            );
            // Suspended counts as live at the PC.
            assert_eq!(session.control_view().and_then(|view| view.since), Some(NOON + 1));
            assert_eq!(
                act(&mut session, capture(Showing::Live), clock.at(5_000)),
                [
                    input(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 2, w: WIDTH, h: HEIGHT, quiet: Duration::ZERO }),
                    on(1, 2, OnReason::Back),
                    ctl(HelperMessage::State(Showing::Live)),
                ]
            );
        }
        // An ask that is setting up is abandoned: `state`.
        let mut session = watched_with(&clock, bonded());
        session.handle(ask(1), clock.at(1_000));
        let actions = act(&mut session, capture(Showing::NoSignal), clock.at(1_100));
        assert_eq!(actions, [no(1, CtlNo::State), ctl(HelperMessage::State(Showing::NoSignal))]);
    }

    #[test]
    fn a_lock_ends_the_grant_before_stage_1_hears_of_it() {
        let clock = Clock::new();
        let mut session = controlled(&clock);
        let mut expected = ended(1, Some(Trigger::NotLive), Some(OffReason::Locked));
        expected.extend([
            video(VideoOrder::Locked(true)),
            ctl(HelperMessage::State(Showing::Locked)),
            Action::Tray(view(Icon::Paused, "PC locked")),
        ]);
        assert_eq!(act(&mut session, Event::Locked(true), clock.at(2_000)), expected);
        assert_eq!(session.control_view().and_then(|view| view.since), None);
        // The unlock gives nothing back: control asks afresh.
        assert_eq!(
            act(&mut session, Event::Locked(false), clock.at(3_000)),
            [
                video(VideoOrder::Locked(false)),
                ctl(HelperMessage::State(Showing::Live)),
                Action::Tray(view(Icon::Watching, "Someone is watching"))
            ]
        );
        // An ask that is setting up is abandoned: `locked`.
        let mut session = watched_with(&clock, bonded());
        session.handle(ask(1), clock.at(1_000));
        assert_eq!(act(&mut session, Event::Locked(true), clock.at(1_100))[0], no(1, CtlNo::Locked));
    }

    /// What the session did in the first live run of step 2: three grants, the third through a
    /// permission prompt and a lock, then asks 4, 5 and 6, 56 s, 61 s and 168 s after the unlock,
    /// with the stats' tick each second. With `hidden`, the page is hidden from 3 s before ask 4
    /// and seen for 30 ms every 5 s. Gives the `control` messages, what asks 4 to 6 got, every
    /// order for the video thread, and whether the session still runs at the end.
    fn live_run(hidden: bool) -> (Vec<Action>, Vec<Vec<Action>>, Vec<Action>, bool) {
        let clock = Clock::new();
        let mut session = watched_with(&clock, bonded());
        let mut timeline = vec![
            (122_500, phone(PhoneMessage::CtlEnd)),
            (127_000, Event::StopControl(StopBy::Hotkey)),
            (131_500, Event::AllowControl { on: true }),
            (139_500, capture(Showing::Secure)),
            (140_500, capture(Showing::Live)),
            (142_500, Event::Locked(true)),
            (143_500, Event::Locked(false)),
            (199_500, ask(4)),
            (204_500, ask(5)),
            (311_500, ask(6)),
        ];
        for (a, ms) in [(1, 1_000), (2, 125_000), (3, 133_000)] {
            let g = u64::from(a);
            timeline.extend([
                (ms, ask(a)),
                (ms + 20, Event::SelfChecked { g, result: Ok(Some(500)) }),
                (ms + 40, Event::HotkeyRegistered { g, desk: StopDesk::Normal, missing: Forms::NONE }),
                (ms + 100, Event::InpAdded { number: 1, g, added: true }),
            ]);
        }
        timeline.extend((1_400..=320_000).step_by(1_000).map(|ms| (ms, Event::Tick { totals: None })));
        if hidden {
            timeline.push((196_500, phone(PhoneMessage::Pause)));
            for ms in (200_000..=320_000).step_by(5_000) {
                timeline.extend([(ms, phone(PhoneMessage::Resume)), (ms + 30, phone(PhoneMessage::Pause))]);
            }
        }
        timeline.sort_by_key(|(ms, _)| *ms);
        let (mut said, mut asks, mut orders) = (Vec::new(), Vec::new(), Vec::new());
        for (ms, event) in timeline {
            let late = matches!(&event, Event::Phone { message: PhoneMessage::CtlAsk { a, .. }, .. } if *a >= 4);
            let actions = act(&mut session, event, clock.at(ms));
            said.extend(actions.iter().filter(|action| matches!(action, Action::SendCtl { message: HelperMessage::Control(_), .. })).cloned());
            orders.extend(actions.iter().filter(|action| matches!(action, Action::Video { .. })).cloned());
            if late {
                asks.push(actions);
            }
        }
        (said, asks, orders, session.tray_view().icon != Icon::Idle)
    }

    /// The live run's three `state` refusals and its pictures one key frame at a time come from
    /// `pause` alone. As logged, with the page seen throughout, every later ask is set up and only
    /// the lock holds the video. With the page hidden and seen now and then, each ask is refused
    /// `state`, and each glimpse is a `resume` then a `pause`: a new run of the video, which starts
    /// at frame 0 with a key frame and is held again after a frame or two.
    #[test]
    fn the_first_live_runs_refusals_and_key_frames_come_from_a_hidden_page() {
        let control = vec![
            on(1, 1, OnReason::Granted),
            off(1, OffReason::Ended),
            on(2, 2, OnReason::Granted),
            off(2, OffReason::Hotkey),
            on(3, 3, OnReason::Granted),
            off(3, OffReason::Secure),
            on(3, 4, OnReason::Back),
            off(3, OffReason::Locked),
        ];
        let lock = [video(VideoOrder::Locked(true)), video(VideoOrder::Locked(false))];
        let (said, asks, orders, running) = live_run(false);
        assert_eq!(said, control, "the log's control lines");
        assert_eq!(asks.len(), 3);
        for (a, actions) in (4u16..).zip(&asks) {
            let g = u64::from(a);
            assert_eq!(actions[..], [Action::PublishGrant(g), input(InputOrder::SelfCheck { g, w: WIDTH, h: HEIGHT })], "ask {a}");
        }
        assert_eq!(orders, lock);
        assert!(running);

        let (said, asks, orders, running) = live_run(true);
        assert_eq!(said, control);
        assert_eq!(asks.len(), 3);
        for (a, actions) in (4u16..).zip(&asks) {
            assert_eq!(actions[..], [Action::PublishGrant(u64::from(a)), no(a, CtlNo::State)], "ask {a}");
        }
        let mut held = lock.to_vec();
        held.push(video(VideoOrder::Pause));
        for _ in 0..25 {
            held.extend([video(VideoOrder::Resume), video(VideoOrder::Pause)]);
        }
        assert_eq!(orders, held);
        // Seen within each 60 s, the page keeps the session, as in the live run.
        assert!(running);
    }

    #[test]
    fn the_windows_session_going_away_ends_the_grant_as_a_lock_and_nothing_else() {
        let clock = Clock::new();
        let mut session = controlled(&clock);
        let mut expected = ended(1, Some(Trigger::NotLive), Some(OffReason::Locked));
        expected.push(watching_again());
        assert_eq!(act(&mut session, Event::SessionAway, clock.at(2_000)), expected);
        // Stage 1's picture goes on as it was.
        assert_eq!(session.tray_view(), view(Icon::Watching, "Someone is watching"));
        assert_eq!(act(&mut session, Event::SessionAway, clock.at(2_100)), []);
    }

    /// Session 1 with grant 1 held at 2 s: the page said `pause`.
    fn paused(clock: &Clock) -> Session {
        let mut session = controlled(clock);
        session.handle(phone(PhoneMessage::Pause), clock.at(2_000));
        session
    }

    /// The return's epoch 2 of grant 1, with its half second.
    fn returned(epoch: u16) -> Action {
        input(InputOrder::Begin { g: 1, can: Can::ALL, epoch, w: WIDTH, h: HEIGHT, quiet: Duration::from_millis(500) })
    }

    /// Whether anything gives control again: a new epoch or `control` on.
    fn gives_control(actions: &[Action]) -> bool {
        actions.iter().any(|action| {
            matches!(
                action,
                Action::Input { order: InputOrder::Begin { .. }, .. }
                    | Action::SendCtl { message: HelperMessage::Control(ControlNow::On { .. }), .. }
            )
        })
    }

    /// Turned round in full access, build step 1: today's `paused_while_control_is_on_ends_it_then_stage_1_pauses`.
    #[test]
    fn pause_releases_all_and_keeps_inp_the_hotkey_and_the_red_icon() {
        let clock = Clock::new();
        let mut session = controlled(&clock);
        // Control is held before the pictures stop: release all, then `control` off / `paused`
        // with keep true. No `inp` closed, no hotkey given back, and the tray is not told again:
        // the red icon stays.
        assert_eq!(
            act(&mut session, phone(PhoneMessage::Pause), clock.at(2_000)),
            [input(InputOrder::Suspend(Trigger::Pause)), off(1, OffReason::Paused), video(VideoOrder::Pause)]
        );
        assert_eq!(session.tray_view(), view(Icon::Controlled, "Phone in control since 14:02"));
        assert_eq!(session.control_view().and_then(|view| view.since), Some(NOON + 1));
        // An ask from the paused page ends the grant it holds (the helper holds a grant only for
        // a page that will take it back), and is then refused `state`, as today.
        let mut expected = ended(1, Some(Trigger::Ended), Some(OffReason::Ended));
        expected.extend([Action::PublishGrant(2), no(2, CtlNo::State)]);
        assert_eq!(act(&mut session, ask(2), clock.at(2_500))[..6], expected[..]);
        assert_eq!(session.control_view().and_then(|view| view.since), None);
    }

    /// Full access, build step 1, the review's must-fix: an old copy of the page with the new
    /// helper. It drops control itself at the app switch and says `pause` with no `ctl_end`, says
    /// `resume` at the return and drops the helper's `control` on. Its next tap on Control asks:
    /// the old grant ends (keep false, all released) and the ask is a new grant.
    #[test]
    fn the_old_pages_order_pause_resume_ask_ends_the_old_grant_and_gives_a_new_one() {
        let clock = Clock::new();
        let mut session = controlled(&clock);
        session.handle(phone(PhoneMessage::Pause), clock.at(2_000));
        assert_eq!(act(&mut session, phone(PhoneMessage::Resume), clock.at(5_000))[1..], [returned(2), on(1, 2, OnReason::Back)]);
        let actions = act(&mut session, ask(2), clock.at(6_000));
        assert_eq!(actions[..4], ended(1, Some(Trigger::Ended), Some(OffReason::Ended))[..]);
        assert!(!OffReason::Ended.keep());
        assert!(actions.contains(&Action::PublishGrant(2)));
        assert!(actions.contains(&input(InputOrder::SelfCheck { g: 2, w: WIDTH, h: HEIGHT })));
        assert!(!actions.iter().any(|action| matches!(action, Action::SendCtl { message: HelperMessage::CtlNo { .. }, .. })), "{actions:?}");
        session.handle(Event::SelfChecked { g: 2, result: Ok(Some(500)) }, clock.at(6_020));
        session.handle(Event::HotkeyRegistered { g: 2, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(6_040));
        let actions = act(&mut session, Event::InpAdded { number: 1, g: 2, added: true }, clock.at(6_100));
        assert!(actions.contains(&on(2, 3, OnReason::Granted)), "{actions:?}");
        assert_eq!(session.control_view().and_then(|view| view.since), Some(NOON + 6));
    }

    #[test]
    fn resume_inside_60_s_turns_control_on_in_a_new_epoch() {
        let clock = Clock::new();
        let mut session = paused(&clock);
        // 59.9 s after the pause: the pictures, then a new epoch with the return's half second,
        // then `control` on / `back`. No ask.
        assert_eq!(
            act(&mut session, phone(PhoneMessage::Resume), clock.at(61_900)),
            [video(VideoOrder::Resume), returned(2), on(1, 2, OnReason::Back)]
        );
        assert_eq!(session.tray_view(), view(Icon::Controlled, "Phone in control since 14:02"));
        // A second resume gives nothing.
        assert_eq!(act(&mut session, phone(PhoneMessage::Resume), clock.at(62_000)), []);
        // Held again, and back again: one epoch more.
        session.handle(phone(PhoneMessage::Pause), clock.at(70_000));
        assert_eq!(act(&mut session, phone(PhoneMessage::Resume), clock.at(71_000))[1..], [returned(3), on(1, 3, OnReason::Back)]);
        // The pause limit went with the pause: the session runs on.
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(140_000)).len(), 1);
        assert_eq!(session.control_view().and_then(|view| view.since), Some(NOON + 1));
    }

    #[test]
    fn a_lock_while_paused_ends_the_grant_and_resume_brings_nothing_back() {
        let clock = Clock::new();
        for away in [Event::Locked(true), Event::SessionAway] {
            let mut session = paused(&clock);
            let actions = act(&mut session, away.clone(), clock.at(3_000));
            assert_eq!(actions[..4], ended(1, Some(Trigger::NotLive), Some(OffReason::Locked))[..], "{away:?}");
            session.handle(Event::Locked(false), clock.at(4_000));
            let actions = act(&mut session, phone(PhoneMessage::Resume), clock.at(5_000));
            assert!(!gives_control(&actions), "{away:?}: {actions:?}");
            assert_eq!(session.control_view().and_then(|view| view.since), None);
            // A tap on Control is a new ask.
            assert!(act(&mut session, ask(2), clock.at(6_000)).contains(&input(InputOrder::SelfCheck { g: 2, w: WIDTH, h: HEIGHT })));
        }
        // A lock before the pause: the grant is gone already, and the return gives nothing.
        let mut session = controlled(&clock);
        session.handle(Event::Locked(true), clock.at(2_000));
        session.handle(phone(PhoneMessage::Pause), clock.at(3_000));
        session.handle(Event::Locked(false), clock.at(4_000));
        assert!(!gives_control(&act(&mut session, phone(PhoneMessage::Resume), clock.at(5_000))));
        // Locked at the return: nothing either, and the unlock gives nothing back.
        let mut session = paused(&clock);
        session.handle(Event::Locked(true), clock.at(3_000));
        assert!(!gives_control(&act(&mut session, phone(PhoneMessage::Resume), clock.at(4_000))));
        assert!(!gives_control(&act(&mut session, Event::Locked(false), clock.at(5_000))));
    }

    #[test]
    fn every_stop_at_the_pc_ends_a_paused_grant_for_good() {
        let clock = Clock::new();
        for (stop, reason) in [
            (Event::StopControl(StopBy::Hotkey), OffReason::Hotkey),
            (Event::StopControl(StopBy::Tray), OffReason::Tray),
            (Event::AllowControl { on: false }, OffReason::AllowOff),
        ] {
            let mut session = paused(&clock);
            let actions = act(&mut session, stop.clone(), clock.at(3_000));
            assert_eq!(actions[..4], ended(1, Some(Trigger::Ended), Some(reason))[..], "{stop:?}");
            assert!(!session.control_view().is_some_and(|view| view.allow), "{stop:?}");
            assert_eq!(session.tray_view(), view(Icon::Paused, "Paused"), "{stop:?}");
            let actions = act(&mut session, phone(PhoneMessage::Resume), clock.at(4_000));
            assert!(!gives_control(&actions), "{stop:?}: {actions:?}");
            // Allow control is unticked: the next ask is `off`.
            assert_eq!(act(&mut session, ask(2), clock.at(5_000)), [Action::PublishGrant(2), no(2, CtlNo::Off)], "{stop:?}");
        }
        // A stop just after the return, in the same millisecond: the grant ends.
        let mut session = paused(&clock);
        session.handle(phone(PhoneMessage::Resume), clock.at(3_000));
        let actions = act(&mut session, Event::StopControl(StopBy::Hotkey), clock.at(3_000));
        assert_eq!(actions[..4], ended(1, Some(Trigger::Ended), Some(OffReason::Hotkey))[..]);
        assert_eq!(session.control_view().and_then(|view| view.since), None);
    }

    #[test]
    fn resume_while_a_prompt_shows_stays_suspended() {
        let clock = Clock::new();
        // The prompt comes while the app is away.
        let mut session = paused(&clock);
        session.handle(capture(Showing::Secure), clock.at(3_000));
        let actions = act(&mut session, phone(PhoneMessage::Resume), clock.at(4_000));
        assert_eq!(actions, [video(VideoOrder::Resume)]);
        assert_eq!(session.control_view().and_then(|view| view.since), Some(NOON + 1));
        // The prompt goes: control comes back, with the return's half second.
        assert_eq!(
            act(&mut session, capture(Showing::Live), clock.at(6_000)),
            [returned(2), on(1, 2, OnReason::Back), ctl(HelperMessage::State(Showing::Live))]
        );
        // The prompt before the pause: the same.
        let mut session = controlled(&clock);
        session.handle(capture(Showing::Secure), clock.at(2_000));
        assert_eq!(act(&mut session, phone(PhoneMessage::Pause), clock.at(3_000)), [video(VideoOrder::Pause)]);
        assert!(!gives_control(&act(&mut session, phone(PhoneMessage::Resume), clock.at(4_000))));
        assert_eq!(act(&mut session, capture(Showing::Live), clock.at(6_000))[..2], [returned(2), on(1, 2, OnReason::Back)]);
        // No picture at the return: the same.
        let mut session = paused(&clock);
        session.handle(capture(Showing::NoSignal), clock.at(3_000));
        assert!(!gives_control(&act(&mut session, phone(PhoneMessage::Resume), clock.at(4_000))));
    }

    /// Full access, build step 1, Part F: a change of desktop under full goes to control's table,
    /// and the page sees the pretend screen in the picture; one the thread can't reach shows Locked.
    #[cfg(feature = "dev")]
    #[test]
    fn under_full_a_change_of_desktop_is_controls_and_one_out_of_reach_shows_locked() {
        use crate::desk::{Desk, SECURE_WAIT};
        let clock = Clock::new();
        let mut session = under_full(&clock);
        // A prompt: the thread's order first, which shuts the gate, then the capture's.
        assert_eq!(act(&mut session, Event::Desktop(Desk::Prompt), clock.at(2_000)), [moves(1, Desk::Prompt)]);
        assert_eq!(act(&mut session, stands(1), clock.at(2_010)), [Action::MoveCapture { number: 1, n: 1, to: Desk::Prompt }]);
        // Both stand there: the page hears which screen it is, then `control` on in a new epoch
        // after the wait.
        assert_eq!(
            act(&mut session, shows(1), clock.at(2_020)),
            [
                ctl(HelperMessage::LiveOn(Screen::Prompt)),
                input(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 2, w: WIDTH, h: HEIGHT, quiet: SECURE_WAIT }),
                on(1, 2, OnReason::Back),
            ]
        );
        // A desktop that is never tried: no move. Suspended, and stage 1's Locked view.
        assert_eq!(
            act(&mut session, Event::Desktop(Desk::Unreachable), clock.at(3_000)),
            [input(InputOrder::Suspend(Trigger::NotLive)), off(1, OffReason::Secure), ctl(HelperMessage::State(Showing::Locked))]
        );
        // The lock screen: the grant ends as it is read, Allow control stays ticked, and the picture
        // shows it once the capture does.
        let actions = act(&mut session, Event::Desktop(Desk::Lock), clock.at(4_000));
        assert_eq!(actions[0], moves(2, Desk::Lock));
        assert_eq!(actions[1..5], ended(1, Some(Trigger::NotLive), Some(OffReason::Locked))[..]);
        assert_eq!(act(&mut session, stands(2), clock.at(4_010)), [Action::MoveCapture { number: 1, n: 2, to: Desk::Lock }]);
        assert_eq!(act(&mut session, shows(2), clock.at(4_020)), [ctl(HelperMessage::LiveOn(Screen::Lock))]);
        assert!(session.control_view().is_some_and(|view| view.allow && view.since.is_none()));
        // A tap on Control there is a new ask, granted after the wait.
        session.handle(ask(2), clock.at(5_000));
        session.handle(Event::SelfChecked { g: 2, result: Ok(Some(500)) }, clock.at(5_020));
        session.handle(Event::HotkeyRegistered { g: 2, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(5_040));
        session.handle(Event::HotkeyRegistered { g: 2, desk: StopDesk::Secure, missing: Forms::NONE }, clock.at(5_050));
        let actions = act(&mut session, Event::InpAdded { number: 1, g: 2, added: true }, clock.at(5_100));
        assert!(actions.contains(&input(InputOrder::Begin { g: 2, can: Can::ALL, epoch: 3, w: WIDTH, h: HEIGHT, quiet: SECURE_WAIT })), "{actions:?}");
        // The same desktop again is nothing.
        assert_eq!(act(&mut session, Event::Desktop(Desk::Lock), clock.at(6_000)), []);
        // The unlock: on again in a new epoch, and the tray is told again, so a face says what it
        // shows after the change.
        let actions = moved(&mut session, 3, Desk::Normal, clock.at(7_000));
        assert!(actions.iter().any(|action| matches!(action, Action::Tray(_))), "{actions:?}");
        assert!(gives_control(&actions), "{actions:?}");
        assert_eq!(session.desk(), Desk::Normal);
    }

    /// A sign-in made from the phone, in the order of the installed build's log of 2026-12-21. The new
    /// face starts before Windows has a taskbar, so the tray refuses its icon and it reports nothing.
    /// Control waits for the face, and comes back as the taskbar comes and takes the red icon.
    #[cfg(feature = "dev")]
    #[test]
    fn after_a_sign_in_from_the_phone_control_comes_back_when_the_taskbar_takes_the_icon() {
        use crate::desk::SECURE_WAIT;
        use crate::parts::{FaceHeard, FaceLife, FromFace};
        use crate::tray::{Reports, UiEvent, says};
        let clock = Clock::new();
        let begin = |epoch: u16, quiet: Duration| input(InputOrder::Begin { g: 1, can: Can::ALL, epoch, w: WIDTH, h: HEIGHT, quiet });
        // The installed core: full reach, the face rule, the stop keys heard once. No face runs.
        let mut session = watched_with(&clock, bonded());
        session.need_face();
        session.set_reach(Reach::Full);
        session.stop_keys_heard();
        // The sign-in screen, and a tap on Control there: on, as no face is needed there.
        moved(&mut session, 1, Desk::Signin, clock.at(1_000));
        session.handle(ask(1), clock.at(2_000));
        session.handle(Event::SelfChecked { g: 1, result: Ok(Some(500)) }, clock.at(2_020));
        for desk in StopDesk::BOTH {
            session.handle(Event::HotkeyRegistered { g: 1, desk, missing: Forms::NONE }, clock.at(2_040));
        }
        let actions = act(&mut session, Event::InpAdded { number: 1, g: 1, added: true }, clock.at(2_100));
        assert!(actions.contains(&begin(1, SECURE_WAIT)) && actions.contains(&on(1, 1, OnReason::Granted)), "{actions:?}");

        // The owner signs in from the phone: a face starts, and its first view is red. There is no
        // taskbar, so the tray refuses the icon.
        let mut life = FaceLife::new(clock.instant(5_000));
        let face = life.start_due(clock.instant(5_000)).expect("a face");
        let reports = Reports::default();
        let first = life.view();
        assert_eq!(session.tray_view().icon, Icon::Controlled);
        reports.told(session.tray_view().icon, first);
        assert_eq!(reports.put(false), None);
        // Each view the core tells from here on is refused the same way. Gives how many there were.
        let mut newest = first;
        let mut refused = |actions: &[Action]| {
            let mut told = 0;
            for action in actions {
                if let Action::Tray(view) = action {
                    newest = life.view();
                    reports.told(view.icon, newest);
                    assert_eq!(reports.put(false), None);
                    told += 1;
                }
            }
            told
        };

        // The screen between the sign-in and the desktop reads as a prompt: on again.
        let actions = moved(&mut session, 2, Desk::Prompt, clock.at(5_100));
        assert!(actions.contains(&on(1, 2, OnReason::Back)), "{actions:?}");
        refused(&actions);
        // The capture has no picture for a moment.
        let actions = act(&mut session, capture(Showing::NoSignal), clock.at(5_200));
        assert!(actions.contains(&off(1, OffReason::NoSignal)), "{actions:?}");
        refused(&actions);
        // The normal desktop: no control, and the page hears why in these same actions, as the grant
        // has this desktop's stop keys already. The tray is told again.
        let actions = moved(&mut session, 3, Desk::Normal, clock.at(6_000));
        assert!(!gives_control(&actions), "{actions:?}");
        assert!(actions.contains(&off(1, OffReason::Face)), "{actions:?}");
        assert_eq!(refused(&actions), 1, "{actions:?}");
        // Time alone brings nothing back.
        let actions = act(&mut session, Event::Tick { totals: None }, clock.at(7_000));
        assert!(!gives_control(&actions), "{actions:?}");
        assert_eq!(refused(&actions), 0, "{actions:?}");

        // The taskbar comes and takes the red icon: the face reports the newest view, which the core
        // takes.
        let said = reports.put(true);
        assert_eq!(said, Some(UiEvent::Shown(Icon::Controlled, newest)));
        let said = said.and_then(says).expect("a word for the core");
        assert_eq!(life.heard(face, said, clock.instant(8_000)), FaceHeard::Take(FromFace::Shown(Icon::Controlled, newest)));
        // The event is made by hand here, as the core's reader makes it (`app.rs`, `NoteReader::face`).
        let FromFace::Shown(icon, _) = said else { panic!("{said:?}") };
        let actions = act(&mut session, Event::FaceShown { red: icon == Icon::Controlled }, clock.at(8_000));
        assert!(gives_control(&actions), "{actions:?}");
        assert_eq!(actions, [begin(3, Duration::ZERO), on(1, 3, OnReason::Back)]);
        // The taskbar's message sent again: the core has its report, and gets no second one.
        assert_eq!(reports.put(true), None);
    }

    /// `controlled`, under full, with the mark of the first press from an earlier run.
    #[cfg(feature = "dev")]
    fn under_full(clock: &Clock) -> Session {
        let mut session = controlled(clock);
        session.set_reach(Reach::Full);
        session.stop_keys_heard();
        session
    }

    /// A core under full with nobody watching, at the lock screen, with what `store` holds.
    #[cfg(feature = "dev")]
    fn at_the_lock_screen(clock: &Clock, store: &Store) -> Session {
        let mut session = new_session(clock, counts(0));
        session.enable_control(bonded());
        session.set_reach(Reach::Full);
        if store.read_state().stop_heard {
            session.stop_keys_heard();
        }
        session.handle(Event::Desktop(Desk::Lock), clock.at(100));
        session
    }

    /// Step 3, Part C: the first press needs nobody watching. It saves the mark, and stops and
    /// unticks nothing: not Allow control, and not the tick of a bond still being made.
    #[cfg(feature = "dev")]
    #[test]
    fn the_first_press_needs_no_session_and_stops_nothing() {
        let clock = Clock::new();
        let temp = TempFolder::new();
        let mut session = at_the_lock_screen(&clock, &Store::at(temp.path().to_path_buf()));
        let hold = |again| Action::Hotkey(HotkeyOrder::HoldFirst { again });
        assert_eq!(act(&mut session, stands(1), clock.at(110)), [hold(false)]);
        // Refused at first: the session wakes itself for the next try.
        session.handle(Event::FirstHeld { missing: Forms::ALL }, clock.at(120));
        assert_eq!(session.next_deadline(), Some(clock.instant(1_120)));
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(1_120)), [hold(true)]);
        session.handle(Event::FirstHeld { missing: Forms::NONE }, clock.at(1_130));
        assert_eq!(act(&mut session, Event::SecureStopKey, clock.at(2_000)), [Action::SaveStopHeard]);
        assert!(session.control_view().is_some_and(|view| view.allow));
        let (actions, lines) = split(session.handle(Event::StopHeardSaved { ok: true }, clock.at(2_010)));
        assert_eq!((actions, lines), (vec![Action::Hotkey(HotkeyOrder::DropFirst)], vec!["stop_first".to_string()]));
        // A `bond_kept` still to come ticks as ever.
        let mut session = key_sent(&clock);
        session.set_reach(Reach::Full);
        session.handle(Event::SecureStopKey, clock.at(5_000));
        session.handle(phone(PhoneMessage::BondKept), clock.at(6_000));
        assert!(session.control_view().is_some_and(|view| view.allow));
        // With a grant the press is a stop.
        let mut session = under_full(&clock);
        moved(&mut session, 1, Desk::Prompt, clock.at(2_000));
        let actions = act(&mut session, Event::SecureStopKey, clock.at(3_000));
        assert_eq!(actions[..4], ended(1, Some(Trigger::Ended), Some(OffReason::Hotkey))[..]);
        assert!(session.control_view().is_some_and(|view| !view.allow));
    }

    /// Step 3, Part F: the word that a stop thread ended comes to control, and is no stop of the
    /// owner's: Allow control stays ticked.
    #[cfg(feature = "dev")]
    #[test]
    fn a_stop_thread_that_ended_ends_the_grant_of_the_session() {
        let clock = Clock::new();
        for desk in StopDesk::BOTH {
            let mut session = under_full(&clock);
            let actions = act(&mut session, Event::StopThreadEnded { desk }, clock.at(3_000));
            assert_eq!(actions[..4], ended(1, Some(Trigger::Ended), Some(OffReason::Error))[..], "{desk:?}");
            assert!(!session.granting() && session.control_view().is_some_and(|view| view.allow), "{desk:?}");
        }
    }

    /// Reading 7: the mark is the PC's. A restart of the core reads it, and a new pairing, or none,
    /// leaves it, in the file and in the core that runs.
    #[cfg(feature = "dev")]
    #[test]
    fn the_mark_is_kept_across_a_restart_and_a_new_pairing() {
        let clock = Clock::new();
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        // Whether the core holds the keys for a first press, at the lock screen: it does only
        // without the mark.
        let waits = |session: &mut Session| act(session, stands(1), clock.at(110)).contains(&Action::Hotkey(HotkeyOrder::HoldFirst { again: false }));
        assert!(waits(&mut at_the_lock_screen(&clock, &store)));
        // The press, saved as the core saves it.
        let mut saved = store.read_state();
        saved.keep_heard(&store).unwrap();
        assert!(!waits(&mut at_the_lock_screen(&clock, &store)), "a restart");
        // A new pairing, and none: what the core saves then keeps the mark, and so does the core.
        for paired in [true, false] {
            let mut session = at_the_lock_screen(&clock, &store);
            session.handle(stands(1), clock.at(110));
            for action in session.handle(Event::PairingChanged { paired, bond: None, allow: false }, clock.at(200)) {
                if let Action::SaveNewestT(newest_t) = action {
                    saved.keep_newest_t(&store, newest_t).unwrap();
                }
            }
            session.handle(Event::Desktop(Desk::Normal), clock.at(300));
            session.handle(stands(2), clock.at(310));
            session.handle(Event::Desktop(Desk::Lock), clock.at(400));
            assert_eq!(act(&mut session, stands(3), clock.at(410)), [], "paired {paired}");
            assert!(store.read_state().stop_heard, "paired {paired}");
            assert!(!waits(&mut at_the_lock_screen(&clock, &store)), "paired {paired}, then a restart");
        }
    }

    #[cfg(feature = "dev")]
    fn moves(n: u64, to: Desk) -> Action {
        input(InputOrder::Move { n, to })
    }

    /// The input thread stands on move `n`'s desktop.
    #[cfg(feature = "dev")]
    fn stands(n: u64) -> Event {
        Event::InputMoved { n, result: Ok(()) }
    }

    /// The capture shows move `n`'s desktop.
    #[cfg(feature = "dev")]
    fn shows(n: u64) -> Event {
        Event::CaptureMoved { number: 1, n, result: Ok(()), rebuilt: false }
    }

    /// The desktop changed to `to`, and both threads' move `n` went through.
    #[cfg(feature = "dev")]
    fn moved(session: &mut Session, n: u64, to: Desk, now: Now) -> Vec<Action> {
        [Event::Desktop(to), stands(n), shows(n)].into_iter().flat_map(|event| act(session, event, now)).collect()
    }

    /// The `state` messages in `actions`.
    #[cfg(feature = "dev")]
    fn states(actions: &[Action]) -> Vec<HelperMessage> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::SendCtl { message: message @ (HelperMessage::State(_) | HelperMessage::LiveOn(_)), .. } => Some(message.clone()),
                _ => None,
            })
            .collect()
    }

    /// The `desk_move` lines in `actions`: thread, desktop, and what went wrong.
    #[cfg(feature = "dev")]
    fn move_lines(actions: &[Action]) -> Vec<(String, String, Option<Value>)> {
        let word = |line: &LogLine, name: &str| {
            let value = line.fields.iter().find(|(key, _)| *key == name).map(|(_, value)| value.clone());
            value
        };
        let text = |value: Option<Value>| value.and_then(|value| value.as_str().map(str::to_string)).unwrap_or_default();
        actions
            .iter()
            .filter_map(|action| match action {
                Action::Log(line) if line.event == "desk_move" => {
                    assert_eq!(word(line, "ok"), Some(word(line, "err").is_none().into()), "{line:?}");
                    Some((text(word(line, "thread")), text(word(line, "to")), word(line, "err")))
                }
                _ => None,
            })
            .collect()
    }

    /// Reading 9: `d` rides on `live` only, under full, and names the desktop the capture shows.
    #[cfg(feature = "dev")]
    #[test]
    fn state_carries_d_only_with_live_on_the_secure_desktop() {
        let clock = Clock::new();
        let mut session = under_full(&clock);
        let live_again = HelperMessage::State(Showing::Live);
        for (n, to, said) in [
            (1, Desk::Prompt, HelperMessage::LiveOn(Screen::Prompt)),
            (2, Desk::Lock, HelperMessage::LiveOn(Screen::Lock)),
            (3, Desk::Signin, HelperMessage::LiveOn(Screen::Signin)),
            (4, Desk::Normal, live_again.clone()),
        ] {
            assert_eq!(states(&moved(&mut session, n, to, clock.at(2_000 + n))), [said], "{to:?}");
        }
        // No picture at a prompt: `nosignal` with no `d`; back, `d` again.
        moved(&mut session, 5, Desk::Prompt, clock.at(3_000));
        assert_eq!(states(&act(&mut session, capture(Showing::NoSignal), clock.at(3_100))), [HelperMessage::State(Showing::NoSignal)]);
        assert_eq!(states(&act(&mut session, capture(Showing::Live), clock.at(3_200))), [HelperMessage::LiveOn(Screen::Prompt)]);
        // Stage 1's lock over it: Locked, with no `d`.
        assert_eq!(states(&act(&mut session, Event::Locked(true), clock.at(3_300))), [HelperMessage::State(Showing::Locked)]);
        assert_eq!(states(&act(&mut session, Event::Locked(false), clock.at(3_400))), [HelperMessage::LiveOn(Screen::Prompt)]);
        // A page that opens `ctl` on the lock screen hears it in its first `state`.
        let mut session = live(&clock);
        session.enable_control(bonded());
        session.set_reach(Reach::Full);
        moved(&mut session, 1, Desk::Lock, clock.at(350));
        assert_eq!(states(&act(&mut session, ctl_open(1), clock.at(400))), [HelperMessage::LiveOn(Screen::Lock)]);
        // Under normal there is never a `d`.
        let mut session = controlled(&clock);
        assert_eq!(states(&act(&mut session, Event::Desktop(Desk::Prompt), clock.at(2_000))), [HelperMessage::State(Showing::Secure)]);
        assert_eq!(states(&act(&mut session, Event::Desktop(Desk::Normal), clock.at(2_100))), [live_again]);
    }

    /// Reading 6: an input thread that can't move is as a desktop out of reach. The move is tried
    /// again each second, without a word, until it works.
    #[cfg(feature = "dev")]
    #[test]
    fn an_input_thread_that_cant_move_is_unreachable() {
        let clock = Clock::new();
        let mut session = under_full(&clock);
        session.handle(Event::Desktop(Desk::Prompt), clock.at(2_000));
        let failed = |n| Event::InputMoved { n, result: Err(5) };
        let actions = session.handle(failed(1), clock.at(2_010));
        assert_eq!(move_lines(&actions), [("input".into(), "prompt".into(), Some(5.into()))]);
        // The capture is not moved. Suspended, then stage 1's Locked view.
        assert_eq!(
            split(actions).0,
            [input(InputOrder::Suspend(Trigger::NotLive)), off(1, OffReason::Secure), ctl(HelperMessage::State(Showing::Locked))]
        );
        assert_eq!(session.desk(), Desk::Unreachable);
        assert_eq!(act(&mut session, ask(2), clock.at(2_100)).last(), Some(&watching_again()), "an ask ends the grant and is refused");
        // Again a second later, and nothing is said while it fails the same way.
        assert!(session.next_deadline().is_some_and(|at| at <= clock.instant(3_010)));
        assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(3_010)).first(), Some(&moves(2, Desk::Prompt)));
        assert_eq!(session.handle(failed(2), clock.at(3_020)), []);
        // It works: the page hears the prompt, and no line was missed.
        let ticked = act(&mut session, Event::Tick { totals: None }, clock.at(4_020));
        assert!(ticked.contains(&moves(3, Desk::Prompt)), "{ticked:?}");
        let actions = session.handle(stands(3), clock.at(4_030));
        assert_eq!(move_lines(&actions), [("input".into(), "prompt".into(), None)]);
        let actions = session.handle(shows(3), clock.at(4_040));
        assert_eq!(move_lines(&actions), [("capture".into(), "prompt".into(), None)]);
        assert_eq!(states(&actions), [HelperMessage::LiveOn(Screen::Prompt)]);
        // A grant that stood comes back with it, after the wait.
        let mut session = under_full(&clock);
        session.handle(Event::Desktop(Desk::Prompt), clock.at(2_000));
        session.handle(failed(1), clock.at(2_010));
        session.handle(Event::Tick { totals: None }, clock.at(3_010));
        session.handle(stands(2), clock.at(3_020));
        let actions = act(&mut session, shows(2), clock.at(3_030));
        assert!(actions.contains(&input(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 2, w: WIDTH, h: HEIGHT, quiet: crate::desk::SECURE_WAIT })), "{actions:?}");
        // No answer for 2 s counts as a failure too, and the answer that comes late is nothing.
        let mut session = under_full(&clock);
        session.handle(Event::Desktop(Desk::Prompt), clock.at(2_000));
        let actions = session.handle(Event::Tick { totals: None }, clock.at(4_000));
        assert_eq!(move_lines(&actions), [("input".into(), "prompt".into(), Some("late".into()))]);
        assert_eq!(states(&actions), [HelperMessage::State(Showing::Locked)]);
        assert_eq!(session.handle(stands(1), clock.at(4_010)), []);
    }

    /// Part D: a move that failed is one line of fixed words and one number, Windows' own or the
    /// helper's. The installed build's log, which any account may read, gets no more.
    #[cfg(feature = "dev")]
    #[test]
    fn a_failed_move_logs_windows_number_and_no_text() {
        let clock = Clock::new();
        for number in [5, 170, crate::desk::NOT_THE_ONE] {
            for to in [Desk::Prompt, Desk::Lock, Desk::Signin] {
                let mut session = under_full(&clock);
                session.handle(Event::Desktop(to), clock.at(2_000));
                let failed = session.handle(Event::InputMoved { n: 1, result: Err(number) }, clock.at(2_010));
                let lines: Vec<&LogLine> =
                    failed.iter().filter_map(|action| if let Action::Log(line) = action { (line.event == "desk_move").then_some(line) } else { None }).collect();
                let fields = vec![("thread", "input".into()), ("to", to.word().into()), ("ok", false.into()), ("err", number.into())];
                assert_eq!(lines, [&LogLine { event: "desk_move", fields }], "{number}");
                // It fails again each second: not a line more.
                for (n, at) in [(2, 3_010), (3, 4_020), (4, 5_030)] {
                    session.handle(Event::Tick { totals: None }, clock.at(at));
                    let again = session.handle(Event::InputMoved { n, result: Err(number) }, clock.at(at + 10));
                    assert!(!again.iter().any(|action| matches!(action, Action::Log(_))), "{again:?}");
                }
            }
        }
    }

    /// Reading 6: no control without a picture. A capture that can't show the desktop the thread
    /// stands on is the Locked view.
    #[cfg(feature = "dev")]
    #[test]
    fn no_control_on_a_desktop_the_capture_cant_show() {
        let clock = Clock::new();
        for to in [Desk::Prompt, Desk::Lock, Desk::Signin] {
            let mut session = under_full(&clock);
            let mut actions = act(&mut session, Event::Desktop(to), clock.at(2_000));
            actions.extend(act(&mut session, stands(1), clock.at(2_010)));
            let refused = session.handle(Event::CaptureMoved { number: 1, n: 1, result: Err(5), rebuilt: true }, clock.at(2_020));
            assert_eq!(move_lines(&refused), [("capture".into(), to.word().into(), Some(5.into()))]);
            // The capture's line says which try it was; the input thread's has no such word.
            let rebuilt = |actions: &[Action]| {
                let line = actions.iter().find_map(|action| if let Action::Log(line) = action { (line.event == "desk_move").then_some(line) } else { None });
                line.expect("a line").fields.iter().find(|(name, _)| *name == "rebuilt").map(|(_, value)| value.clone())
            };
            assert_eq!(rebuilt(&refused), Some(true.into()));
            actions.extend(split(refused).0);
            assert!(!gives_control(&actions), "{to:?}: {actions:?}");
            assert_eq!(states(&actions), [HelperMessage::State(Showing::Locked)], "{to:?}");
            assert_eq!(session.desk(), Desk::Unreachable);
            // A new ask is refused there, the lock screen's too.
            let actions = act(&mut session, ask(2), clock.at(2_500));
            assert!(actions.contains(&no(2, CtlNo::State)) && !gives_control(&actions), "{to:?}: {actions:?}");
            // The normal desktop again: both move back, and the page hears `live`.
            assert_eq!(states(&moved(&mut session, 2, Desk::Normal, clock.at(2_900))), [HelperMessage::State(Showing::Live)]);
        }
    }

    /// Reading 3: each epoch on the secure desktop begins with the wait, also when the capture was
    /// lost there and opened again before the watcher looked: one prompt may have followed another.
    #[cfg(feature = "dev")]
    #[test]
    fn a_lost_capture_at_a_prompt_runs_the_wait_again() {
        use crate::desk::SECURE_WAIT;
        let clock = Clock::new();
        let waits = |epoch| input(InputOrder::Begin { g: 1, can: Can::ALL, epoch, w: WIDTH, h: HEIGHT, quiet: SECURE_WAIT });
        let mut session = under_full(&clock);
        moved(&mut session, 1, Desk::Prompt, clock.at(2_000));
        // Lost and said so, then back.
        session.handle(capture(Showing::NoSignal), clock.at(5_000));
        assert!(act(&mut session, capture(Showing::Live), clock.at(5_100)).contains(&waits(3)));
        // Lost and opened again at once, with no picture missed.
        assert_eq!(act(&mut session, Event::CaptureAgain { number: 1 }, clock.at(9_000)), [waits(4), on(1, 4, OnReason::Back)]);
        // Not on the normal desktop, not during a move, and not for a session that is over.
        assert_eq!(act(&mut session, Event::CaptureAgain { number: 7 }, clock.at(9_100)), []);
        session.handle(Event::Desktop(Desk::Normal), clock.at(9_200));
        assert_eq!(act(&mut session, Event::CaptureAgain { number: 1 }, clock.at(9_210)), []);
        session.handle(stands(2), clock.at(9_220));
        session.handle(shows(2), clock.at(9_230));
        assert_eq!(act(&mut session, Event::CaptureAgain { number: 1 }, clock.at(9_300)), []);
    }

    /// The desktop changes again before both threads stand on the one before: only the newest move
    /// counts, and one that ends where it began still goes on in a new epoch, as the gate was shut.
    #[cfg(feature = "dev")]
    #[test]
    fn a_change_during_a_move_starts_a_new_move_and_the_old_ones_results_are_nothing() {
        let clock = Clock::new();
        let mut session = under_full(&clock);
        session.handle(Event::Desktop(Desk::Prompt), clock.at(2_000));
        session.handle(stands(1), clock.at(2_010));
        assert_eq!(act(&mut session, Event::Desktop(Desk::Normal), clock.at(2_020)), [moves(2, Desk::Normal)]);
        assert_eq!(session.handle(shows(1), clock.at(2_030)), []);
        assert_eq!(act(&mut session, stands(2), clock.at(2_040)), [Action::MoveCapture { number: 1, n: 2, to: Desk::Normal }]);
        assert_eq!(
            act(&mut session, shows(2), clock.at(2_050)),
            [input(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 2, w: WIDTH, h: HEIGHT, quiet: Duration::ZERO }), on(1, 2, OnReason::Back)]
        );
        // A prompt that reads as a lock during its move: the grant ends at once, and the page never
        // hears of the prompt.
        let mut actions = act(&mut session, Event::Desktop(Desk::Prompt), clock.at(3_000));
        actions.extend(act(&mut session, Event::Desktop(Desk::Lock), clock.at(3_050)));
        assert!(actions.contains(&off(1, OffReason::Locked)), "{actions:?}");
        actions.extend(act(&mut session, stands(3), clock.at(3_060)));
        actions.extend(act(&mut session, stands(4), clock.at(3_070)));
        actions.extend(act(&mut session, shows(4), clock.at(3_080)));
        assert_eq!(states(&actions), [HelperMessage::LiveOn(Screen::Lock)]);
        assert!(!gives_control(&actions), "{actions:?}");
        // The capture's own trouble around the change is not told: the move tells what shows.
        session.handle(Event::Desktop(Desk::Normal), clock.at(4_000));
        assert_eq!(states(&act(&mut session, capture(Showing::NoSignal), clock.at(4_010))), []);
    }

    /// A new size during a move: the page hears the size, and no epoch begins before the move ends.
    #[cfg(feature = "dev")]
    #[test]
    fn a_new_size_during_a_move_begins_no_epoch() {
        use crate::desk::SECURE_WAIT;
        let clock = Clock::new();
        let mut session = under_full(&clock);
        session.handle(Event::Desktop(Desk::Prompt), clock.at(2_000));
        session.handle(stands(1), clock.at(2_010));
        assert_eq!(act(&mut session, ready(1, NEW_WIDTH, NEW_HEIGHT), clock.at(2_020)), [ctl(hello_ctl(NEW_WIDTH, NEW_HEIGHT))]);
        let begin = |epoch| input(InputOrder::Begin { g: 1, can: Can::ALL, epoch, w: NEW_WIDTH, h: NEW_HEIGHT, quiet: SECURE_WAIT });
        assert!(act(&mut session, shows(1), clock.at(2_030)).contains(&begin(2)));
    }

    /// With no video there is no capture to move. A session that ends or begins during a move: the
    /// new one's capture is moved, and nothing waits for one that is gone.
    #[cfg(feature = "dev")]
    #[test]
    fn a_move_needs_no_session_and_follows_the_newest_ones_capture() {
        let clock = Clock::new();
        // No session: the thread's move is enough.
        let mut session = new_session(&clock, counts(0));
        session.enable_control(bonded());
        session.set_reach(Reach::Full);
        session.handle(Event::Desktop(Desk::Lock), clock.at(100));
        session.handle(stands(1), clock.at(110));
        assert_eq!(session.desk(), Desk::Lock);
        // The session ends while its capture moves: the desktop counts as reached.
        let mut session = under_full(&clock);
        session.handle(Event::Desktop(Desk::Lock), clock.at(2_000));
        session.handle(stands(1), clock.at(2_010));
        session.handle(Event::StopWatching, clock.at(2_020));
        assert_eq!(session.desk(), Desk::Lock);
        // Another one takes its place: its capture gets the order, after it is started.
        let mut session = under_full(&clock);
        session.handle(Event::Desktop(Desk::Lock), clock.at(2_000));
        session.handle(stands(1), clock.at(2_010));
        let actions = act(&mut session, Event::Start { sid: sid(2), t: NOON + 2 }, clock.at(2_020));
        let started = actions.iter().position(|action| matches!(action, Action::StartVideo { number: 2, .. }));
        let ordered = actions.iter().position(|action| *action == Action::MoveCapture { number: 2, n: 1, to: Desk::Lock });
        assert!(started.is_some() && started < ordered, "{actions:?}");
        assert_eq!(session.desk(), Desk::Normal);
        session.handle(Event::CaptureMoved { number: 2, n: 1, result: Ok(()), rebuilt: false }, clock.at(2_030));
        assert_eq!(session.desk(), Desk::Lock);
    }

    /// Under normal a change of desktop is stage 2's own events: a prompt is the capture's Secure,
    /// the lock screen and the sign-in screen are a lock, the normal desktop is the unlock and the
    /// capture back.
    #[cfg(feature = "dev")]
    #[test]
    fn under_normal_a_change_of_desktop_is_stage_2s_lock_and_prompt() {
        use crate::desk::Desk;
        let clock = Clock::new();
        let run = |session: &mut Session, events: &[Event], ms: u64| -> Vec<Action> {
            events.iter().flat_map(|event| session.handle(event.clone(), clock.at(ms))).collect()
        };
        for (to, stage_2) in [
            (Desk::Prompt, vec![capture(Showing::Secure)]),
            (Desk::Unreachable, vec![capture(Showing::Secure)]),
            (Desk::Lock, vec![Event::Locked(true)]),
            (Desk::Signin, vec![Event::Locked(true)]),
        ] {
            let (mut one, mut two) = (controlled(&clock), controlled(&clock));
            assert_eq!(run(&mut one, &[Event::Desktop(to)], 2_000), run(&mut two, &stage_2, 2_000), "{to:?}");
            let back = [Event::Locked(false), capture(Showing::Live)];
            assert_eq!(run(&mut one, &[Event::Desktop(Desk::Normal)], 3_000), run(&mut two, &back, 3_000), "{to:?} and back");
            assert_eq!(one.control_view(), two.control_view(), "{to:?}");
        }
    }

    #[test]
    fn paused_past_60_s_ends_the_session_and_the_grant() {
        let clock = Clock::new();
        let mut session = paused(&clock);
        // No message from the phone ever again: the session's own clock is due at the limit.
        assert_eq!(session.next_deadline().map(|at| at <= clock.instant(62_000)), Some(true));
        let mut ticks = Vec::new();
        for ms in (2_400..62_000).step_by(1_000) {
            ticks.extend(act(&mut session, Event::Tick { totals: None }, clock.at(ms)));
        }
        assert!(!ticks.iter().any(|action| matches!(action, Action::Input { .. } | Action::CloseInp { .. })), "{ticks:?}");
        assert_eq!(session.control_view().and_then(|view| view.since), Some(NOON + 1));
        let (actions, lines) = split(session.handle(Event::Tick { totals: None }, clock.at(62_000)));
        let mut expected = ended(1, Some(Trigger::Link), None);
        expected.extend([
            bye(ByeReason::Hidden),
            Action::CloseLink { number: 1 },
            Action::StopVideo { number: 1 },
            Action::KeepAwake(false),
            Action::Tray(view(Icon::Idle, "Ready")),
        ]);
        assert_eq!(actions, expected);
        assert!(lines.contains(&"ctl_ended".to_string()), "{lines:?}");
        assert_eq!(session.control_view().and_then(|view| view.since), None);
        // A resume after it finds no session.
        assert_eq!(act(&mut session, phone(PhoneMessage::Resume), clock.at(63_000)), []);
    }

    #[test]
    fn paused_while_asking_abandons_the_ask_and_a_grant_on_its_way_is_never_given() {
        let clock = Clock::new();
        let mut session = watched_with(&clock, bonded());
        session.handle(ask(1), clock.at(1_000));
        session.handle(Event::SelfChecked { g: 1, result: Ok(None) }, clock.at(1_020));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(1_040));
        assert_eq!(
            act(&mut session, phone(PhoneMessage::Pause), clock.at(1_050)),
            [give_back(1), no(1, CtlNo::State), video(VideoOrder::Pause), Action::Tray(view(Icon::Paused, "Paused"))]
        );
        // `inp`'s result comes after: it is only closed.
        assert_eq!(
            act(&mut session, Event::InpAdded { number: 1, g: 1, added: true }, clock.at(1_100)),
            [Action::CloseInp { number: 1, g: 1 }]
        );
        assert_eq!(session.control_view().and_then(|view| view.since), None);
    }

    #[test]
    fn a_new_size_starts_a_new_epoch_before_hello_then_says_back() {
        let clock = Clock::new();
        let mut session = controlled(&clock);
        assert_eq!(
            act(&mut session, ready(1, NEW_WIDTH, NEW_HEIGHT), clock.at(2_000)),
            [
                input(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 2, w: NEW_WIDTH, h: NEW_HEIGHT, quiet: Duration::ZERO }),
                ctl(hello_ctl(NEW_WIDTH, NEW_HEIGHT)),
                on(1, 2, OnReason::Back),
            ]
        );
    }

    #[test]
    fn every_ending_of_the_session_ends_the_grant_first_without_a_word() {
        let clock = Clock::new();
        let link_end = ended(1, Some(Trigger::Link), None);
        let quit_end = ended(1, Some(Trigger::Quit), None);
        let cases: Vec<(Event, Vec<Action>)> = vec![
            (phone(PhoneMessage::Bye("closed".into())), link_end.clone()),
            (Event::StopWatching, link_end.clone()),
            (Event::PairingChanged { paired: true, bond: None, allow: false }, link_end.clone()),
            (Event::Start { sid: sid(2), t: NOON + 2 }, link_end.clone()),
            (Event::LinkClosed { number: 1, reason: CloseReason::Silent }, link_end.clone()),
            (Event::Quit, quit_end),
        ];
        for (event, first) in cases {
            let mut session = controlled(&clock);
            let actions = act(&mut session, event.clone(), clock.at(2_000));
            assert_eq!(actions[..first.len()], first[..], "{event:?}");
            // No `control` off goes to the page: `bye` says it all.
            assert!(!actions.iter().any(|action| matches!(action, Action::SendCtl { message: HelperMessage::Control(_), .. })));
            assert_eq!(session.control_view().and_then(|view| view.since), None, "{event:?}");
        }
        // The session's end ends an ask that is setting up, silently.
        let mut session = watched_with(&clock, bonded());
        session.handle(ask(1), clock.at(1_000));
        let actions = act(&mut session, Event::StopWatching, clock.at(1_100));
        assert!(!actions.iter().any(|action| matches!(action, Action::SendCtl { message: HelperMessage::CtlNo { .. }, .. })));
    }

    #[test]
    fn the_pairing_changing_takes_the_bond_and_the_tick() {
        let clock = Clock::new();
        let mut session = controlled(&clock);
        session.handle(Event::PairingChanged { paired: true, bond: None, allow: false }, clock.at(2_000));
        let view = session.control_view().expect("control");
        assert!(!view.bonded && !view.allow);
    }

    #[test]
    fn a_stop_at_the_pc_ends_the_grant_and_unticks_allow_control() {
        let clock = Clock::new();
        for (event, reason, by) in [
            (Event::StopControl(StopBy::Hotkey), OffReason::Hotkey, "hotkey"),
            (Event::StopControl(StopBy::Tray), OffReason::Tray, "stop"),
            (Event::AllowControl { on: false }, OffReason::AllowOff, "tray"),
        ] {
            let mut session = controlled(&clock);
            let (actions, lines) = split(session.handle(event.clone(), clock.at(2_000)));
            let mut expected = ended(1, Some(Trigger::Ended), Some(reason));
            expected.extend([ctl_state(true, false), watching_again()]);
            assert_eq!(actions, expected, "{event:?}");
            assert!(lines.contains(&"allow_control".to_string()), "{by}");
            assert!(!session.control_view().expect("control").allow);
            // Viewing goes on.
            assert_eq!(session.tray_view(), view(Icon::Watching, "Someone is watching"));
        }
    }

    /// A stop at the PC unticks Allow control and the next ask is refused, also when the control
    /// file can't be written: the untick stands for the run.
    #[test]
    fn a_stop_unticks_allow_control_also_when_the_control_file_cant_be_written() {
        let clock = Clock::new();
        for event in [Event::StopControl(StopBy::Hotkey), Event::StopControl(StopBy::Tray), Event::AllowControl { on: false }] {
            let temp = TempFolder::new();
            let store = Store::at(temp.path().to_path_buf());
            let id = "AAECAwQFBgcICQoLDA0ODw";
            let (mut keep, _) = FileKeep::open(&store, Holds::Pairing(id.into()));
            keep.write_bond(&made(NOON)).unwrap();
            keep.save_allow(true).unwrap();
            std::fs::create_dir(temp.path().join("screen-control.json.tmp")).unwrap();
            let mut session = controlled(&clock);
            let mut tried = 0;
            for action in session.handle(event.clone(), clock.at(2_000)) {
                if let Action::Allow { on, .. } = action {
                    assert!(keep.save_allow(on).is_err(), "{event:?}");
                    tried += 1;
                }
            }
            assert_eq!(tried, 1, "{event:?}");
            assert!(!keep.allow(), "{event:?}");
            assert!(!session.control_view().unwrap().allow, "{event:?}");
            assert_eq!(act(&mut session, ask(2), clock.at(3_000)), [Action::PublishGrant(2), no(2, CtlNo::Off)], "{event:?}");
        }
    }

    #[test]
    fn ctl_end_and_lock_pc_end_the_grant() {
        let clock = Clock::new();
        let mut session = controlled(&clock);
        let mut expected = ended(1, Some(Trigger::Ended), Some(OffReason::Ended));
        expected.push(watching_again());
        assert_eq!(act(&mut session, phone(PhoneMessage::CtlEnd), clock.at(2_000)), expected);
        let mut session = controlled(&clock);
        let mut expected = vec![Action::RaiseStop];
        expected.extend(ended(1, Some(Trigger::Ended), Some(OffReason::LockPc)));
        expected.extend([Action::LockPc { number: 1, g: 1 }, watching_again()]);
        assert_eq!(act(&mut session, phone(PhoneMessage::LockPc), clock.at(2_000)), expected);
        // Taken only during a grant.
        assert_eq!(act(&mut session, phone(PhoneMessage::LockPc), clock.at(3_000)), []);
        // 2 s after the ask the core's own read says unlocked: the page hears it once, and the log
        // has the line. Locked: only the line.
        let checked = |locked| Event::LockChecked { number: 1, g: 1, asked: true, locked };
        assert_eq!(act(&mut session, checked(false), clock.at(4_000)), [ctl(HelperMessage::NotLocked)]);
        assert_eq!(logs(&mut session, checked(false), clock.at(4_100)).len(), 1);
        assert_eq!(act(&mut session, checked(true), clock.at(4_200)), []);
    }

    #[test]
    fn the_input_thread_ending_a_grant_says_off_and_cleans_up() {
        let clock = Clock::new();
        for (why, reason) in [(InputEnd::Protocol, OffReason::Protocol), (InputEnd::SelfCheck(2), OffReason::Dpi), (InputEnd::Failed, OffReason::Error)] {
            let mut session = controlled(&clock);
            let mut expected = ended(1, None, Some(reason));
            expected.push(watching_again());
            assert_eq!(act(&mut session, Event::InputEnded { g: 1, why }, clock.at(2_000)), expected);
        }
    }

    // ---- The bond: the unbonded link, and the bond's messages through the session ---------

    /// The page's fingerprints and its random number nP, made up.
    const PRINTS: Prints = Prints { pc: [0xc1; 32], phone: [0xd2; 32] };
    const N_P: [u8; 32] = [0x3c; 32];
    const FINISHING: &str = "A phone is finishing pairing";

    /// The first `nH` the counting source gives: 1 to 32.
    fn first_n_h() -> [u8; 32] {
        std::array::from_fn(|at| at as u8 + 1)
    }

    /// The code both screens show for session 1's first try.
    fn the_code() -> Code {
        Code::of(&bond::transcript(&PRINTS, &sid(1), &N_P, &first_n_h()).unwrap())
    }

    /// The bond the counting source makes at Matches, after the first `nH`: b from 33, the up
    /// channel's bytes from 65, the down channel's from 81.
    fn made(unix: u64) -> Made {
        let from = |first: u8| move |at: usize| at as u8 + first;
        Made {
            secret: Secret(std::array::from_fn(from(33))),
            up: bond::channel_name(&std::array::from_fn(from(65))),
            down: bond::channel_name(&std::array::from_fn(from(81))),
            made: unix,
        }
    }

    fn fresh() -> BondSetup {
        BondSetup { saved: None, bonded: false, file_time: None, unreadable: false }
    }

    fn record(seen: u64, starts: u32, tries: u32, dead: bool) -> Action {
        Action::KeepRecord(Record { seen, starts, tries, dead })
    }

    fn say(say: Say) -> Action {
        ctl(HelperMessage::Bond(say))
    }

    fn bond_ask() -> Event {
        phone(PhoneMessage::BondAsk { c: Unshown(base64::encode_url(&bond::commitment(&N_P).unwrap())) })
    }

    fn bond_open() -> Event {
        phone(PhoneMessage::BondOpen { n: Unshown(base64::encode_url(&N_P)) })
    }

    /// Whether an action starts or drives a video thread, keeps the PC awake or shows the watching
    /// notice: none may come for an unbonded link.
    fn pictures(action: &Action) -> bool {
        matches!(
            action,
            Action::StartVideo { .. } | Action::BeginVideo { .. } | Action::Video { .. } | Action::KeepAwake(_) | Action::Notify
        )
    }

    /// A build that speaks control, with a pairing first seen at the clock's zero and no bond.
    fn unbonded(clock: &Clock) -> Session {
        let mut session = new_session(clock, Counts::default());
        session.enable_control(ControlSetup { elevated: false, bonded: false, allow: false });
        session.enable_bond(fresh(), clock.at(0));
        session
    }

    /// Session 1 under the QR key: started at 0, offered at 100, answered at 200, its
    /// fingerprints and link at 300, `ctl` open at 400. Every action, in order.
    fn bonding_with(clock: &Clock, prints: Option<Prints>) -> (Session, Vec<Action>) {
        let mut session = unbonded(clock);
        let mut all = Vec::new();
        for (ms, event) in [
            (0, Event::Start { sid: sid(1), t: NOON }),
            (100, offer(1)),
            (150, Event::Published { number: 1, outcome: Ok(()) }),
            (200, answer(1, NOON)),
            (290, Event::Prints { number: 1, prints }),
            (300, Event::Connected { number: 1, profile: Profile::High }),
            (400, ctl_open(1)),
        ] {
            all.extend(session.handle(event, clock.at(ms)));
        }
        (session, all)
    }

    fn bonding(clock: &Clock) -> Session {
        bonding_with(clock, Some(PRINTS)).0
    }

    /// Session 1's bond up to its code window: asked at 1 s, opened at 2 s, shown at 2.1 s.
    fn code_shown(clock: &Clock) -> Session {
        let mut session = bonding(clock);
        session.handle(bond_ask(), clock.at(1_000));
        session.handle(bond_open(), clock.at(2_000));
        session.handle(Event::CodeShown { window: 1, hidden: Some(Hidden::NoWindow) }, clock.at(2_100));
        session
    }

    /// Session 1's bond past Matches (4.2 s) and the bond file (4.3 s): `bond_key` went out.
    fn key_sent(clock: &Clock) -> Session {
        let mut session = code_shown(clock);
        session.handle(Event::CodeAnswer { window: 1, answer: CodeAnswer::Matches }, clock.at(4_200));
        session.handle(Event::BondWritten { ok: true }, clock.at(4_300));
        session
    }

    /// The session hands each window's number to the bond: an answer for a window that isn't
    /// the one up counts for nothing. A new pairing's bond numbers its windows on from the old
    /// one's.
    #[test]
    fn an_answer_for_another_code_window_counts_for_nothing() {
        let clock = Clock::new();
        let mut session = code_shown(&clock);
        for answer in [CodeAnswer::Matches, CodeAnswer::Mismatch, CodeAnswer::Closed] {
            assert_eq!(session.handle(Event::CodeAnswer { window: 2, answer }, clock.at(4_200)), [], "{answer:?}");
        }
        let actions = session.handle(Event::CodeAnswer { window: 1, answer: CodeAnswer::Matches }, clock.at(4_200));
        assert!(actions.iter().any(|action| matches!(action, Action::WriteBond(_))), "{actions:?}");
        let mut session = code_shown(&clock);
        session.handle(Event::PairingChanged { paired: true, bond: Some(fresh()), allow: false }, clock.at(3_000));
        assert_eq!(session.bond.as_ref().map(Bond::windows), Some(1));
    }

    #[test]
    fn a_pairing_without_a_bond_is_seen_and_its_window_kept() {
        let clock = Clock::new();
        let mut session = new_session(&clock, Counts::default());
        session.enable_control(ControlSetup { elevated: false, bonded: false, allow: false });
        let (actions, lines) = split(session.enable_bond(fresh(), clock.at(0)));
        assert_eq!(actions, [record(NOON, 0, 0, false)]);
        assert_eq!(lines, ["pairing_seen"]);
        assert_eq!(session.tray_view(), view(Icon::Idle, "Ready"));
        // The window's end is the bond's next deadline.
        assert_eq!(session.next_deadline(), Some(clock.instant(600_000)));
    }

    /// Full access, build step 3: under full a lock is a screen of its own, and the bond's code must
    /// still not be shown at a PC nobody has unlocked: not on the lock screen, not on the sign-in
    /// screen, and not during the move there.
    #[cfg(feature = "dev")]
    #[test]
    fn no_bond_begins_at_a_locked_pc_under_full() {
        let clock = Clock::new();
        for to in [Desk::Lock, Desk::Signin] {
            let mut session = bonding(&clock);
            session.set_reach(Reach::Full);
            session.handle(Event::Desktop(to), clock.at(900));
            let refused = [ctl(HelperMessage::Bond(Say::No(BondNo::Locked)))];
            assert_eq!(act(&mut session, bond_ask(), clock.at(1_000))[..1], refused, "{to:?}");
            session.handle(Event::InputMoved { n: 1, result: Ok(()) }, clock.at(1_100));
            assert_eq!(session.desk(), to);
            assert_eq!(act(&mut session, bond_ask(), clock.at(1_200))[..1], refused, "{to:?}");
        }
    }

    /// No frame: an unbonded start starts no video thread, its offer goes out once the link alone
    /// is ready, and the link is Live for `stats`, `pong` and the pause limit only.
    #[test]
    fn an_unbonded_link_starts_no_video_so_no_frame() {
        let clock = Clock::new();
        let mut session = unbonded(&clock);
        let (actions, lines) = split(session.handle(Event::Start { sid: sid(1), t: NOON }, clock.at(0)));
        assert_eq!(actions, [record(NOON, 1, 0, false), Action::SaveNewestT(Some(NOON)), Action::StartLink { number: 1, outside: None }]);
        assert_eq!(lines, ["start"]);
        // The offer doesn't wait for a video that never comes.
        let actions = act(&mut session, offer(1), clock.at(100));
        assert!(matches!(actions.first(), Some(Action::Publish { number: 1, message: Down::Offer { .. } })), "{actions:?}");
        session.handle(Event::Published { number: 1, outcome: Ok(()) }, clock.at(150));
        session.handle(answer(1, NOON), clock.at(200));
        session.handle(Event::Prints { number: 1, prints: Some(PRINTS) }, clock.at(290));
        // Linked: no pictures begin, the PC isn't kept awake and nobody is said to be watching.
        let (actions, lines) = split(session.handle(Event::Connected { number: 1, profile: Profile::High }, clock.at(300)));
        assert_eq!(actions, [Action::Tray(view(Icon::Idle, FINISHING))]);
        assert_eq!(lines, ["connected"]);
        // `hello` with no size, then `ctl_state` with no bond, then `state` / `unbonded`.
        assert_eq!(
            act(&mut session, ctl_open(1), clock.at(400)),
            [ctl(hello_ctl(0, 0)), ctl_state(false, false), ctl(HelperMessage::State(Showing::Unbonded))]
        );
        // Each second's `stats`, all zeros but the estimate, and no bitrate step.
        assert_eq!(act(&mut session, tick(bytes(0)), clock.at(1_300)), [stats(0.0, START_ESTIMATE, 0.0, 0)]);
        assert_eq!(act(&mut session, Event::Estimate { number: 1, bps: 20_000_000 }, clock.at(1_400)), []);
        assert_eq!(act(&mut session, tick(bytes(0)), clock.at(2_300)), [stats(0.0, 20_000_000, 0.0, 0)]);
        // Nothing orders a picture: a key frame, a pause and a resume, a lock and an unlock.
        for (ms, event) in [
            (2_400, Event::KeyframeWanted { number: 1 }),
            (2_500, phone(PhoneMessage::Pause)),
            (2_600, phone(PhoneMessage::Resume)),
            (2_700, Event::Locked(true)),
            (2_800, Event::Locked(false)),
            (3_300, tick(bytes(0))),
        ] {
            let actions = act(&mut session, event.clone(), clock.at(ms));
            assert!(!actions.iter().any(pictures), "{event:?}: {actions:?}");
        }
        // `pong` still answers.
        let actions = act(&mut session, phone(PhoneMessage::Ping { id: 9, t0: 1.0 }), clock.at(3_400));
        assert_eq!(actions, [ctl(HelperMessage::Pong { id: 9, t1: 3_400.0 })]);
        assert_eq!(session.tray_view(), view(Icon::Idle, FINISHING));
    }

    /// No shape: the pointer's shapes come from the video thread, which an unbonded link never
    /// has; one that came anyway would not be sent.
    #[test]
    fn an_unbonded_link_sends_no_shape() {
        let clock = Clock::new();
        let mut session = unbonded(&clock);
        session.handle(Event::Start { sid: sid(1), t: NOON }, clock.at(0));
        session.handle(offer(1), clock.at(100));
        session.handle(answer(1, NOON), clock.at(200));
        session.handle(Event::Connected { number: 1, profile: Profile::High }, clock.at(300));
        // Before `ctl` opens: not kept for it.
        assert_eq!(act(&mut session, Event::Shape { number: 1, shape: shape(1) }, clock.at(350)), []);
        let actions = act(&mut session, ctl_open(1), clock.at(400));
        assert!(!actions.iter().any(|action| matches!(action, Action::SendCtl { message: HelperMessage::Shape(_), .. })), "{actions:?}");
        // After: not sent.
        assert_eq!(act(&mut session, Event::Shape { number: 1, shape: shape(2) }, clock.at(500)), []);
    }

    /// No fast packet: the link's sender leaves the session thread only with `StartVideo` (to the
    /// video thread, the one writer of `fast`) and with `AddInp` (to the input thread, for a
    /// grant). An unbonded link gets neither, also when its page asks for control.
    #[test]
    fn an_unbonded_link_hands_its_link_to_no_thread_so_no_fast_packet() {
        let clock = Clock::new();
        let (mut session, mut all) = bonding_with(&clock, Some(PRINTS));
        let (actions, lines) = split(session.handle(ask(1), clock.at(1_000)));
        assert_eq!(actions, [Action::PublishGrant(1), no(1, CtlNo::NotBonded)]);
        assert_eq!(lines, ["ctl_asked", "ctl_refused"]);
        all.extend(actions);
        all.extend(session.handle(tick(bytes(0)), clock.at(1_300)));
        all.extend(session.handle(Event::Quit, clock.at(2_000)));
        let handed = |action: &&Action| matches!(action, Action::StartVideo { .. } | Action::AddInp { .. });
        assert_eq!(all.iter().filter(handed).count(), 0, "{all:?}");
        assert!(!all.iter().any(pictures), "{all:?}");
    }

    /// The bond in its own session: the design's steps 3 to 12, then viewing and control under
    /// the bond's keys in the next session (F12: never on the bond's own).
    #[test]
    fn the_bond_runs_in_its_own_session_and_the_next_session_is_under_the_bond() {
        let clock = Clock::new();
        let mut session = bonding(&clock);
        // Step 5: a try is counted and `bond_nonce` goes out.
        let (actions, lines) = split(session.handle(bond_ask(), clock.at(1_000)));
        assert_eq!(actions, [record(NOON, 1, 1, false), say(Say::Nonce(first_n_h()))]);
        assert_eq!(lines, ["bond_asked"]);
        // Step 7: the code window, then `bond_show` once it is up.
        assert_eq!(act(&mut session, bond_open(), clock.at(2_000)), [Action::ShowCode { number: 1, window: 1, code: the_code(), again: false }]);
        let (actions, lines) = split(session.handle(Event::CodeShown { window: 1, hidden: Some(Hidden::NoWindow) }, clock.at(2_100)));
        assert_eq!(actions, [say(Say::Show(120))]);
        assert_eq!(lines, ["bond_shown"]);
        // No grant before the bond is made.
        assert_eq!(act(&mut session, ask(1), clock.at(2_200)), [Action::PublishGrant(1), no(1, CtlNo::NotBonded)]);
        // Matches is greyed for 2 s.
        assert_eq!(act(&mut session, Event::CodeAnswer { window: 1, answer: CodeAnswer::Matches }, clock.at(3_000)), []);
        // Step 10: the bond file first.
        let (actions, lines) = split(session.handle(Event::CodeAnswer { window: 1, answer: CodeAnswer::Matches }, clock.at(4_200)));
        assert_eq!(actions, [Action::CloseCode, Action::WriteBond(made(NOON + 4))]);
        assert_eq!(lines, ["bond_answer"]);
        // Written: the keys and channels switch, the seen list and newest `t` go, then `bond_key`.
        assert_eq!(
            act(&mut session, Event::BondWritten { ok: true }, clock.at(4_300)),
            [Action::Bonded(made(NOON + 4)), Action::SaveNewestT(None), say(Say::Key(made(NOON + 4)))]
        );
        let pc = session.control_view().unwrap();
        assert!(pc.bonded && !pc.allow);
        // F12: a bond exists, but this session began under the QR key.
        assert_eq!(act(&mut session, ask(2), clock.at(5_000)), [Action::PublishGrant(2), no(2, CtlNo::NotBonded)]);
        // Step 12: `bond_kept` ticks Allow control, by the bond, and the page hears it.
        let (actions, lines) = split(session.handle(phone(PhoneMessage::BondKept), clock.at(6_000)));
        assert_eq!(actions, [ctl_state(true, true)]);
        assert_eq!(lines, ["allow_control", "bond_made"]);
        // Still never on this session.
        assert_eq!(act(&mut session, ask(3), clock.at(6_500)), [Action::PublishGrant(3), no(3, CtlNo::NotBonded)]);
        // Step 13: the page closes it.
        assert_eq!(
            act(&mut session, phone(PhoneMessage::Bye("closed".into())), clock.at(7_000)),
            [Action::CloseLink { number: 1 }, Action::Tray(view(Icon::Idle, "Ready"))]
        );
        // View screen: a start under the bond, with the old newest `t` forgotten, is stage 1's.
        let (actions, lines) = split(session.handle(Event::Start { sid: sid(2), t: NOON }, clock.at(8_000)));
        assert_eq!(
            actions,
            [Action::SaveNewestT(Some(NOON)), Action::StartVideo { number: 2, locked: false }, Action::StartLink { number: 2, outside: None }]
        );
        assert_eq!(lines, ["start"]);
        session.handle(ready(2, WIDTH, HEIGHT), clock.at(8_050));
        session.handle(offer(2), clock.at(8_100));
        session.handle(answer(2, NOON), clock.at(8_200));
        let actions = act(&mut session, Event::Connected { number: 2, profile: Profile::High }, clock.at(8_300));
        assert!(actions.contains(&Action::BeginVideo { number: 2, profile: Profile::High }), "{actions:?}");
        let to_2 = |message| Action::SendCtl { number: 2, message };
        assert_eq!(
            act(&mut session, ctl_open(2), clock.at(8_400)),
            [to_2(hello_ctl(WIDTH, HEIGHT)), to_2(HelperMessage::CtlState { bonded: true, allow: true }), to_2(HelperMessage::State(Showing::Live))]
        );
        // A `bond_ask` there hears that a bond exists.
        let bond_ask_2 = Event::Phone { number: 2, message: PhoneMessage::BondAsk { c: Unshown(base64::encode_url(&[1; 32])) } };
        assert_eq!(act(&mut session, bond_ask_2, clock.at(8_900)), [to_2(HelperMessage::Bond(Say::No(BondNo::Bonded)))]);
        // And control is granted there.
        let ask_2 = Event::Phone { number: 2, message: PhoneMessage::CtlAsk { a: 1, want: Can::ALL } };
        assert_eq!(
            act(&mut session, ask_2, clock.at(9_000)),
            [Action::PublishGrant(4), Action::Input { number: 2, order: InputOrder::SelfCheck { g: 4, w: WIDTH, h: HEIGHT } }]
        );
        // While it is set up, a `bond_ask` is busy.
        let bond_ask_3 = Event::Phone { number: 2, message: PhoneMessage::BondAsk { c: Unshown(base64::encode_url(&[1; 32])) } };
        assert_eq!(act(&mut session, bond_ask_3, clock.at(9_100)), [to_2(HelperMessage::Bond(Say::No(BondNo::Busy)))]);
    }

    #[test]
    fn a_start_under_the_qr_key_while_a_bond_runs_is_dropped_and_the_session_stays() {
        let clock = Clock::new();
        let mut session = bonding(&clock);
        session.handle(bond_ask(), clock.at(1_000));
        let (actions, lines) = split(session.handle(Event::Start { sid: sid(2), t: NOON + 1 }, clock.at(1_500)));
        assert_eq!(actions, []);
        assert_eq!(lines, ["start_dropped bond_running"]);
        let actions = act(&mut session, phone(PhoneMessage::Ping { id: 1, t0: 1.0 }), clock.at(1_600));
        assert_eq!(actions, [ctl(HelperMessage::Pong { id: 1, t1: 1_600.0 })]);
    }

    #[test]
    fn the_fifth_start_kills_the_pairing() {
        let clock = Clock::new();
        let mut session = unbonded(&clock);
        for n in 1..=4u64 {
            let actions = act(&mut session, Event::Start { sid: sid(n), t: NOON + n }, clock.at(n * 1_000));
            assert!(actions.contains(&Action::StartLink { number: n, outside: None }), "{n}: {actions:?}");
        }
        let (actions, lines) = split(session.handle(Event::Start { sid: sid(5), t: NOON + 5 }, clock.at(5_000)));
        assert_eq!(
            actions,
            [
                record(NOON, 4, 0, true),
                Action::CloseLink { number: 4 },
                Action::PairingDead,
                Action::Tray(view(Icon::NotPaired, "Pairing ran out. Pair again in RigWake Setup.")),
            ]
        );
        assert_eq!(lines, ["pairing_dead", "ended expired"]);
        // Dead stays dead.
        assert_eq!(act(&mut session, Event::Start { sid: sid(6), t: NOON + 6 }, clock.at(6_000)), []);
    }

    #[test]
    fn doesnt_match_kills_the_pairing_and_ends_the_session_with_expired() {
        let clock = Clock::new();
        let mut session = code_shown(&clock);
        let (actions, lines) = split(session.handle(Event::CodeAnswer { window: 1, answer: CodeAnswer::Mismatch }, clock.at(2_500)));
        assert_eq!(
            actions,
            [
                say(Say::No(BondNo::Mismatch)),
                Action::CloseCode,
                record(NOON, 1, 1, true),
                bye(ByeReason::Expired),
                Action::CloseLink { number: 1 },
                Action::PairingDead,
                Action::Tray(view(Icon::NotPaired, "Pairing stopped. Pair again in RigWake Setup.")),
            ]
        );
        assert_eq!(lines, ["bond_answer", "bond_refused", "pairing_dead", "ended expired"]);
    }

    #[test]
    fn the_window_running_out_kills_the_pairing() {
        let clock = Clock::new();
        let mut session = unbonded(&clock);
        let (actions, lines) = split(session.handle(Event::Tick { totals: None }, clock.at(600_000)));
        assert_eq!(
            actions,
            [record(NOON, 0, 0, true), Action::PairingDead, Action::Tray(view(Icon::NotPaired, "Pairing ran out. Pair again in RigWake Setup."))]
        );
        assert_eq!(lines, ["pairing_dead"]);
        assert_eq!(session.next_deadline(), None);
    }

    #[test]
    fn a_new_pairing_mid_bond_closes_the_code_window_and_gets_a_fresh_bond() {
        let clock = Clock::new();
        let mut session = code_shown(&clock);
        let (actions, lines) = split(session.handle(Event::PairingChanged { paired: true, bond: Some(fresh()), allow: false }, clock.at(3_000)));
        assert_eq!(
            actions,
            [
                Action::CloseCode,
                bye(ByeReason::Unpaired),
                Action::CloseLink { number: 1 },
                Action::SaveNewestT(None),
                record(NOON + 3, 0, 0, false),
                Action::Tray(view(Icon::Idle, "Ready")),
            ]
        );
        assert_eq!(lines, ["ended unpaired", "pairing_changed", "pairing_seen"]);
        // No pairing: no bond.
        let (actions, _) = split(session.handle(Event::PairingChanged { paired: false, bond: None, allow: false }, clock.at(4_000)));
        assert_eq!(actions, [Action::SaveNewestT(None), Action::Tray(view(Icon::NotPaired, "Not paired"))]);
    }

    /// A pairing that comes back with its bond kept (its file couldn't be used for a while) is
    /// bonded again, with the tick as it was kept, as at a restart, and nothing is said of it.
    /// Without a bond there is no tick, whatever is kept.
    #[test]
    fn a_pairing_back_with_its_bond_kept_is_bonded_again_with_its_kept_tick() {
        let clock = Clock::new();
        let kept = BondSetup { saved: None, bonded: true, file_time: None, unreadable: false };
        for allow in [true, false] {
            let mut session = new_session(&clock, Counts::default());
            session.enable_control(bonded());
            session.enable_bond(kept, clock.at(0));
            // No pairing for a while: no bond, and no tick.
            let lines = logs(&mut session, Event::PairingChanged { paired: false, bond: None, allow: false }, clock.at(1_000));
            assert_eq!(lines, ["allow_control", "pairing_changed"]);
            let pc = session.control_view().unwrap();
            assert!(!pc.bonded && !pc.allow);
            // Back, with its bond.
            let (actions, lines) = split(session.handle(Event::PairingChanged { paired: true, bond: Some(kept), allow }, clock.at(2_000)));
            assert_eq!(actions, [Action::SaveNewestT(None), Action::Tray(view(Icon::Idle, "Ready"))]);
            assert_eq!(lines, ["pairing_changed"]);
            let pc = session.control_view().unwrap();
            assert_eq!((pc.bonded, pc.allow), (true, allow));
            // A start under the bond is stage 1's, with the picture.
            let actions = act(&mut session, Event::Start { sid: sid(1), t: NOON }, clock.at(3_000));
            assert!(actions.contains(&Action::StartVideo { number: 1, locked: false }), "{actions:?}");
        }
        let mut session = unbonded(&clock);
        session.handle(Event::PairingChanged { paired: true, bond: Some(fresh()), allow: true }, clock.at(1_000));
        let pc = session.control_view().unwrap();
        assert!(!pc.bonded && !pc.allow);
    }

    /// The design's step 4 test: after `allow off`, a `bond_kept` sent again leaves the tick off.
    /// Off in the session, in the control file, and after a restart. What is to be kept is kept
    /// as the helper keeps it, in a made-up folder.
    #[test]
    fn after_allow_off_a_bond_kept_sent_again_leaves_the_tick_off() {
        /// What the helper does with what is to be kept; the actions and lines are given back.
        fn kept_by(keep: &mut dyn Keep, actions: Vec<Action>) -> (Vec<Action>, Vec<String>) {
            for action in &actions {
                match action {
                    Action::KeepRecord(record) => keep.save_record(*record).unwrap(),
                    Action::WriteBond(made) => keep.write_bond(made).unwrap(),
                    Action::Allow { on, .. } => assert!(keep.save_allow(*on).unwrap()),
                    _ => {}
                }
            }
            split(actions)
        }
        let clock = Clock::new();
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let id = "AAECAwQFBgcICQoLDA0ODw";
        let (mut keep, _) = FileKeep::open(&store, Holds::Pairing(id.into()));
        let mut session = code_shown(&clock);
        kept_by(&mut keep, session.handle(Event::CodeAnswer { window: 1, answer: CodeAnswer::Matches }, clock.at(4_200)));
        kept_by(&mut keep, session.handle(Event::BondWritten { ok: true }, clock.at(4_300)));
        assert!(keep.bond().is_some() && !keep.allow());
        // `bond_kept` ticks it, by the bond, and the tick is kept.
        let (actions, lines) = kept_by(&mut keep, session.handle(phone(PhoneMessage::BondKept), clock.at(6_000)));
        assert_eq!(actions, [ctl_state(true, true)]);
        assert_eq!(lines, ["allow_control", "bond_made"]);
        assert!(keep.allow());
        // `allow off`: the development stand-in for unticking it in the tray.
        let (actions, lines) = kept_by(&mut keep, session.handle(Event::AllowControl { on: false }, clock.at(6_500)));
        assert_eq!(actions, [ctl_state(true, false)]);
        assert_eq!(lines, ["allow_control"]);
        // `bond_kept` sent again: counted unread, and nothing ticks.
        let (actions, lines) = kept_by(&mut keep, session.handle(phone(PhoneMessage::BondKept), clock.at(7_000)));
        assert_eq!(actions, [Action::CtlUnread { number: 1 }]);
        assert!(lines.is_empty(), "{lines:?}");
        assert!(!session.control_view().unwrap().allow);
        assert!(!keep.allow());
        assert!(matches!(store.read_control(id), Found::Ours((_, false))));
        // After a restart, still off, and still bonded.
        let (keep, _) = FileKeep::open(&store, Holds::Pairing(id.into()));
        assert!(keep.bond().is_some() && !keep.allow());
        let mut session = new_session(&clock, Counts::default());
        session.enable_control(ControlSetup { elevated: false, bonded: keep.setup().bonded, allow: keep.allow() });
        session.enable_bond(keep.setup(), clock.at(10_000));
        let pc = session.control_view().unwrap();
        assert!(pc.bonded && !pc.allow);
    }

    /// A pairing killed before, whose control file was damaged since, with no bond: after a
    /// restart it is still dead, nothing is kept, and the damaged file is left as it is. It
    /// doesn't read as a pairing never seen, with a fresh 10 minutes.
    #[test]
    fn a_dead_pairing_whose_control_file_is_damaged_stays_dead_after_a_restart() {
        let clock = Clock::new();
        let temp = TempFolder::new();
        let store = Store::at(temp.path().to_path_buf());
        let id = "AAECAwQFBgcICQoLDA0ODw";
        store.write_control(id, Record { seen: NOON - 30, starts: 1, tries: 1, dead: true }, false).unwrap();
        let damaged = b"{\"v\":1,\"p\":\"AAECAwQFBgcICQoLDA0ODw\",\"seen\":";
        std::fs::write(store.control_file(), damaged).unwrap();
        let (mut keep, _) = FileKeep::open(&store, Holds::Pairing(id.into()));
        let mut session = new_session(&clock, Counts::default());
        session.enable_control(ControlSetup { elevated: false, bonded: false, allow: false });
        let actions = session.enable_bond(keep.setup(), clock.at(0));
        for action in &actions {
            if let Action::KeepRecord(record) = action {
                keep.save_record(*record).unwrap();
            }
        }
        assert!(actions.contains(&Action::PairingDead), "{actions:?}");
        assert!(!actions.iter().any(|action| matches!(action, Action::KeepRecord(_))), "{actions:?}");
        assert_eq!(std::fs::read(store.control_file()).unwrap(), damaged);
        // A start under the QR key gets no answer.
        let actions = session.handle(Event::Start { sid: sid(1), t: NOON }, clock.at(1_000));
        assert!(!actions.iter().any(|action| matches!(action, Action::StartLink { .. })), "{actions:?}");
    }

    #[test]
    fn bond_kept_after_an_untick_or_a_second_time_ticks_nothing_and_is_counted_unread() {
        let clock = Clock::new();
        for stop in [Event::AllowControl { on: false }, Event::StopControl(StopBy::Hotkey), Event::StopControl(StopBy::Tray)] {
            let mut session = key_sent(&clock);
            session.handle(stop.clone(), clock.at(5_000));
            assert_eq!(act(&mut session, phone(PhoneMessage::BondKept), clock.at(6_000)), [Action::CtlUnread { number: 1 }], "{stop:?}");
            assert!(!session.control_view().unwrap().allow, "{stop:?}");
        }
        let mut session = key_sent(&clock);
        session.handle(phone(PhoneMessage::BondKept), clock.at(6_000));
        assert_eq!(act(&mut session, phone(PhoneMessage::BondKept), clock.at(6_100)), [Action::CtlUnread { number: 1 }]);
        // Before Matches, too.
        let mut session = code_shown(&clock);
        assert_eq!(act(&mut session, phone(PhoneMessage::BondKept), clock.at(2_200)), [Action::CtlUnread { number: 1 }]);
    }

    #[test]
    fn the_bond_session_ends_itself_10_s_after_bond_kept() {
        let clock = Clock::new();
        let mut session = key_sent(&clock);
        session.handle(phone(PhoneMessage::BondKept), clock.at(6_000));
        let actions = act(&mut session, tick(bytes(0)), clock.at(16_000));
        assert!(actions.contains(&bye(ByeReason::Stopped)) && actions.contains(&Action::CloseLink { number: 1 }), "{actions:?}");
    }

    #[test]
    fn a_bond_written_nowhere_leaves_the_qr_key_and_the_bond_unmade() {
        let clock = Clock::new();
        let mut session = code_shown(&clock);
        session.handle(Event::CodeAnswer { window: 1, answer: CodeAnswer::Matches }, clock.at(4_200));
        let (actions, lines) = split(session.handle(Event::BondWritten { ok: false }, clock.at(4_300)));
        assert_eq!(actions, [say(Say::No(BondNo::Error))]);
        assert_eq!(lines, ["bond_refused"]);
        assert!(!session.control_view().unwrap().bonded);
        // The next start is still under the QR key.
        session.handle(phone(PhoneMessage::Bye("closed".into())), clock.at(5_000));
        let actions = act(&mut session, Event::Start { sid: sid(2), t: NOON + 6 }, clock.at(6_000));
        assert!(!actions.iter().any(pictures), "{actions:?}");
    }

    #[test]
    fn a_bond_ask_without_fingerprints_is_refused_with_error() {
        let clock = Clock::new();
        let (mut session, _) = bonding_with(&clock, None);
        let actions = session.handle(bond_ask(), clock.at(1_000));
        assert_eq!(split(actions.clone()).0, [say(Say::No(BondNo::Error))]);
        let Some(Action::Log(line)) = actions.iter().find(|action| matches!(action, Action::Log(_))) else { panic!("{actions:?}") };
        let fields = vec![("session", Value::from(1u64)), ("reason", Value::from("error")), ("what", Value::from("fingerprints"))];
        assert_eq!(line.fields, fields);
    }

    #[test]
    fn a_pairing_with_its_bond_starts_as_stage_1_did() {
        let clock = Clock::new();
        let mut session = new_session(&clock, Counts::default());
        session.enable_control(bonded());
        assert_eq!(session.enable_bond(BondSetup { saved: None, bonded: true, file_time: None, unreadable: false }, clock.at(0)), []);
        assert_eq!(session.next_deadline(), None);
        let actions = act(&mut session, Event::Start { sid: sid(1), t: NOON }, clock.at(0));
        assert!(actions.contains(&Action::StartVideo { number: 1, locked: false }), "{actions:?}");
    }

    /// The design's Logging: no line holds the code, b, nP, nH, `c`, a fingerprint or a channel
    /// name, in any of the forms they travel in.
    #[test]
    fn no_log_line_of_a_whole_bond_holds_a_code_a_key_a_nonce_or_a_name() {
        let clock = Clock::new();
        let (mut session, mut all) = bonding_with(&clock, Some(PRINTS));
        for (ms, event) in [
            (1_000, bond_ask()),
            (2_000, bond_open()),
            (2_100, Event::CodeShown { window: 1, hidden: Some(Hidden::NoWindow) }),
            (4_200, Event::CodeAnswer { window: 1, answer: CodeAnswer::Matches }),
            (4_300, Event::BondWritten { ok: true }),
            (6_000, phone(PhoneMessage::BondKept)),
            (7_000, phone(PhoneMessage::Bye("closed".into()))),
        ] {
            all.extend(session.handle(event, clock.at(ms)));
        }
        let lines: Vec<String> = all
            .iter()
            .filter_map(|action| match action {
                Action::Log(line) => Some(format!("{} {}", line.event, crate::json::object(&line.fields))),
                _ => None,
            })
            .collect();
        assert!(lines.iter().any(|line| line.starts_with("bond_made")), "{lines:?}");
        let made = made(NOON + 4);
        let c = bond::commitment(&N_P).unwrap();
        let mut secrets = vec![the_code().digits(), the_code().to_string(), made.up.as_str().into(), made.down.as_str().into()];
        for bytes in [made.secret.0, N_P, first_n_h(), c, PRINTS.pc, PRINTS.phone] {
            secrets.push(base64::encode_url(&bytes));
            secrets.push(base64::encode_std(&bytes));
            secrets.push(bytes.iter().map(|byte| format!("{byte:02x}")).collect());
            // A part is as bad as the whole.
            secrets.push(base64::encode_url(&bytes)[..12].into());
        }
        for line in &lines {
            for secret in &secrets {
                assert!(!line.contains(secret.as_str()), "{line} holds {secret}");
            }
        }
    }

    #[test]
    fn a_result_for_an_older_session_is_only_cleaned_up() {
        let clock = Clock::new();
        let mut session = watched_with(&clock, bonded());
        session.handle(ask(1), clock.at(1_000));
        session.handle(Event::SelfChecked { g: 1, result: Ok(None) }, clock.at(1_020));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(1_040));
        // A newer start ends session 1 while its `inp` is being added.
        session.handle(Event::Start { sid: sid(2), t: NOON + 1 }, clock.at(1_050));
        assert_eq!(
            act(&mut session, Event::InpAdded { number: 1, g: 1, added: true }, clock.at(1_100)),
            [Action::CloseInp { number: 1, g: 1 }]
        );
    }

    // ---- Stage 3, build step 1: form 2 ----

    fn start2(n: u64, t: u64) -> Event {
        Event::Start2 { sid: sid(n), t }
    }

    /// The fields of the log lines named `event` among `actions`.
    fn fields_of(actions: &[Action], event: &str) -> Vec<Vec<(&'static str, Value)>> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::Log(line) if line.event == event => Some(line.fields.clone()),
                _ => None,
            })
            .collect()
    }

    /// Whether the outside address was asked for.
    #[cfg(feature = "dev")]
    fn asks(actions: &[Action]) -> bool {
        actions.iter().any(|action| matches!(action, Action::AskOutside { .. }))
    }

    /// The offer the session publishes once its video is ready and its link has the offer.
    fn the_offer(session: &mut Session, number: u64, clock: &Clock, at: u64) -> Down {
        session.handle(ready(number, WIDTH, HEIGHT), clock.at(at));
        let actions = act(session, offer(number), clock.at(at + 10));
        match actions.first() {
            Some(Action::Publish { message, .. }) => message.clone(),
            other => panic!("no offer: {other:?}"),
        }
    }

    /// Today's offer text, written out as helper 0.4.0 wrote it.
    fn todays_offer_text(n: u64, t: u64) -> String {
        format!(r#"{{"y":"offer","sid":"{:016x}","t":{t},"sdp":"{OFFER}"}}"#, n)
    }

    #[test]
    fn a_form_1_start_gets_exactly_todays_offer() {
        let clock = Clock::new();
        let mut session = new_session(&clock, Counts::default());
        // Even with away on, a form 1 start is today's start.
        #[cfg(feature = "dev")]
        assert_eq!(act(&mut session, Event::Away { on: true }, clock.at(0)), []);
        let actions = session.handle(Event::Start { sid: sid(1), t: NOON }, clock.at(0));
        assert_eq!(fields_of(&actions, "start"), [vec![("session", 1.into()), ("form", 1.into())]]);
        assert_eq!(
            split(actions).0,
            [
                Action::SaveNewestT(Some(NOON)),
                Action::StartVideo { number: 1, locked: false },
                Action::StartLink { number: 1, outside: None },
            ]
        );
        let message = the_offer(&mut session, 1, &clock, 50);
        assert_eq!(message, Down::Offer { sid: sid(1), t: NOON, sdp: OFFER.into(), away: None });
        assert_eq!(envelope::down_text(&message), todays_offer_text(1, NOON));
    }

    #[test]
    fn a_form_2_start_gets_a_form_2_offer() {
        let clock = Clock::new();
        let mut session = new_session(&clock, Counts::default());
        let actions = session.handle(start2(1, NOON), clock.at(0));
        assert_eq!(fields_of(&actions, "start"), [vec![("session", 1.into()), ("form", 2.into())]]);
        let message = the_offer(&mut session, 1, &clock, 50);
        assert_eq!(message, Down::Offer { sid: sid(1), t: NOON, sdp: OFFER.into(), away: Some(false) });
        let today = todays_offer_text(1, NOON);
        assert_eq!(envelope::down_text(&message), format!("{},\"away\":false}}", today.trim_end_matches('}')));
        // A form 1 start after it gets today's offer again: the form is the start's, not the helper's.
        let mut session = new_session(&clock, Counts::default());
        session.handle(start2(1, NOON), clock.at(0));
        session.handle(Event::Start { sid: sid(2), t: NOON + 1 }, clock.at(1_000));
        assert_eq!(the_offer(&mut session, 2, &clock, 1_050), Down::Offer { sid: sid(2), t: NOON + 1, sdp: OFFER.into(), away: None });
        // With away on, the offer says so.
        #[cfg(feature = "dev")]
        {
            let mut session = new_session(&clock, Counts::default());
            session.handle(Event::Away { on: true }, clock.at(0));
            session.handle(start2(1, NOON), clock.at(0));
            session.handle(Event::Outside { number: 1, address: Some(Ipv4Addr::LOCALHOST) }, clock.at(20));
            let message = the_offer(&mut session, 1, &clock, 50);
            assert_eq!(message, Down::Offer { sid: sid(1), t: NOON, sdp: OFFER.into(), away: Some(true) });
            assert!(envelope::down_text(&message).ends_with(",\"away\":true}"));
        }
    }

    #[test]
    fn both_forms_share_the_seen_list_and_the_newest_t() {
        let clock = Clock::new();
        // Form 1 accepted, then form 2 starts.
        let mut session = started(&clock);
        for (event, why) in [
            (start2(1, NOON + 1), "replayed"),
            (start2(2, NOON), "not_newer"),
            (start2(2, NOON - 1), "not_newer"),
            (start2(2, NOON + 61), "stale"),
        ] {
            assert_eq!(split(session.handle(event, clock.at(500))), (vec![], vec![format!("start_refused {why}")]));
        }
        // Form 2 accepted, then form 1 starts.
        let mut session = new_session(&clock, Counts::default());
        session.handle(start2(1, NOON), clock.at(0));
        for (event, why) in [
            (Event::Start { sid: sid(1), t: NOON + 1 }, "replayed"),
            (Event::Start { sid: sid(2), t: NOON }, "not_newer"),
        ] {
            assert_eq!(split(session.handle(event, clock.at(500))), (vec![], vec![format!("start_refused {why}")]));
        }
        // A newer start of either form is taken.
        let actions = act(&mut session, Event::Start { sid: sid(2), t: NOON + 1 }, clock.at(1_000));
        assert!(actions.contains(&Action::StartLink { number: 2, outside: None }), "{actions:?}");
        let actions = act(&mut session, start2(3, NOON + 2), clock.at(2_000));
        assert!(actions.contains(&Action::StartLink { number: 3, outside: None }), "{actions:?}");
        assert_eq!(session.remembered.newest_t, Some(NOON + 2));
    }

    /// The page's fall back against a new helper that is only slow: the same `sid`, form 1, a newer
    /// `t`. It is refused in the log only, and the form 2 session goes on.
    #[test]
    fn a_form_1_start_with_a_seen_sid_is_replayed() {
        let clock = Clock::new();
        let mut session = new_session(&clock, Counts::default());
        session.handle(start2(1, NOON), clock.at(0));
        assert_eq!(
            split(session.handle(Event::Start { sid: sid(1), t: NOON + 4 }, clock.at(4_000))),
            (vec![], vec!["start_refused replayed".into()])
        );
        assert_eq!(the_offer(&mut session, 1, &clock, 4_500), Down::Offer { sid: sid(1), t: NOON + 4, sdp: OFFER.into(), away: Some(false) });
        assert_eq!(session.number, 1);
    }

    /// Pairing and the bond stay at home: a form 2 start under the QR key is refused before the
    /// bond's rules count it, and is not remembered.
    #[test]
    fn a_form_2_start_under_the_qr_key_is_refused() {
        let clock = Clock::new();
        let mut session = unbonded(&clock);
        #[cfg(feature = "dev")]
        session.handle(Event::Away { on: true }, clock.at(0));
        assert_eq!(split(session.handle(start2(1, NOON), clock.at(0))), (vec![], vec!["start_refused form".into()]));
        // The bond counted no start, and the same sid in form 1 is the first.
        let (actions, lines) = split(session.handle(Event::Start { sid: sid(1), t: NOON }, clock.at(10)));
        assert_eq!(actions, [record(NOON, 1, 0, false), Action::SaveNewestT(Some(NOON)), Action::StartLink { number: 1, outside: None }]);
        assert_eq!(lines, ["start"]);
        // Once bonded, form 2 is taken.
        let mut session = new_session(&clock, Counts::default());
        session.enable_control(bonded());
        session.enable_bond(BondSetup { saved: None, bonded: true, file_time: None, unreadable: false }, clock.at(0));
        let actions = act(&mut session, start2(1, NOON), clock.at(0));
        assert!(actions.contains(&Action::StartLink { number: 1, outside: None }), "{actions:?}");
    }

    #[test]
    fn with_never_a_form_2_offer_says_away_false_and_names_home_addresses_only() {
        let clock = Clock::new();
        // Away never on, as in the installed build; and on, then off again.
        let mut never = new_session(&clock, Counts::default());
        let mut off_again = new_session(&clock, Counts::default());
        #[cfg(feature = "dev")]
        {
            off_again.handle(Event::Away { on: true }, clock.at(0));
            off_again.handle(Event::Away { on: false }, clock.at(0));
        }
        for session in [&mut never, &mut off_again] {
            let (actions, lines) = split(session.handle(start2(1, NOON), clock.at(0)));
            assert_eq!(
                actions,
                [
                    Action::SaveNewestT(Some(NOON)),
                    Action::StartVideo { number: 1, locked: false },
                    Action::StartLink { number: 1, outside: None },
                ]
            );
            assert_eq!(lines, ["start"]);
            assert_eq!(the_offer(session, 1, &clock, 50), Down::Offer { sid: sid(1), t: NOON, sdp: OFFER.into(), away: Some(false) });
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn no_outside_ask_for_form_1_unticked_or_the_qr_key() {
        let clock = Clock::new();
        // Form 1, away on.
        let mut session = new_session(&clock, Counts::default());
        session.handle(Event::Away { on: true }, clock.at(0));
        let actions = act(&mut session, Event::Start { sid: sid(1), t: NOON }, clock.at(0));
        assert!(!asks(&actions) && actions.contains(&Action::StartLink { number: 1, outside: None }), "{actions:?}");
        // Form 2, away off.
        let mut session = new_session(&clock, Counts::default());
        let actions = act(&mut session, start2(1, NOON), clock.at(0));
        assert!(!asks(&actions) && actions.contains(&Action::StartLink { number: 1, outside: None }), "{actions:?}");
        // Under the QR key, away on: form 1 links at home, form 2 is refused.
        let mut session = unbonded(&clock);
        session.handle(Event::Away { on: true }, clock.at(0));
        let actions = act(&mut session, start2(1, NOON), clock.at(0));
        assert!(actions.is_empty(), "{actions:?}");
        let actions = act(&mut session, Event::Start { sid: sid(1), t: NOON }, clock.at(10));
        assert!(!asks(&actions) && actions.contains(&Action::StartLink { number: 1, outside: None }), "{actions:?}");
        // And the answer to an ask never made starts nothing.
        let actions = act(&mut session, Event::Outside { number: 1, address: Some(Ipv4Addr::LOCALHOST) }, clock.at(20));
        assert!(actions.is_empty(), "{actions:?}");
    }

    /// Rule 6: the acceptance rules and the day's count come before any outside request. The ask
    /// comes after the start is remembered, in place of the link and the video.
    #[cfg(feature = "dev")]
    #[test]
    fn the_outside_ask_comes_after_the_acceptance_rules_and_the_days_count() {
        let clock = Clock::new();
        let mut session = new_session(&clock, Counts::default());
        session.handle(Event::Away { on: true }, clock.at(0));
        let actions = session.handle(start2(1, NOON), clock.at(0));
        assert_eq!(fields_of(&actions, "start"), [vec![("session", 1.into()), ("form", 2.into())]]);
        assert_eq!(split(actions).0, [Action::SaveNewestT(Some(NOON)), Action::AskOutside { number: 1 }]);
        // Nothing is charged before the offer, and the prepare wait runs from the start.
        assert_eq!(session.budget.counts().sent, 0);
        assert_eq!(session.next_deadline(), Some(clock.instant(6_000)));
        // A newer start ends the running session first, then asks for itself.
        let actions = act(&mut session, start2(2, NOON + 1), clock.at(1_000));
        let at = |wanted: &Action| actions.iter().position(|action| action == wanted);
        let (closed, remembered, asked) = (
            at(&Action::CloseLink { number: 1 }),
            at(&Action::SaveNewestT(Some(NOON + 1))),
            at(&Action::AskOutside { number: 2 }),
        );
        assert!(closed.is_some() && closed < remembered && remembered < asked && asked == Some(actions.len() - 1), "{actions:?}");
        assert!(!actions.iter().any(|action| matches!(action, Action::StartLink { .. } | Action::StartVideo { .. })), "{actions:?}");
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_held_or_refused_start_asks_nothing() {
        let clock = Clock::new();
        let away = |mut session: Session| {
            session.handle(Event::Away { on: true }, clock.at(0));
            session
        };
        // Not paired.
        let mut session =
            away(Session::new(config(&clock), false, false, Remembered::new(None, PROCESS_START), Budget::new(Counts::default())));
        assert_eq!(split(session.handle(start2(1, NOON), clock.at(0))), (vec![], vec!["start_refused not_paired".into()]));
        // The acceptance rules, with an away session asking.
        let mut session = away(new_session(&clock, Counts::default()));
        session.handle(start2(1, NOON), clock.at(0));
        for (event, why) in [
            (start2(2, NOON + 61), "stale"),
            (start2(2, NOON), "not_newer"),
            (start2(1, NOON + 1), "replayed"),
        ] {
            assert_eq!(split(session.handle(event, clock.at(500))), (vec![], vec![format!("start_refused {why}")]));
        }
        let mut session = away(Session::new(config(&clock), true, false, Remembered::new(None, NOON), Budget::new(Counts::default())));
        assert_eq!(logs(&mut session, start2(1, NOON - 1), clock.at(0)), ["start_refused before_start"]);
        // The day's count: the cap, ntfy's daily stop, ntfy's short-term stop.
        for (saved, why) in [(counts(DAILY_CAP), "cap"), (Counts { day: DAY, sent: 0, stopped_day: Some(DAY) }, "daily_limit")] {
            let mut session = away(new_session(&clock, saved));
            assert_eq!(split(session.handle(start2(1, NOON), clock.at(0))), (vec![], vec![format!("start_held {why}")]));
        }
        let mut session = away(new_session(&clock, Counts::default()));
        session.handle(Event::Published { number: 0, outcome: Err(PublishFailure::Limited(LimitKind::Rate)) }, clock.at(0));
        assert_eq!(split(session.handle(start2(1, NOON + 1), clock.at(1_000))), (vec![], vec!["start_held rate_limit".into()]));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_link_starts_when_the_ask_answered_or_failed() {
        let clock = Clock::new();
        for address in [Some(Ipv4Addr::LOCALHOST), None] {
            let mut session = new_session(&clock, Counts::default());
            session.handle(Event::Away { on: true }, clock.at(0));
            session.handle(start2(1, NOON), clock.at(0));
            // Before the answer: another session's answer, and the clock, start nothing.
            assert_eq!(act(&mut session, Event::Outside { number: 2, address }, clock.at(100)), []);
            assert_eq!(act(&mut session, Event::Outside { number: 0, address }, clock.at(100)), []);
            assert_eq!(act(&mut session, Event::Tick { totals: None }, clock.at(1_000)), []);
            // The answer, or the failure: the link first, so the video finds that link. With an
            // outside address the link has its forwarded socket, and the video waits for the path
            // (Part E, rule 5).
            let started = act(&mut session, Event::Outside { number: 1, address }, clock.at(1_200));
            match address {
                Some(_) => assert_eq!(started, [Action::StartLink { number: 1, outside: address }]),
                None => assert_eq!(started, [Action::StartLink { number: 1, outside: None }, Action::StartVideo { number: 1, locked: false }]),
            }
            // Once only.
            assert_eq!(act(&mut session, Event::Outside { number: 1, address: Some(Ipv4Addr::LOCALHOST) }, clock.at(1_300)), []);
            // The offer says away, whether or not an outside address is in it.
            assert_eq!(the_offer(&mut session, 1, &clock, 1_500), Down::Offer { sid: sid(1), t: NOON + 1, sdp: OFFER.into(), away: Some(true) });
        }
        // No answer inside the prepare wait: the session can't start, and a late one starts nothing.
        let mut session = new_session(&clock, Counts::default());
        session.handle(Event::Away { on: true }, clock.at(0));
        session.handle(start2(1, NOON), clock.at(0));
        let (actions, lines) = split(session.handle(Event::Tick { totals: None }, clock.at(6_000)));
        assert_eq!(lines, ["not_started prepare_wait"]);
        assert!(!actions.iter().any(|action| matches!(action, Action::StopVideo { .. } | Action::StartLink { .. })), "{actions:?}");
        assert_eq!(act(&mut session, Event::Outside { number: 1, address: None }, clock.at(6_100)), []);
        // Away is read as the start is accepted: turned off while asking, the session still asks.
        let mut session = new_session(&clock, Counts::default());
        session.handle(Event::Away { on: true }, clock.at(0));
        session.handle(start2(1, NOON), clock.at(0));
        session.handle(Event::Away { on: false }, clock.at(10));
        let actions = act(&mut session, Event::Outside { number: 1, address: None }, clock.at(20));
        assert_eq!(actions[0], Action::StartLink { number: 1, outside: None });
        assert_eq!(the_offer(&mut session, 1, &clock, 50).clone(), Down::Offer { sid: sid(1), t: NOON, sdp: OFFER.into(), away: Some(true) });
    }

    #[test]
    fn path_goes_after_hello_and_again_only_from_home_to_direct() {
        let clock = Clock::new();
        let path = |door: Door| Event::Path { number: 1, door };
        let told = |path: Path| ctl(HelperMessage::Path(path));
        let mut session = live(&clock);
        // Ticked, so a session that turns away waits for the code (Part E) and is not ended.
        session.handle(Event::Away { on: true }, clock.at(320));
        // Known before `ctl` opens: logged, kept, and told right after hello.
        let actions = session.handle(path(Door::Home), clock.at(350));
        assert_eq!(fields_of(&actions, "path"), [vec![("session", 1.into()), ("kind", "home".into())]]);
        assert_eq!(split(actions).0, []);
        let actions = act(&mut session, ctl_open(1), clock.at(400));
        assert_eq!(actions.first(), Some(&ctl(hello(WIDTH, HEIGHT))));
        assert_eq!(actions.last(), Some(&told(Path::Home)));
        assert_eq!(actions.iter().filter(|action| matches!(action, Action::SendCtl { message: HelperMessage::Path(_), .. })).count(), 1);
        // The same again says nothing; home to direct is told and logged. Part E: the picture goes
        // first, `hello` says 0 by 0, and after the path the code is asked.
        assert_eq!(split(session.handle(path(Door::Home), clock.at(500))), (vec![], vec![]));
        let actions = session.handle(path(Door::Forwarded), clock.at(600));
        assert_eq!(fields_of(&actions, "path"), [vec![("session", 1.into()), ("kind", "direct".into())]]);
        assert_eq!(
            split(actions).0,
            [
                Action::StopVideo { number: 1 },
                Action::KeepAwake(false),
                ctl(hello(0, 0)),
                told(Path::Direct),
                ctl(HelperMessage::State(Showing::Code)),
                // Review finding 2: nobody sees anything now.
                Action::Tray(view(Icon::Idle, "Ready")),
            ]
        );
        // Never back, and never twice.
        assert_eq!(split(session.handle(path(Door::Home), clock.at(700))), (vec![], vec![]));
        assert_eq!(split(session.handle(path(Door::Forwarded), clock.at(800))), (vec![], vec![]));
        // No picture before the code, so no new size; nor does another session's word say anything.
        assert_eq!(act(&mut session, ready(1, 1920, 1080), clock.at(900)), []);
        assert_eq!(act(&mut session, Event::Path { number: 2, door: Door::Home }, clock.at(950)), []);

        // Known once `ctl` is open: told at once. Direct from the first word: only direct.
        let mut session = watched(&clock);
        assert_eq!(act(&mut session, path(Door::Home), clock.at(500)), [told(Path::Home)]);
        let mut session = offered(&clock);
        session.handle(Event::Away { on: true }, clock.at(155));
        session.handle(path(Door::Forwarded), clock.at(160));
        session.handle(answer(1, NOON), clock.at(200));
        session.handle(Event::Connected { number: 1, profile: Profile::High }, clock.at(300));
        let actions = act(&mut session, ctl_open(1), clock.at(400));
        assert_eq!(actions, [ctl(hello(0, 0)), told(Path::Direct), ctl(HelperMessage::State(Showing::Code))]);
        assert_eq!(act(&mut session, path(Door::Home), clock.at(500)), []);

        // A new session starts with no path: its `ctl` opens with none told.
        session.handle(Event::Start { sid: sid(2), t: NOON + 1 }, clock.at(1_000));
        session.handle(ready(2, WIDTH, HEIGHT), clock.at(1_050));
        session.handle(offer(2), clock.at(1_100));
        session.handle(answer(2, NOON + 1), clock.at(1_200));
        session.handle(Event::Connected { number: 2, profile: Profile::High }, clock.at(1_300));
        let actions = act(&mut session, ctl_open(2), clock.at(1_400));
        assert!(!actions.iter().any(|action| matches!(action, Action::SendCtl { message: HelperMessage::Path(_), .. })), "{actions:?}");
    }

    // ---- Stage 3, build step 1, Part H ----

    /// Rule 14, the session's part: the lines this step added or widened here, `start` with its
    /// form, `start_refused` for the form and `path` by either door, made in sessions that start, are
    /// refused, ask and link, then searched. Words and numbers only: no address, no port, no sid.
    /// The core's lines are app.rs's twin test.
    #[test]
    fn no_new_line_holds_an_address_a_port_a_name_or_a_password() {
        let clock = Clock::new();
        let mut lines: Vec<LogLine> = Vec::new();
        let mut keep = |actions: Vec<Action>| {
            lines.extend(actions.into_iter().filter_map(|action| match action {
                Action::Log(line) => Some(line),
                _ => None,
            }));
        };
        // Both forms, and a newer start that takes the place of the first.
        let mut session = new_session(&clock, Counts::default());
        keep(session.handle(start2(1, NOON), clock.at(0)));
        keep(session.handle(Event::Start { sid: sid(2), t: NOON + 1 }, clock.at(1_000)));
        // Form 2 under the QR key.
        let mut session = unbonded(&clock);
        keep(session.handle(start2(3, NOON + 2), clock.at(0)));
        // The path, by each door.
        let mut session = live(&clock);
        keep(session.handle(Event::Path { number: 1, door: Door::Home }, clock.at(350)));
        keep(session.handle(Event::Path { number: 1, door: Door::Forwarded }, clock.at(450)));
        // Away, with a made-up outside address.
        let address = Ipv4Addr::new(192, 0, 2, 77);
        #[cfg(feature = "dev")]
        {
            let mut session = new_session(&clock, Counts::default());
            keep(session.handle(Event::Away { on: true }, clock.at(0)));
            keep(session.handle(start2(4, NOON + 3), clock.at(0)));
            keep(session.handle(Event::Outside { number: 1, address: Some(address) }, clock.at(20)));
        }
        let mine: Vec<&LogLine> = lines.iter().filter(|line| ["start", "start_refused", "path"].contains(&line.event)).collect();
        assert!(mine.len() >= 5, "{lines:?}");
        for line in &mine {
            let names: Vec<&str> = line.fields.iter().map(|(name, _)| *name).collect();
            match line.event {
                "start" => assert_eq!(names, ["session", "form"]),
                "start_refused" => assert_eq!(line.fields, [("why", Value::from("form"))]),
                _ => assert_eq!(names, ["session", "kind"]),
            }
        }
        // Every line these sessions wrote, searched.
        for line in &lines {
            let text = crate::json::object(&line.fields);
            assert_eq!(crate::log::scrub(&text), text, "{line:?}");
            for held in [address.to_string(), "192.0.2".into(), format!("{:016x}", 1), format!("{:016x}", 4), OFFER.into()] {
                assert!(!text.contains(&held), "{held} in {text}");
            }
        }
    }

    /// Rule 1, the step's closing proof, the session's part: with away off, never on or on and off
    /// again, a form 2 start does what a form 1 start does, step for step: no outside ask, today's
    /// video and link with no outside address, and today's offer, with only `"away":false` at its
    /// end. The core's twin test shows the link it then starts is today's.
    #[test]
    fn unticked_means_today() {
        let clock = Clock::new();
        let mut today = new_session(&clock, Counts::default());
        let (today_actions, today_lines) = split(today.handle(Event::Start { sid: sid(1), t: NOON }, clock.at(0)));
        let today_offer = the_offer(&mut today, 1, &clock, 50);
        assert_eq!(today_offer, Down::Offer { sid: sid(1), t: NOON, sdp: OFFER.into(), away: None });
        let never = new_session(&clock, Counts::default());
        #[cfg_attr(not(feature = "dev"), allow(unused_mut))]
        let mut off_again = new_session(&clock, Counts::default());
        #[cfg(feature = "dev")]
        {
            off_again.handle(Event::Away { on: true }, clock.at(0));
            off_again.handle(Event::Away { on: false }, clock.at(0));
        }
        for mut session in [never, off_again] {
            let actions = session.handle(start2(1, NOON), clock.at(0));
            assert_eq!(fields_of(&actions, "start"), [vec![("session", 1.into()), ("form", 2.into())]]);
            let (actions, lines) = split(actions);
            assert_eq!((&actions, &lines), (&today_actions, &today_lines));
            assert!(actions.contains(&Action::StartLink { number: 1, outside: None }), "{actions:?}");
            let offer = the_offer(&mut session, 1, &clock, 50);
            assert_eq!(offer, Down::Offer { sid: sid(1), t: NOON, sdp: OFFER.into(), away: Some(false) });
            let today_text = crate::envelope::down_text(&today_offer);
            let today_open = today_text.strip_suffix('}').expect("an object");
            assert_eq!(crate::envelope::down_text(&offer), format!("{today_open},\"away\":false}}"));
        }
    }

    // ---- Stage 3, build step 2, Part E: before the code, the code, the pass ----

    /// The made-up away code, as the code file keeps it.
    const CODE: &str = "482913";

    fn kept() -> AwayCode {
        AwayCode::read(CODE.as_bytes()).expect("six digits")
    }

    fn sent(text: &str) -> SentCode {
        SentCode::read(text).expect("six digits")
    }

    fn code(text: &str) -> Event {
        phone(PhoneMessage::Code(sent(text)))
    }

    fn pass_of(text: &str) -> Event {
        phone(PhoneMessage::Pass(SentPass::read(text).expect("22 letters")))
    }

    /// The session's answer to a code or a pass.
    fn answer_of(answer: Answer) -> Action {
        ctl(HelperMessage::Code(answer))
    }

    /// The right answer with no wrong ones before it and no away session yet.
    fn right() -> Answer {
        Answer::Right { wrong: 0, last: Last::default() }
    }

    /// The pass the session sent, if it sent one.
    fn the_pass(actions: &[Action]) -> Option<String> {
        actions.iter().find_map(|action| match action {
            Action::SendCtl { message: HelperMessage::Pass(pass), .. } => Some(pass.text().to_string()),
            _ => None,
        })
    }

    fn sends(actions: &[Action]) -> bool {
        actions.iter().any(|action| matches!(action, Action::SendCtl { .. }))
    }

    fn starts_video(actions: &[Action]) -> bool {
        actions.iter().any(|action| matches!(action, Action::StartVideo { .. } | Action::BeginVideo { .. }))
    }

    /// A bonded helper that speaks control, Allow control ticked, the switch ticked.
    fn ticked(clock: &Clock) -> Session {
        let mut session = new_session(clock, Counts::default());
        session.enable_control(bonded());
        session.enable_bond(BondSetup { saved: None, bonded: true, file_time: None, unreadable: false }, clock.at(0));
        session.handle(Event::Away { on: true }, clock.at(0));
        session
    }

    /// Away session `number`, a form 2 start at `at` with its forwarded socket, linked 150 ms later.
    /// Its `ctl` is not open, and its path not read.
    fn away_linked(session: &mut Session, number: u64, t: u64, at: u64, clock: &Clock) {
        session.handle(start2(number, t), clock.at(at));
        session.handle(Event::Outside { number, address: Some(Ipv4Addr::LOCALHOST) }, clock.at(at + 20));
        session.handle(offer(number), clock.at(at + 50));
        session.handle(Event::Published { number, outcome: Ok(()) }, clock.at(at + 60));
        session.handle(answer(number, t), clock.at(at + 100));
        session.handle(Event::Connected { number, profile: Profile::High }, clock.at(at + 150));
    }

    /// Session 1 of a ticked helper: linked at 150 ms, `ctl` open at 200 ms, its path direct at
    /// 250 ms. It waits for the code.
    fn waiting(clock: &Clock) -> Session {
        let mut session = ticked(clock);
        away_linked(&mut session, 1, NOON, 0, clock);
        session.handle(ctl_open(1), clock.at(200));
        session.handle(Event::Path { number: 1, door: Door::Forwarded }, clock.at(250));
        session
    }

    /// The page types `text` at `at`: the session asks for the code file, which holds `kept`, and
    /// gives what it then does.
    fn typed(session: &mut Session, number: u64, text: &str, kept: Option<AwayCode>, at: u64, clock: &Clock) -> Vec<Action> {
        let asked = act(session, Event::Phone { number, message: PhoneMessage::Code(sent(text)) }, clock.at(at));
        assert_eq!(asked, [Action::ReadCode { number, sent: sent(text) }]);
        session.handle(Event::CodeRead { number, sent: sent(text), kept }, clock.at(at + 5))
    }

    /// Rule 5: a session with a forwarded socket starts no video at its start, its offer goes out
    /// when the link alone is ready, and no video starts while it waits for the code.
    #[test]
    fn an_away_session_starts_no_video_before_the_code() {
        let clock = Clock::new();
        let mut session = ticked(&clock);
        assert_eq!(act(&mut session, start2(1, NOON), clock.at(0)), [Action::SaveNewestT(Some(NOON)), Action::AskOutside { number: 1 }]);
        // The outside address: the link alone, with its forwarded socket.
        assert_eq!(
            act(&mut session, Event::Outside { number: 1, address: Some(Ipv4Addr::LOCALHOST) }, clock.at(20)),
            [Action::StartLink { number: 1, outside: Some(Ipv4Addr::LOCALHOST) }]
        );
        // Its offer goes out once the link alone is ready.
        let actions = act(&mut session, offer(1), clock.at(50));
        assert!(matches!(actions.first(), Some(Action::Publish { number: 1, .. })), "{actions:?}");
        // Linked, `ctl` open, the path direct, a wrong code, the clock: still no video.
        let mut all = Vec::new();
        for (event, at) in [
            (Event::Published { number: 1, outcome: Ok(()) }, 60),
            (answer(1, NOON), 100),
            (Event::Connected { number: 1, profile: Profile::High }, 150),
            (ctl_open(1), 200),
            (Event::Path { number: 1, door: Door::Forwarded }, 250),
            (tick(bytes(0)), 1_200),
        ] {
            all.extend(act(&mut session, event, clock.at(at)));
        }
        all.extend(typed(&mut session, 1, "111111", Some(kept()), 1_300, &clock));
        all.extend(act(&mut session, Event::AwaySaved { ok: true }, clock.at(1_310)));
        all.extend(act(&mut session, tick(bytes(0)), clock.at(2_200)));
        assert!(!starts_video(&all), "{all:?}");
        assert!(all.contains(&answer_of(Answer::Wrong(Tried::Code))), "{all:?}");
    }

    #[test]
    fn its_hello_is_0_by_0_and_its_state_is_code() {
        let clock = Clock::new();
        // `ctl` opens before the path is read: `hello` 0 by 0, and nothing else.
        let mut session = ticked(&clock);
        away_linked(&mut session, 1, NOON, 0, &clock);
        assert_eq!(act(&mut session, ctl_open(1), clock.at(200)), [ctl(hello_ctl(0, 0))]);
        // The path reads direct: `path`, then `state` `code`.
        let (actions, lines) = split(session.handle(Event::Path { number: 1, door: Door::Forwarded }, clock.at(250)));
        assert_eq!(actions, [ctl(HelperMessage::Path(Path::Direct)), ctl(HelperMessage::State(Showing::Code))]);
        assert_eq!(lines, ["path", "code_ask"]);
        // The path read before `ctl` opens: all three when it does.
        let mut session = ticked(&clock);
        away_linked(&mut session, 1, NOON, 0, &clock);
        session.handle(Event::Path { number: 1, door: Door::Forwarded }, clock.at(160));
        let (actions, lines) = split(session.handle(ctl_open(1), clock.at(200)));
        assert_eq!(
            actions,
            [ctl(hello_ctl(0, 0)), ctl(HelperMessage::Path(Path::Direct)), ctl(HelperMessage::State(Showing::Code))]
        );
        assert_eq!(lines, ["code_ask"]);
    }

    /// Rule 5: no `ctl_state`, no lock, no size, no pointer, and `stats` all zeros.
    #[test]
    fn nothing_of_the_pc_is_told_before_the_code() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        for (event, at) in [
            (Event::Locked(true), 300),
            (Event::Locked(false), 350),
            (capture(Showing::Secure), 400),
            (capture(Showing::Live), 420),
            (ready(1, WIDTH, HEIGHT), 450),
            (Event::Shape { number: 1, shape: shape(1) }, 500),
            (Event::AllowControl { on: false }, 550),
            (Event::AllowControl { on: true }, 560),
            (Event::Estimate { number: 1, bps: 20_000_000 }, 600),
        ] {
            let actions = act(&mut session, event.clone(), clock.at(at));
            assert!(!sends(&actions), "{event:?}: {actions:?}");
        }
        // `stats` once a second, all zeros, whatever the counters say.
        let totals = Totals { video_bytes: 1_000_000, frames_sent: 60, frames_encoded: 60, encode_us: 120_000, ..Totals::default() };
        assert_eq!(act(&mut session, tick(totals), clock.at(1_200)), [stats(0.0, 0, 0.0, 0)]);
        // `pong` still answers.
        let actions = act(&mut session, phone(PhoneMessage::Ping { id: 9, t0: 1.0 }), clock.at(1_300));
        assert!(matches!(actions[..], [Action::SendCtl { message: HelperMessage::Pong { id: 9, .. }, .. }]), "{actions:?}");
    }

    /// Rule 5: before the code the helper reads `code`, `pass`, `ping` and `bye`; anything else is
    /// dropped and counted.
    #[test]
    fn only_four_messages_are_read_before_the_code() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        for message in [
            PhoneMessage::CtlAsk { a: 1, want: Can::ALL },
            PhoneMessage::LockPc,
            PhoneMessage::LockOpen,
            PhoneMessage::Pause,
            PhoneMessage::Resume,
            PhoneMessage::CtlEnd,
            PhoneMessage::BondAsk { c: Unshown("made up".into()) },
            PhoneMessage::BondOpen { n: Unshown("made up".into()) },
            PhoneMessage::BondKept,
            PhoneMessage::BondEnd,
        ] {
            let (actions, lines) = split(session.handle(phone(message.clone()), clock.at(300)));
            assert_eq!((actions, lines), (vec![Action::CtlUnread { number: 1 }], vec![]), "{message:?}");
        }
        assert_eq!(session.control_view().and_then(|view| view.since), None);
        // `ping` is answered, a code goes to be checked, a pass too (none lives: it counts as wrong,
        // saved first), and `bye` ends the session.
        let actions = act(&mut session, phone(PhoneMessage::Ping { id: 1, t0: 0.0 }), clock.at(400));
        assert!(matches!(actions[..], [Action::SendCtl { message: HelperMessage::Pong { id: 1, .. }, .. }]), "{actions:?}");
        assert_eq!(act(&mut session, code("123456"), clock.at(500)), [Action::ReadCode { number: 1, sent: sent("123456") }]);
        let mut session = waiting(&clock);
        assert_eq!(
            act(&mut session, pass_of("AbCdEfGhIjKlMnOpQrSt-_"), clock.at(500)),
            [Action::SaveAway(away::Record { on: true, row: 1, all: 1, ..away::Record::default() })]
        );
        assert_eq!(act(&mut session, Event::AwaySaved { ok: true }, clock.at(510)), [answer_of(Answer::Wrong(Tried::Pass(PassWhy::None)))]);
        let (actions, lines) = split(session.handle(phone(PhoneMessage::Bye("closed".into())), clock.at(600)));
        assert!(actions.contains(&Action::CloseLink { number: 1 }), "{actions:?}");
        assert_eq!(lines, ["phone_bye closed"]);
    }

    /// Rule 5: no notice and no keeping awake before the code; both come with the right one.
    #[test]
    fn no_notice_and_no_awake_before_the_code() {
        let clock = Clock::new();
        let mut session = ticked(&clock);
        let mut all = Vec::new();
        for (event, at) in [
            (start2(1, NOON), 0),
            (Event::Outside { number: 1, address: Some(Ipv4Addr::LOCALHOST) }, 20),
            (offer(1), 50),
            (Event::Published { number: 1, outcome: Ok(()) }, 60),
            (answer(1, NOON), 100),
            (Event::Connected { number: 1, profile: Profile::High }, 150),
            (ctl_open(1), 200),
            (Event::Path { number: 1, door: Door::Forwarded }, 250),
            (tick(bytes(0)), 1_200),
        ] {
            all.extend(act(&mut session, event, clock.at(at)));
        }
        let awake_or_notice =
            |actions: &[Action]| actions.iter().any(|action| matches!(action, Action::Notify | Action::NotifyAway | Action::KeepAwake(true)));
        assert!(!awake_or_notice(&all), "{all:?}");
        let opened = typed(&mut session, 1, CODE, Some(kept()), 2_000, &clock);
        assert!(opened.contains(&Action::KeepAwake(true)) && opened.contains(&Action::NotifyAway), "{opened:?}");
        // The away notice, never the home one.
        assert!(!opened.contains(&Action::Notify), "{opened:?}");
    }

    #[test]
    fn no_code_in_2_min_ends_the_session() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        // It waits from 250 ms, when its path read direct.
        let actions = act(&mut session, tick(bytes(0)), clock.at(120_200));
        assert!(!actions.contains(&Action::CloseLink { number: 1 }), "{actions:?}");
        let (actions, lines) = split(session.handle(tick(bytes(0)), clock.at(120_300)));
        assert_eq!(&actions[..2], [ctl(HelperMessage::Bye(ByeReason::Idle)), Action::CloseLink { number: 1 }]);
        assert_eq!(lines, ["ended idle"]);
        assert_eq!(session.next_deadline(), None);
        // A wrong code doesn't make the wait longer.
        let mut session = waiting(&clock);
        typed(&mut session, 1, "111111", Some(kept()), 60_000, &clock);
        session.handle(Event::AwaySaved { ok: true }, clock.at(60_010));
        let actions = act(&mut session, tick(bytes(0)), clock.at(120_300));
        assert!(actions.contains(&Action::CloseLink { number: 1 }), "{actions:?}");
    }

    /// Rule 4: a form 1 start while the switch is ticked and a code exists is today's start, with
    /// no forwarded socket. Should its path read direct all the same, it gets no picture: it is asked
    /// the code.
    #[test]
    fn a_form_1_start_while_a_code_exists_gets_no_way_round() {
        let clock = Clock::new();
        let mut session = ticked(&clock);
        assert_eq!(
            act(&mut session, Event::Start { sid: sid(1), t: NOON }, clock.at(0)),
            [
                Action::SaveNewestT(Some(NOON)),
                Action::StartVideo { number: 1, locked: false },
                Action::StartLink { number: 1, outside: None },
            ]
        );
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(50));
        session.handle(offer(1), clock.at(100));
        session.handle(answer(1, NOON), clock.at(200));
        assert!(act(&mut session, Event::Connected { number: 1, profile: Profile::High }, clock.at(300)).contains(&Action::Notify));
        assert_eq!(
            act(&mut session, ctl_open(1), clock.at(400)),
            [ctl(hello_ctl(WIDTH, HEIGHT)), ctl_state(true, true), ctl(HelperMessage::State(Showing::Live))]
        );
        // A code sent now is no message of a home session.
        assert_eq!(act(&mut session, code(CODE), clock.at(450)), [Action::CtlUnread { number: 1 }]);
        // Direct after all: the picture goes and the code is asked.
        assert_eq!(
            act(&mut session, Event::Path { number: 1, door: Door::Forwarded }, clock.at(500)),
            [
                Action::StopVideo { number: 1 },
                Action::KeepAwake(false),
                ctl(hello_ctl(0, 0)),
                ctl(HelperMessage::Path(Path::Direct)),
                ctl(HelperMessage::State(Showing::Code)),
                // Review finding 2: nobody sees anything now.
                Action::Tray(view(Icon::Idle, "Ready")),
            ]
        );
        // Unticked, a session that reads direct is ended at once.
        let mut session = watched(&clock);
        let (actions, lines) = split(session.handle(Event::Path { number: 1, door: Door::Forwarded }, clock.at(500)));
        assert!(actions.contains(&ctl(HelperMessage::Bye(ByeReason::AwayOff))) && actions.contains(&Action::CloseLink { number: 1 }), "{actions:?}");
        assert!(lines.contains(&"ended away_off".to_string()), "{lines:?}");
    }

    /// Rule 4: a home session whose link turns away loses its picture and its grant, hears `hello`
    /// 0 by 0 and is asked the code. Control's messages are dropped from then on.
    #[test]
    fn a_home_session_that_turns_away_loses_its_picture_and_its_grant_and_asks_the_code() {
        let clock = Clock::new();
        let mut session = controlled(&clock);
        session.handle(Event::Away { on: true }, clock.at(1_200));
        let actions = act(&mut session, Event::Path { number: 1, door: Door::Forwarded }, clock.at(1_500));
        let at = |wanted: &Action| actions.iter().position(|action| action == wanted);
        let (released, inp, video, hello0, path, asked) = (
            at(&input(InputOrder::End(Trigger::Link))),
            at(&Action::CloseInp { number: 1, g: 1 }),
            at(&Action::StopVideo { number: 1 }),
            at(&ctl(hello_ctl(0, 0))),
            at(&ctl(HelperMessage::Path(Path::Direct))),
            at(&ctl(HelperMessage::State(Showing::Code))),
        );
        assert!(released.is_some() && inp.is_some() && video.is_some(), "{actions:?}");
        assert!(released < video && video < hello0 && hello0 < path && path < asked, "{actions:?}");
        // After the ask, only the tray: the grant's red icon goes.
        let after = &actions[asked.unwrap_or_default() + 1..];
        assert!(after.iter().all(|action| matches!(action, Action::Tray(_))), "{actions:?}");
        assert!(actions.contains(&Action::KeepAwake(false)), "{actions:?}");
        assert_eq!(session.control_view().and_then(|view| view.since), None);
        // Control is no more: an ask is dropped, and nothing of the PC is told.
        assert_eq!(act(&mut session, ask(2), clock.at(1_600)), [Action::CtlUnread { number: 1 }]);
        assert!(!sends(&act(&mut session, Event::AllowControl { on: false }, clock.at(1_700))));
        // The code brings it all back.
        let opened = typed(&mut session, 1, CODE, Some(kept()), 2_000, &clock);
        assert!(opened.contains(&Action::StartVideo { number: 1, locked: false }), "{opened:?}");
    }

    #[test]
    fn the_right_code_starts_the_video_and_a_new_hello() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        // A wrong one first: counted and saved, then answered. No picture.
        assert_eq!(
            typed(&mut session, 1, "111111", Some(kept()), 1_000, &clock),
            [Action::SaveAway(away::Record { on: true, row: 1, all: 1, ..away::Record::default() })]
        );
        let (actions, lines) = split(session.handle(Event::AwaySaved { ok: true }, clock.at(1_010)));
        // Part G: and the notice at the PC.
        assert_eq!(actions, [answer_of(Answer::Wrong(Tried::Code)), Action::NotifyAwayWrong]);
        assert_eq!(lines, ["away_code"]);
        // Inside 2 s of the last try: dropped, unread, unanswered.
        assert_eq!(session.handle(Event::CodeRead { number: 1, sent: sent(CODE), kept: Some(kept()) }, clock.at(2_000)), []);
        // The right one: the row is cleared and saved first.
        assert_eq!(
            typed(&mut session, 1, CODE, Some(kept()), 3_100, &clock),
            [Action::SaveAway(away::Record { on: true, row: 0, all: 1, ..away::Record::default() })]
        );
        let (actions, lines) = split(session.handle(Event::AwaySaved { ok: true }, clock.at(3_200)));
        assert_eq!(lines, ["away_code", "mode"]);
        // The answer, then the picture: the video, the code to the link, Saver (Part H), the
        // pictures with the link's profile, the PC awake and the away notice; then the pass.
        assert_eq!(
            actions[..9],
            [
                answer_of(Answer::Right { wrong: 1, last: Last::default() }),
                Action::StartVideo { number: 1, locked: false },
                Action::CodeOk { number: 1 },
                Action::Mode { number: 1, mode: AwayMode::Saver },
                video(VideoOrder::Rate { fps: 30, bitrate: AWAY_START_TARGET }),
                ctl(HelperMessage::Mode(AwayMode::Saver)),
                Action::BeginVideo { number: 1, profile: Profile::High },
                Action::KeepAwake(true),
                Action::NotifyAway,
            ]
        );
        // Then the pass, and the tray (review finding 2): someone is watching from now on.
        assert_eq!(actions.len(), 11, "{actions:?}");
        assert!(the_pass(&actions).is_some_and(|pass| pass.len() == 22), "{actions:?}");
        assert_eq!(actions.last(), Some(&Action::Tray(view(Icon::Watching, "Someone is watching"))));
        // The video's size: a new `hello`, then `ctl_state` and `state`, as in a home session.
        assert_eq!(
            act(&mut session, ready(1, WIDTH, HEIGHT), clock.at(3_300)),
            [ctl(hello_ctl(WIDTH, HEIGHT)), ctl_state(true, true), ctl(HelperMessage::State(Showing::Live))]
        );
        // From now on the PC is told, and control may be asked.
        assert!(act(&mut session, ask(1), clock.at(4_000)).contains(&Action::PublishGrant(1)));
        // A code now is no message of a session with its picture.
        assert_eq!(act(&mut session, code(CODE), clock.at(5_000)), [Action::CtlUnread { number: 1 }]);
        // No code file: every code is wrong.
        let mut session = waiting(&clock);
        assert!(matches!(typed(&mut session, 1, CODE, None, 1_000, &clock)[..], [Action::SaveAway(_)]));
        assert_eq!(
            act(&mut session, Event::AwaySaved { ok: true }, clock.at(1_010)),
            [answer_of(Answer::Wrong(Tried::Code)), Action::NotifyAwayWrong]
        );
    }

    #[test]
    fn a_home_path_starts_the_video_and_asks_no_code() {
        let clock = Clock::new();
        let mut session = ticked(&clock);
        away_linked(&mut session, 1, NOON, 0, &clock);
        assert_eq!(act(&mut session, ctl_open(1), clock.at(200)), [ctl(hello_ctl(0, 0))]);
        // Home: the video starts now, and all is as today.
        let (actions, lines) = split(session.handle(Event::Path { number: 1, door: Door::Home }, clock.at(250)));
        assert_eq!(
            actions,
            [
                ctl(HelperMessage::Path(Path::Home)),
                Action::StartVideo { number: 1, locked: false },
                Action::BeginVideo { number: 1, profile: Profile::High },
                Action::KeepAwake(true),
                Action::Notify,
                // Review finding 2: the tray said Ready until now.
                Action::Tray(view(Icon::Watching, "Someone is watching")),
            ]
        );
        assert_eq!(lines, ["path"]);
        assert_eq!(
            act(&mut session, ready(1, WIDTH, HEIGHT), clock.at(300)),
            [ctl(hello_ctl(WIDTH, HEIGHT)), ctl_state(true, true), ctl(HelperMessage::State(Showing::Live))]
        );
        assert_eq!(act(&mut session, code(CODE), clock.at(400)), [Action::CtlUnread { number: 1 }]);
        // Home before the link is up: the video starts then, and the pictures begin as today.
        let mut session = ticked(&clock);
        session.handle(start2(1, NOON), clock.at(0));
        session.handle(Event::Outside { number: 1, address: Some(Ipv4Addr::LOCALHOST) }, clock.at(20));
        session.handle(offer(1), clock.at(50));
        assert_eq!(act(&mut session, Event::Path { number: 1, door: Door::Home }, clock.at(80)), [Action::StartVideo { number: 1, locked: false }]);
        session.handle(answer(1, NOON), clock.at(100));
        let actions = act(&mut session, Event::Connected { number: 1, profile: Profile::High }, clock.at(150));
        assert_eq!(actions[..3], [Action::BeginVideo { number: 1, profile: Profile::High }, Action::KeepAwake(true), Action::Notify]);
        // Then the tray says someone is watching, as today.
        assert!(matches!(actions[3..], [Action::Tray(_)]), "{actions:?}");
        // No forwarded socket after all (it couldn't be bound): a home session, its video at once,
        // and its offer waits for the video as today.
        let mut session = ticked(&clock);
        session.handle(start2(1, NOON), clock.at(0));
        session.handle(Event::Outside { number: 1, address: Some(Ipv4Addr::LOCALHOST) }, clock.at(20));
        assert_eq!(
            act(&mut session, Event::Forward { number: 1, problem: Some(ForwardWhy::PortTaken) }, clock.at(30)),
            [Action::StartVideo { number: 1, locked: false }]
        );
        assert_eq!(act(&mut session, offer(1), clock.at(50)), []);
        assert!(matches!(act(&mut session, ready(1, WIDTH, HEIGHT), clock.at(60)).first(), Some(Action::Publish { .. })));
        // No outside address: home only, as today.
        let mut session = ticked(&clock);
        session.handle(start2(1, NOON), clock.at(0));
        assert_eq!(
            act(&mut session, Event::Outside { number: 1, address: None }, clock.at(20)),
            [Action::StartLink { number: 1, outside: None }, Action::StartVideo { number: 1, locked: false }]
        );
    }

    /// Reading 11: the session that follows by itself gives the pass in place of the code, and gets
    /// its picture with no code typed: the answer (so the page keeps the next pass), the picture, and
    /// a new pass. No away notice: that comes after the right code only.
    #[test]
    fn a_good_pass_brings_the_picture_with_no_code() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        let opened = typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock);
        let pass = the_pass(&opened).expect("a pass");
        // The link falls silent; the page starts again by itself.
        session.handle(Event::LinkClosed { number: 1, reason: CloseReason::Silent }, clock.at(30_000));
        away_linked(&mut session, 2, NOON + 31, 31_000, &clock);
        session.handle(ctl_open(2), clock.at(31_200));
        let asked = act(&mut session, Event::Path { number: 2, door: Door::Forwarded }, clock.at(31_250));
        assert_eq!(asked.last(), Some(&Action::SendCtl { number: 2, message: HelperMessage::State(Showing::Code) }));
        let (actions, lines) = split(session.handle(Event::Phone { number: 2, message: PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters")) }, clock.at(32_000)));
        assert_eq!(lines, ["pass", "mode"]);
        assert_eq!(
            actions[..8],
            [
                Action::SendCtl { number: 2, message: HelperMessage::Code(right()) },
                Action::StartVideo { number: 2, locked: false },
                Action::CodeOk { number: 2 },
                Action::Mode { number: 2, mode: AwayMode::Saver },
                Action::Video { number: 2, order: VideoOrder::Rate { fps: 30, bitrate: AWAY_START_TARGET } },
                Action::SendCtl { number: 2, message: HelperMessage::Mode(AwayMode::Saver) },
                Action::BeginVideo { number: 2, profile: Profile::High },
                Action::KeepAwake(true),
            ]
        );
        // Then the pass, and the tray (review finding 2).
        assert_eq!(actions.len(), 10, "{actions:?}");
        assert_eq!(actions.last(), Some(&Action::Tray(view(Icon::Watching, "Someone is watching"))));
        let next = the_pass(&actions).expect("a new pass");
        assert_ne!(next, pass);
        // Good once: the same pass in the session after is wrong, counted and saved first.
        session.handle(Event::LinkClosed { number: 2, reason: CloseReason::Silent }, clock.at(60_000));
        away_linked(&mut session, 3, NOON + 61, 61_000, &clock);
        session.handle(ctl_open(3), clock.at(61_200));
        session.handle(Event::Path { number: 3, door: Door::Forwarded }, clock.at(61_250));
        let actions = act(&mut session, Event::Phone { number: 3, message: PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters")) }, clock.at(62_000));
        assert!(matches!(actions[..], [Action::SaveAway(away::Record { row: 1, all: 1, .. })]), "{actions:?}");
    }

    /// Reading 11: a pass brings the picture, never a grant. The page asks control anew, by a tap.
    #[test]
    fn no_grant_comes_with_a_pass() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        let pass = the_pass(&typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock)).expect("a pass");
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100));
        // A grant in the first session, its mark of the lock owed saved first (Part F, rule 12).
        session.handle(ask(1), clock.at(2_000));
        session.handle(Event::AwaySaved { ok: true }, clock.at(2_010));
        session.handle(Event::SelfChecked { g: 1, result: Ok(Some(500)) }, clock.at(2_020));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(2_040));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Secure, missing: Forms::NONE }, clock.at(2_050));
        session.handle(Event::InpAdded { number: 1, g: 1, added: true }, clock.at(2_100));
        assert!(session.control_view().and_then(|view| view.since).is_some());
        // The next session by the pass: its picture, and no grant.
        session.handle(Event::LinkClosed { number: 1, reason: CloseReason::Silent }, clock.at(30_000));
        away_linked(&mut session, 2, NOON + 31, 31_000, &clock);
        session.handle(ctl_open(2), clock.at(31_200));
        session.handle(Event::Path { number: 2, door: Door::Forwarded }, clock.at(31_250));
        let mut all = act(&mut session, Event::Phone { number: 2, message: PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters")) }, clock.at(32_000));
        all.extend(act(&mut session, ready(2, WIDTH, HEIGHT), clock.at(32_100)));
        all.extend(act(&mut session, tick(bytes(0)), clock.at(33_000)));
        assert!(all.contains(&Action::StartVideo { number: 2, locked: false }), "{all:?}");
        let granting = |action: &Action| {
            matches!(
                action,
                Action::PublishGrant(_)
                    | Action::AddInp { .. }
                    | Action::NotifyControl
                    | Action::Input { .. }
                    | Action::SendCtl { message: HelperMessage::Grant { .. } | HelperMessage::Control(_), .. }
            )
        };
        assert!(!all.iter().any(granting), "{all:?}");
        assert_eq!(session.control_view().and_then(|view| view.since), None);
        // `ctl_state` says the tick, so the page may ask, by a tap.
        assert!(all.contains(&Action::SendCtl { number: 2, message: HelperMessage::CtlState { bonded: true, allow: true } }), "{all:?}");
    }

    /// "The wire": a home session gets none of the new messages, and reads none of them.
    #[test]
    fn a_home_session_reads_none_of_them() {
        let clock = Clock::new();
        for mut session in [watched(&clock), {
            let mut ticked = watched_with(&clock, bonded());
            ticked.handle(Event::Away { on: true }, clock.at(450));
            ticked
        }] {
            assert_eq!(act(&mut session, code(CODE), clock.at(500)), [Action::CtlUnread { number: 1 }]);
            assert_eq!(act(&mut session, pass_of("AbCdEfGhIjKlMnOpQrSt-_"), clock.at(600)), [Action::CtlUnread { number: 1 }]);
            // Its `stats` are today's, and nothing new goes out.
            let actions = act(&mut session, tick(bytes(1_000)), clock.at(1_400));
            assert!(!actions.iter().any(|action| matches!(
                action,
                Action::SendCtl { message: HelperMessage::Code(_) | HelperMessage::Pass(_) | HelperMessage::State(Showing::Code), .. }
            )), "{actions:?}");
            assert_ne!(actions, [stats(0.0, 0, 0.0, 0)]);
        }
    }

    // ---- Stage 3, build step 2, Part F: the lock at the end (rules 12 and 13) ----

    /// A draw that never gives a pass: the chain can't go on past its session.
    fn failing_draw() -> away::Draw {
        Box::new(|_: &mut [u8]| false)
    }

    /// As `waiting`, with a draw that gives no pass.
    fn waiting_passless(clock: &Clock) -> Session {
        let config = SessionConfig { away_draw: failing_draw, ..config(clock) };
        let mut session = Session::new(config, true, false, Remembered::new(None, PROCESS_START), Budget::new(Counts::default()));
        session.enable_control(bonded());
        session.enable_bond(BondSetup { saved: None, bonded: true, file_time: None, unreadable: false }, clock.at(0));
        session.handle(Event::Away { on: true }, clock.at(0));
        away_linked(&mut session, 1, NOON, 0, clock);
        session.handle(ctl_open(1), clock.at(200));
        session.handle(Event::Path { number: 1, door: Door::Forwarded }, clock.at(250));
        session
    }

    /// Session 1 opened by the right code at 1 s, its size read; grant 1 asked at 2 s, its mark
    /// saved, and given.
    fn granted_away(mut session: Session, clock: &Clock) -> Session {
        typed(&mut session, 1, CODE, Some(kept()), 1_000, clock);
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100));
        session.handle(ask(1), clock.at(2_000));
        session.handle(Event::AwaySaved { ok: true }, clock.at(2_010));
        session.handle(Event::SelfChecked { g: 1, result: Ok(Some(500)) }, clock.at(2_020));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(2_040));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Secure, missing: Forms::NONE }, clock.at(2_050));
        session.handle(Event::InpAdded { number: 1, g: 1, added: true }, clock.at(2_100));
        assert!(session.control_view().and_then(|view| view.since).is_some());
        assert!(session.away.record().owed);
        session
    }

    fn lock_again(why: &'static str, g: Option<u64>) -> Action {
        Action::LockAgain { why, g }
    }

    /// The locks asked for in `actions`.
    fn paid(actions: &[Action]) -> Vec<Action> {
        actions.iter().filter(|action| matches!(action, Action::LockAgain { .. })).cloned().collect()
    }

    /// The core's read of a lock asked for: `asked`, then whether the PC is locked, or nobody is
    /// signed in.
    fn read(why: &'static str, locked: bool, nobody: bool) -> Event {
        Event::LockAgainRead { why, asked: true, locked, nobody }
    }

    /// The link falls silent at 30 s: with a pass the chain waits for its next session.
    fn silent(session: &mut Session, number: u64, at: u64, clock: &Clock) -> Vec<Action> {
        session.handle(Event::LinkClosed { number, reason: CloseReason::Silent }, clock.at(at))
    }

    /// Rule 12, in the session: the ask writes the mark (the away file, flushed) and nothing of the
    /// input goes out before its save is said; then the self-check.
    #[test]
    fn an_away_ask_writes_the_mark_before_its_first_input_order() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock);
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100));
        assert_eq!(
            act(&mut session, ask(1), clock.at(2_000)),
            [Action::PublishGrant(1), Action::SaveAway(away::Record { on: true, owed: true, ..away::Record::default() })]
        );
        let (actions, lines) = split(session.handle(Event::AwaySaved { ok: true }, clock.at(2_010)));
        assert_eq!(actions, [input(InputOrder::SelfCheck { g: 1, w: WIDTH, h: HEIGHT })]);
        assert_eq!(lines, ["lock_owed"]);
        // A failed save refuses the ask: no input, no grant.
        let mut session = waiting(&clock);
        typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock);
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100));
        session.handle(ask(1), clock.at(2_000));
        let actions = act(&mut session, Event::AwaySaved { ok: false }, clock.at(2_010));
        assert_eq!(actions, [ctl(HelperMessage::CtlNo { a: 1, r: CtlNo::Error })]);
        assert!(!session.away.record().owed);
        // A home session's ask writes nothing.
        let mut session = watched_with(&clock, bonded());
        assert_eq!(act(&mut session, ask(1), clock.at(500)), [Action::PublishGrant(1), input(InputOrder::SelfCheck { g: 1, w: WIDTH, h: HEIGHT })]);
    }

    // ---- The lock at the end as a setting (the unlock and end-lock plan, part H5) ----

    /// Every `end_lock` in `actions`: its session, and what it says.
    fn end_locks(actions: &[Action]) -> Vec<(u64, bool)> {
        let said = |action: &Action| match action {
            Action::SendCtl { number, message: HelperMessage::EndLock { on } } => Some((*number, *on)),
            _ => None,
        };
        actions.iter().filter_map(said).collect()
    }

    /// Lock the PC after away control unticked by the ask's yes, or ticked in the menu, and saved:
    /// what the session then does.
    fn end_lock(session: &mut Session, on: bool, at: u64, clock: &Clock) -> Vec<Action> {
        let mut out = session.handle(Event::EndLock { on, by: if on { "menu" } else { "ask" } }, clock.at(at));
        assert!(matches!(out[..], [Action::SaveAway(_)]), "{out:?}");
        out.extend(session.handle(Event::AwaySaved { ok: true }, clock.at(at)));
        out
    }

    /// Rule 8: with the tick off an away session hears it after the right code, once the page has its
    /// size and its `ctl_state`; after a good pass again, since the page keeps nothing between two
    /// sessions; and at each change. Never before the code, and never while it is ticked.
    #[test]
    fn the_page_hears_end_lock_only_after_the_code_in_an_away_session() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        assert!(session.end_lock());
        assert_eq!(end_locks(&end_lock(&mut session, false, 300, &clock)), []);
        assert!(!session.end_lock());
        let opened = typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock);
        let mut early = opened.clone();
        early.extend(session.handle(Event::AwaySaved { ok: true }, clock.at(1_010)));
        assert_eq!(end_locks(&early), []);
        let pass = the_pass(&early).expect("a pass");
        let shown = act(&mut session, ready(1, WIDTH, HEIGHT), clock.at(1_100));
        assert_eq!(end_locks(&shown), [(1, false)]);
        let place = |wanted: &dyn Fn(&HelperMessage) -> bool| shown.iter().position(|action| matches!(action, Action::SendCtl { message, .. } if wanted(message)));
        let state = place(&|message| matches!(message, HelperMessage::CtlState { .. }));
        assert!(state.is_some() && state < place(&|message| matches!(message, HelperMessage::EndLock { .. })), "{shown:?}");
        // A new size of the same session says nothing again.
        assert_eq!(end_locks(&act(&mut session, ready(1, WIDTH / 2, HEIGHT / 2), clock.at(1_200))), []);
        // Each change, both ways.
        assert_eq!(end_locks(&end_lock(&mut session, true, 2_000, &clock)), [(1, true)]);
        assert_eq!(end_locks(&end_lock(&mut session, false, 3_000, &clock)), [(1, false)]);
        // The next session of the chain, by its pass.
        silent(&mut session, 1, 30_000, &clock);
        away_linked(&mut session, 2, NOON + 31, 31_000, &clock);
        let mut before = session.handle(ctl_open(2), clock.at(31_200));
        before.extend(session.handle(Event::Path { number: 2, door: Door::Forwarded }, clock.at(31_250)));
        before.extend(session.handle(Event::Phone { number: 2, message: PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters")) }, clock.at(32_000)));
        assert_eq!(end_locks(&before), []);
        assert_eq!(end_locks(&session.handle(ready(2, WIDTH, HEIGHT), clock.at(32_100))), [(2, false)]);
        // Ticked, as installed: never a word of it.
        let mut session = waiting(&clock);
        let mut all = typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock);
        all.extend(session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100)));
        all.extend(session.handle(ask(1), clock.at(2_000)));
        all.extend(session.handle(Event::AwaySaved { ok: true }, clock.at(2_010)));
        assert_eq!(end_locks(&all), []);
    }

    /// The lock at the end is away's alone: a home session hears nothing of it, unticked or changed.
    #[test]
    fn a_home_session_never_hears_end_lock() {
        let clock = Clock::new();
        // A session with no forwarded socket.
        let mut session = watched_with(&clock, bonded());
        let mut all = end_lock(&mut session, false, 500, &clock);
        all.extend(session.handle(ready(1, WIDTH / 2, HEIGHT / 2), clock.at(600)));
        all.extend(end_lock(&mut session, true, 700, &clock));
        // One that had one, and whose path read home.
        let mut session = ticked(&clock);
        all.extend(end_lock(&mut session, false, 0, &clock));
        away_linked(&mut session, 1, NOON, 0, &clock);
        all.extend(session.handle(ctl_open(1), clock.at(200)));
        all.extend(session.handle(Event::Path { number: 1, door: Door::Home }, clock.at(250)));
        let shown = session.handle(ready(1, WIDTH, HEIGHT), clock.at(400));
        assert!(shown.iter().any(|action| matches!(action, Action::SendCtl { message: HelperMessage::CtlState { .. }, .. })), "{shown:?}");
        all.extend(shown);
        all.extend(end_lock(&mut session, true, 500, &clock));
        assert_eq!(end_locks(&all), []);
    }

    /// Rule 7: each change is one line, with the tick as it stands, by what, and whether it was saved.
    /// The tick it has already is none.
    #[test]
    fn each_change_is_logged_with_by() {
        let clock = Clock::new();
        let line_of = |on: bool, by: &'static str, saved: bool| log("end_lock", vec![("on", on.into()), ("by", by.into()), ("saved", saved.into())]);
        let mut session = ticked(&clock);
        assert_eq!(session.handle(Event::EndLock { on: true, by: "menu" }, clock.at(0)), []);
        for (on, by, ok, stands) in [(false, "ask", false, true), (false, "ask", true, false), (true, "menu", false, true)] {
            let out = session.handle(Event::EndLock { on, by }, clock.at(100));
            assert!(matches!(out[..], [Action::SaveAway(away::Record { on: true, no_lock, .. })] if no_lock != on), "{out:?}");
            assert_eq!(session.handle(Event::AwaySaved { ok }, clock.at(110)), [line_of(stands, by, ok)]);
            assert_eq!(session.end_lock(), stands);
            // A failed save of it leaves Allow away from home as it was.
            assert!(session.away_on());
        }
    }

    /// Unticked, an away grant is given with no mark, and the chain's end asks for no lock; a mark
    /// from before the untick is still paid.
    #[test]
    fn unticked_an_away_end_locks_nothing_but_pays_an_old_mark() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        end_lock(&mut session, false, 300, &clock);
        typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock);
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100));
        let (actions, lines) = split(session.handle(ask(1), clock.at(2_000)));
        assert_eq!(actions, [Action::PublishGrant(1), input(InputOrder::SelfCheck { g: 1, w: WIDTH, h: HEIGHT })]);
        assert_eq!(lines, ["ctl_asked", "lock_owed"]);
        let actions = act(&mut session, phone(PhoneMessage::Bye("closed".into())), clock.at(3_000));
        assert_eq!(paid(&actions), []);
        assert!(!session.lock_due());
        let mut session = granted_away(waiting(&clock), &clock);
        end_lock(&mut session, false, 2_500, &clock);
        let actions = act(&mut session, phone(PhoneMessage::Bye("closed".into())), clock.at(3_000));
        assert_eq!(paid(&actions), [lock_again("bye", Some(1))]);
    }

    /// A tick at the PC while away control runs with no mark, and its save fails: control doesn't go on
    /// without one. The page hears the tick, then `bye`; every key is let go, then the lock is paid
    /// from memory. An ask still setting up gives no grant after it.
    #[test]
    fn a_tick_that_cant_be_saved_ends_away_control_and_locks() {
        let clock = Clock::new();
        for granted in [true, false] {
            let mut session = waiting(&clock);
            end_lock(&mut session, false, 300, &clock);
            typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock);
            session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100));
            session.handle(ask(1), clock.at(2_000));
            let setup = [
                (Event::SelfChecked { g: 1, result: Ok(Some(500)) }, 2_020),
                (Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: Forms::NONE }, 2_040),
                (Event::HotkeyRegistered { g: 1, desk: StopDesk::Secure, missing: Forms::NONE }, 2_050),
                (Event::InpAdded { number: 1, g: 1, added: true }, 2_100),
            ];
            if granted {
                for (event, at) in setup.clone() {
                    session.handle(event, clock.at(at));
                }
            }
            assert_eq!(session.control_view().and_then(|view| view.since).is_some(), granted);
            assert!(!session.away.record().owed);
            let out = session.handle(Event::EndLock { on: true, by: "menu" }, clock.at(3_000));
            assert!(matches!(out[..], [Action::SaveAway(away::Record { owed: true, no_lock: false, .. })]), "{out:?}");
            let actions = act(&mut session, Event::AwaySaved { ok: false }, clock.at(3_010));
            let at = |wanted: &dyn Fn(&Action) -> bool| actions.iter().position(wanted);
            let told = at(&|action| *action == ctl(HelperMessage::EndLock { on: true }));
            let bye = at(&|action| *action == ctl(HelperMessage::Bye(ByeReason::Error)));
            let released = at(&|action| matches!(action, Action::Input { order: InputOrder::End(_), .. }));
            let locked = at(&|action| *action == lock_again("void", Some(1)));
            assert!(told.is_some() && told < bye && bye < locked, "{actions:?}");
            assert_eq!(released.is_some(), granted, "{actions:?}");
            assert!(released < locked && actions.contains(&Action::CloseLink { number: 1 }), "{actions:?}");
            assert_eq!(paid(&actions).len(), 1);
            assert!(session.away_on() && session.end_lock());
            // Whatever of the set-up comes after it gives nothing.
            for (event, at) in setup {
                let late = act(&mut session, event, clock.at(at + 1_000));
                assert!(!late.iter().any(|action| matches!(action, Action::Input { .. } | Action::SendCtl { .. })), "{late:?}");
            }
            assert!(session.control_view().is_none_or(|view| view.since.is_none()));
        }
    }

    /// The phone's `bye` ends the chain: the lock is paid, its line written once the core read it.
    #[test]
    fn the_lock_is_paid_at_bye() {
        let clock = Clock::new();
        let mut session = granted_away(waiting(&clock), &clock);
        let actions = act(&mut session, phone(PhoneMessage::Bye("closed".into())), clock.at(3_000));
        assert_eq!(paid(&actions), [lock_again("bye", Some(1))]);
        let out = session.handle(read("bye", true, false), clock.at(6_000));
        let line = out.iter().find_map(|action| match action {
            Action::Log(line) if line.event == "lock_again" => Some(line.clone()),
            _ => None,
        });
        assert_eq!(
            line,
            Some(LogLine { event: "lock_again", fields: vec![("why", "bye".into()), ("asked", true.into()), ("locked", true.into())] })
        );
        // Locked: the mark is cleared and saved, with the last away session (Part G).
        let last = session.away_last();
        assert!(last.ctl);
        assert!(out.contains(&Action::SaveAway(away::Record { on: true, owed: false, last, ..away::Record::default() })), "{out:?}");
    }

    #[test]
    fn the_lock_is_paid_at_silence_with_no_pass() {
        let clock = Clock::new();
        let mut session = granted_away(waiting_passless(&clock), &clock);
        assert_eq!(paid(&silent(&mut session, 1, 30_000, &clock)), [lock_again("silent", Some(1))]);
    }

    /// Pane check, fault 1: a reconnect's new start replaces the running session (`bye`
    /// `replaced`, its link closed), and its good pass carries the chain: no lock is paid, nothing
    /// is voided, and the picture comes back with no code.
    #[test]
    fn replaced_with_a_good_pass_carries_the_chain() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        let pass = the_pass(&typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock)).expect("a pass");
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100));
        session.handle(ask(1), clock.at(2_000));
        session.handle(Event::AwaySaved { ok: true }, clock.at(2_010));
        session.handle(Event::SelfChecked { g: 1, result: Ok(Some(500)) }, clock.at(2_020));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(2_040));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Secure, missing: Forms::NONE }, clock.at(2_050));
        session.handle(Event::InpAdded { number: 1, g: 1, added: true }, clock.at(2_100));
        assert!(session.away.record().owed);
        // The new start, the old link still up: replaced, and nothing paid.
        let mut all = act(&mut session, start2(2, NOON + 31), clock.at(31_000));
        assert!(all.contains(&Action::SendCtl { number: 1, message: HelperMessage::Bye(ByeReason::Replaced) }), "{all:?}");
        assert!(all.contains(&Action::CloseLink { number: 1 }), "{all:?}");
        for (event, at) in [
            (Event::Outside { number: 2, address: Some(Ipv4Addr::LOCALHOST) }, 31_020),
            (offer(2), 31_050),
            (Event::Published { number: 2, outcome: Ok(()) }, 31_060),
            (answer(2, NOON + 31), 31_100),
            (Event::Connected { number: 2, profile: Profile::High }, 31_150),
            (ctl_open(2), 31_200),
            (Event::Path { number: 2, door: Door::Forwarded }, 31_250),
        ] {
            all.extend(act(&mut session, event, clock.at(at)));
        }
        let shown = act(&mut session, Event::Phone { number: 2, message: PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters")) }, clock.at(32_000));
        assert!(shown.contains(&Action::StartVideo { number: 2, locked: false }), "{shown:?}");
        all.extend(shown);
        assert_eq!(paid(&all), [], "{all:?}");
        assert!(session.away.in_chain(2));
        assert!(session.away.record().owed, "the mark stands for the chain's end");
    }

    #[test]
    fn the_lock_is_paid_when_replaced_with_no_pass() {
        let clock = Clock::new();
        let mut session = granted_away(waiting_passless(&clock), &clock);
        let actions = act(&mut session, start2(2, NOON + 31), clock.at(31_000));
        assert_eq!(paid(&actions), [lock_again("replaced", Some(1))]);
    }

    /// Each event that voids the pass ends a chain between two sessions at once, and so pays. While
    /// a session runs, it ends the chain with that session: the next end pays, and no pass carries on.
    #[test]
    fn the_lock_is_paid_at_each_event_that_voids_the_pass() {
        let clock = Clock::new();
        let mut voids = vec![
            Event::StopControl(StopBy::Hotkey),
            Event::StopControl(StopBy::Tray),
            Event::AllowControl { on: false },
            Event::Locked(true),
            Event::SessionAway,
        ];
        #[cfg(feature = "dev")]
        voids.push(Event::SecureStopKey);
        for void in voids {
            // Between two sessions.
            let mut session = granted_away(waiting(&clock), &clock);
            assert_eq!(paid(&silent(&mut session, 1, 30_000, &clock)), [], "{void:?}");
            assert_eq!(paid(&act(&mut session, void.clone(), clock.at(31_000))), [lock_again("void", Some(1))], "{void:?}");
            // While the session runs: paid at its end, which no pass carries on.
            let mut session = granted_away(waiting(&clock), &clock);
            assert_eq!(paid(&act(&mut session, void.clone(), clock.at(3_000))), [], "{void:?}");
            assert_eq!(paid(&silent(&mut session, 1, 30_000, &clock)), [lock_again("silent", Some(1))], "{void:?}");
        }
        // Lock PC from the phone, and Stop watching at the PC, while the session runs.
        let mut session = granted_away(waiting(&clock), &clock);
        session.handle(phone(PhoneMessage::LockPc), clock.at(3_000));
        assert_eq!(paid(&silent(&mut session, 1, 30_000, &clock)), [lock_again("silent", Some(1))]);
        let mut session = granted_away(waiting(&clock), &clock);
        assert_eq!(paid(&act(&mut session, Event::StopWatching, clock.at(3_000))), [lock_again("void", Some(1))]);
    }

    #[test]
    fn the_lock_is_paid_when_the_pass_runs_out() {
        let clock = Clock::new();
        let mut session = granted_away(waiting(&clock), &clock);
        silent(&mut session, 1, 30_000, &clock);
        assert_eq!(paid(&act(&mut session, tick(bytes(0)), clock.at(60_000))), []);
        assert_eq!(paid(&act(&mut session, tick(bytes(0)), clock.at(120_000))), [lock_again("late", Some(1))]);
    }

    /// Stop RigWake Screen: the untick by `stop` first (Part G), then Allow control unticked and Stop
    /// watching, as the executor tells them. The chain's lock says `stop`.
    #[test]
    fn the_lock_is_paid_at_stop_rigwake_screen() {
        let clock = Clock::new();
        let mut session = granted_away(waiting(&clock), &clock);
        let mut actions = act(&mut session, Event::Untick { by: away::By::Stop }, clock.at(3_000));
        actions.extend(act(&mut session, Event::AllowControl { on: false }, clock.at(3_000)));
        actions.extend(act(&mut session, Event::StopWatching, clock.at(3_000)));
        assert_eq!(paid(&actions), [lock_again("stop", Some(1))]);
    }

    /// The core's orderly end: `lock` goes before it exits, its word `stop` (pane check: it said
    /// `bye`, which is the phone's). With a mark and no chain, too.
    #[test]
    fn the_lock_is_paid_at_the_cores_orderly_end() {
        let clock = Clock::new();
        let mut session = granted_away(waiting(&clock), &clock);
        let actions = act(&mut session, Event::Quit, clock.at(3_000));
        assert_eq!(paid(&actions), [lock_again("stop", Some(1))]);
        let at = |wanted: &Action| actions.iter().position(|action| action == wanted);
        assert!(at(&lock_again("stop", Some(1))) < at(&Action::Exit), "{actions:?}");
        let mut session = ticked(&clock);
        session.set_away(away::Record { on: true, owed: true, ..away::Record::default() });
        let actions = act(&mut session, Event::Quit, clock.at(3_000));
        assert_eq!(paid(&actions), [lock_again("start", None)]);
        let at = |wanted: &Action| actions.iter().position(|action| action == wanted);
        assert!(at(&lock_again("start", None)) < at(&Action::Exit), "{actions:?}");
    }

    #[test]
    fn between_two_sessions_of_a_chain_nothing_is_paid() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        let opened = typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock);
        let pass = the_pass(&opened).expect("a pass");
        session = granted_after_open(session, &clock);
        let mut all = silent(&mut session, 1, 30_000, &clock);
        away_linked(&mut session, 2, NOON + 31, 31_000, &clock);
        all.extend(session.handle(ctl_open(2), clock.at(31_200)));
        all.extend(session.handle(Event::Path { number: 2, door: Door::Forwarded }, clock.at(31_250)));
        all.extend(session.handle(Event::Phone { number: 2, message: PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters")) }, clock.at(32_000)));
        all.extend(session.handle(tick(bytes(0)), clock.at(40_000)));
        all.extend(session.handle(Event::PayOwed, clock.at(41_000)));
        assert_eq!(paid(&all), [], "{all:?}");
        assert!(!session.lock_due());
        // The chain's end pays, for the grant of its first session.
        let actions = act(&mut session, Event::Phone { number: 2, message: PhoneMessage::Bye("closed".into()) }, clock.at(50_000));
        assert_eq!(paid(&actions), [lock_again("bye", Some(1))]);
    }

    /// The right code given already: the size read, and grant 1 given through its mark.
    fn granted_after_open(mut session: Session, clock: &Clock) -> Session {
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100));
        session.handle(ask(1), clock.at(2_000));
        session.handle(Event::AwaySaved { ok: true }, clock.at(2_010));
        session.handle(Event::SelfChecked { g: 1, result: Ok(Some(500)) }, clock.at(2_020));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Normal, missing: Forms::NONE }, clock.at(2_040));
        session.handle(Event::HotkeyRegistered { g: 1, desk: StopDesk::Secure, missing: Forms::NONE }, clock.at(2_050));
        session.handle(Event::InpAdded { number: 1, g: 1, added: true }, clock.at(2_100));
        session
    }

    /// No grant in the chain, no mark: its end pays nothing.
    #[test]
    fn a_chain_with_no_grant_pays_nothing() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock);
        let actions = act(&mut session, phone(PhoneMessage::Bye("closed".into())), clock.at(3_000));
        assert_eq!(paid(&actions), []);
        assert!(!session.lock_due());
    }

    /// Reading 13: a mark in the away file at the core's start is paid as at a chain's end, once.
    #[test]
    fn a_mark_found_at_the_start_is_paid() {
        let clock = Clock::new();
        let mut session = ticked(&clock);
        session.set_away(away::Record { on: true, owed: true, ..away::Record::default() });
        assert!(session.lock_due());
        assert_eq!(act(&mut session, Event::PayOwed, clock.at(100)), [lock_again("start", None)]);
        // One at a time: none while its read is still to come.
        assert_eq!(act(&mut session, Event::PayOwed, clock.at(200)), []);
        let (actions, lines) = split(session.handle(read("start", true, false), clock.at(2_100)));
        assert_eq!(actions, [Action::SaveAway(away::Record { on: true, owed: false, ..away::Record::default() })]);
        assert_eq!(lines, ["lock_again start"]);
        assert!(!session.lock_due());
        assert_eq!(act(&mut session, Event::PayOwed, clock.at(3_000)), []);
        // No mark: nothing.
        let mut session = ticked(&clock);
        assert_eq!(act(&mut session, Event::PayOwed, clock.at(100)), []);
    }

    /// The Timer's rule 6: what keeps a sleep waiting. A session from its start to its end, an away
    /// chain between two sessions, and a lock owed.
    #[test]
    fn a_session_a_chain_and_a_lock_owed_keep_a_sleep_waiting() {
        let clock = Clock::new();
        assert!(!new_session(&clock, Counts::default()).busy());
        for session in [started(&clock), offered(&clock), live(&clock), watched(&clock)] {
            assert!(session.busy());
        }
        let mut session = watched(&clock);
        session.handle(Event::StopWatching, clock.at(1_000));
        session.handle(Event::LinkClosed { number: 1, reason: CloseReason::Asked }, clock.at(1_100));
        session.handle(Event::Tick { totals: None }, clock.at(60_000));
        assert!(!session.busy());
        // The chain waits for its next session.
        let mut session = granted_away(waiting(&clock), &clock);
        silent(&mut session, 1, 30_000, &clock);
        assert!(matches!(session.phase, Phase::Idle));
        assert!(session.busy());
        // A lock owed from an earlier run.
        let mut session = ticked(&clock);
        assert!(!session.busy());
        session.set_away(away::Record { on: true, owed: true, ..away::Record::default() });
        assert!(session.busy());
    }

    /// The Timer's answer is published for no session, number 0, and counts in the day's count. How it
    /// went is no session's: only a 429 is heard, which stops every message of the day.
    #[test]
    fn the_timers_answer_belongs_to_no_session() {
        let clock = Clock::new();
        let answer = Down::Timer { sid: sid(9), t: NOON, n: 1, times: Default::default(), next_sleep: None, next_wake: None, zone: None };
        for mut session in [new_session(&clock, Counts::default()), offered(&clock), watched(&clock)] {
            let sent = session.budget.counts().sent;
            let before = std::mem::discriminant(&session.phase);
            let (actions, lines) = split(session.handle(Event::TimerAnswer(answer.clone()), clock.at(500)));
            assert_eq!(actions, [Action::Publish { number: 0, message: answer.clone() }, Action::SaveCounts(counts(sent + 1))]);
            assert_eq!(lines, Vec::<String>::new());
            // Sent, not sent, or too large to seal: the session goes on as it was.
            for event in [
                Event::Published { number: 0, outcome: Ok(()) },
                Event::Published { number: 0, outcome: Err(PublishFailure::Network) },
                Event::TooLarge { number: 0 },
            ] {
                assert_eq!(act(&mut session, event, clock.at(600)), []);
            }
            assert_eq!(std::mem::discriminant(&session.phase), before);
            assert_eq!(session.room(NOON), Ok(()));
            let limited = Event::Published { number: 0, outcome: Err(PublishFailure::Limited(LimitKind::Daily)) };
            let stopped = Counts { stopped_day: Some(DAY), ..counts(sent + 1) };
            assert_eq!(act(&mut session, limited, clock.at(700)), [Action::SaveCounts(stopped)]);
            assert_eq!(std::mem::discriminant(&session.phase), before);
            assert_eq!(session.room(NOON), Err(Held::DailyLimit));
        }
    }

    #[test]
    fn a_mark_with_nobody_signed_in_is_cleared() {
        let clock = Clock::new();
        let mut session = ticked(&clock);
        session.set_away(away::Record { on: true, owed: true, ..away::Record::default() });
        session.handle(Event::PayOwed, clock.at(100));
        let actions = act(&mut session, read("start", false, true), clock.at(2_100));
        assert_eq!(actions, [Action::SaveAway(away::Record { on: true, owed: false, ..away::Record::default() })]);
        assert!(!session.lock_due());
    }

    /// Reading 13: a PC that did not lock keeps the mark: it is paid again when a face starts (the
    /// executor's `PayOwed`), with the same word.
    #[test]
    fn a_pc_that_did_not_lock_keeps_the_mark_and_tries_at_the_next_face() {
        let clock = Clock::new();
        let mut session = granted_away(waiting(&clock), &clock);
        session.handle(phone(PhoneMessage::Bye("closed".into())), clock.at(3_000));
        let actions = act(&mut session, Event::LockAgainRead { why: "bye", asked: false, locked: false, nobody: false }, clock.at(6_000));
        assert_eq!(actions, []);
        assert!(session.lock_due());
        assert_eq!(act(&mut session, Event::PayOwed, clock.at(7_000)), [lock_again("bye", None)]);
        let actions = act(&mut session, read("bye", true, false), clock.at(9_000));
        assert!(matches!(actions[..], [Action::SaveAway(away::Record { owed: false, .. })]), "{actions:?}");
    }

    /// Rule 13: at every end with a grant standing, every key is let go (the input thread's
    /// release) before the lock is asked for.
    #[test]
    fn every_end_lets_go_of_every_key_before_the_lock() {
        let clock = Clock::new();
        let ends: Vec<(Session, Event)> = vec![
            (granted_away(waiting(&clock), &clock), phone(PhoneMessage::Bye("closed".into()))),
            (granted_away(waiting(&clock), &clock), Event::StopWatching),
            (granted_away(waiting(&clock), &clock), Event::Quit),
            (granted_away(waiting_passless(&clock), &clock), Event::LinkClosed { number: 1, reason: CloseReason::Silent }),
            (granted_away(waiting_passless(&clock), &clock), start2(2, NOON + 31)),
        ];
        for (mut session, end) in ends {
            let actions = act(&mut session, end.clone(), clock.at(31_000));
            let released = actions.iter().position(|action| matches!(action, Action::Input { order: InputOrder::End(_), .. }));
            let locked = actions.iter().position(|action| matches!(action, Action::LockAgain { .. }));
            assert!(released.is_some() && locked.is_some() && released < locked, "{end:?}: {actions:?}");
        }
        // The executor waits for that grant's counts, or 1 s, before it tells the face.
        let mut session = granted_away(waiting(&clock), &clock);
        let actions = act(&mut session, phone(PhoneMessage::Bye("closed".into())), clock.at(3_000));
        assert_eq!(paid(&actions), [lock_again("bye", Some(1))]);
    }

    // ---- Stage 3, build step 2, Part G: what stops an away session (readings 15 and 20) ----

    fn touch(number: u64) -> Event {
        Event::Phone { number, message: PhoneMessage::Touch }
    }

    /// Whether `actions` end session `number` with `bye` `why`, and close its link.
    fn ends_with(actions: &[Action], number: u64, why: ByeReason) -> bool {
        actions.contains(&Action::SendCtl { number, message: HelperMessage::Bye(why) }) && actions.contains(&Action::CloseLink { number })
    }

    /// The away file as the rules of away write it when the switch goes off: unticked, its end time
    /// gone, its counts kept.
    fn written_off(actions: &[Action]) -> bool {
        actions.iter().any(|action| matches!(action, Action::SaveAway(away::Record { on: false, until: 0, .. })))
    }

    /// Session 1 opened by the right code at 1 s (the code file read at 1.005 s), its size read.
    fn opened(clock: &Clock) -> (Session, String) {
        let mut session = waiting(clock);
        let pass = the_pass(&typed(&mut session, 1, CODE, Some(kept()), 1_000, clock)).expect("a pass");
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100));
        (session, pass)
    }

    /// Reading 15: in an away session after the code a real touch feeds "Still there?", one in 5 s
    /// at most; a second inside 5 s is dropped. Before the code, and in a home session, `touch` is
    /// no message: dropped and counted.
    #[test]
    fn touch_feeds_the_clock_and_a_second_inside_5_s_is_dropped() {
        let clock = Clock::new();
        let idle = away::Timing::REAL.idle_ms();
        // Before the code.
        let mut session = waiting(&clock);
        assert_eq!(act(&mut session, touch(1), clock.at(500)), [Action::CtlUnread { number: 1 }]);
        // After it: a touch at 100 s is taken, one 3 s later is dropped. Neither is answered.
        let (mut session, _) = opened(&clock);
        assert_eq!(act(&mut session, touch(1), clock.at(100_000)), []);
        assert_eq!(act(&mut session, touch(1), clock.at(103_000)), []);
        assert!(!ends_with(&act(&mut session, tick(bytes(0)), clock.at(100_000 + idle - 1)), 1, ByeReason::Idle));
        assert!(ends_with(&act(&mut session, tick(bytes(0)), clock.at(100_000 + idle)), 1, ByeReason::Idle));
        // One 5 s after the last taken is taken too.
        let (mut session, _) = opened(&clock);
        session.handle(touch(1), clock.at(100_000));
        session.handle(touch(1), clock.at(105_000));
        assert!(!ends_with(&act(&mut session, tick(bytes(0)), clock.at(100_000 + idle)), 1, ByeReason::Idle));
        assert!(ends_with(&act(&mut session, tick(bytes(0)), clock.at(105_000 + idle)), 1, ByeReason::Idle));
        // A home session reads none.
        let mut session = watched(&clock);
        assert_eq!(act(&mut session, touch(1), clock.at(500)), [Action::CtlUnread { number: 1 }]);
    }

    // ---- Unlock (the unlock plan, part H3) ----------------------------------------------------

    /// `session` under full, with the PC locked at `at` and Windows' lock picture up.
    #[cfg(feature = "dev")]
    fn on_the_lock_picture(mut session: Session, at: u64, clock: &Clock) -> Session {
        session.set_reach(Reach::Full);
        session.stop_keys_heard();
        session.handle(Event::Locked(true), clock.at(at));
        session.set_lock_picture(true);
        session
    }

    /// A home session at the lock picture, `lock_open` taken at 2 s and Ctrl pressed.
    #[cfg(feature = "dev")]
    fn trying(clock: &Clock) -> Session {
        let mut session = on_the_lock_picture(watched_with(clock, bonded()), 900, clock);
        assert_eq!(session.handle(phone(PhoneMessage::LockOpen), clock.at(2_000)), [press(1, LockKey::Ctrl)]);
        assert_eq!(session.handle(pressed(1, LockKey::Ctrl), clock.at(2_010)), []);
        session
    }

    #[cfg(feature = "dev")]
    fn press(n: u64, key: LockKey) -> Action {
        input(InputOrder::LockOpen { n, key })
    }

    /// The input thread pressed try `n`'s `key`.
    #[cfg(feature = "dev")]
    fn pressed(n: u64, key: LockKey) -> Event {
        Event::LockPressed { n, key, result: LockPress::Pressed(crate::input::target::Found::Normal) }
    }

    /// The answer to `lock_open` and its line. `key`: the last key sent, if one was.
    #[cfg(feature = "dev")]
    fn lock_answer(ok: bool, r: LockWord, key: Option<LockKey>) -> [Action; 2] {
        let mut fields = vec![("session", 1.into()), ("ok", ok.into()), ("r", r.word().into())];
        if let Some(key) = key {
            fields.extend([("key", key.word().into()), ("found", "normal".into())]);
        }
        [ctl(HelperMessage::LockOpen { ok, r }), Action::Log(LogLine { event: "lock_open", fields })]
    }

    /// The presses, the answers and their lines in `actions`, in order.
    #[cfg(feature = "dev")]
    fn of_the_try(actions: Vec<Action>) -> Vec<Action> {
        let one = |action: &Action| {
            matches!(
                action,
                Action::Input { order: InputOrder::LockOpen { .. }, .. }
                    | Action::SendCtl { message: HelperMessage::LockOpen { .. }, .. }
                    | Action::Log(LogLine { event: "lock_open", .. })
            )
        };
        actions.into_iter().filter(one).collect()
    }

    /// The clock at `at`, with what it did for the try.
    #[cfg(feature = "dev")]
    fn ticks(session: &mut Session, at: u64, clock: &Clock) -> Vec<Action> {
        of_the_try(session.handle(Event::Tick { totals: None }, clock.at(at)))
    }

    /// Rule 2: before the code nothing of it is read; after the right one it presses.
    #[cfg(feature = "dev")]
    #[test]
    fn lock_open_before_the_code_is_dropped_and_counted() {
        let clock = Clock::new();
        let mut session = on_the_lock_picture(waiting(&clock), 300, &clock);
        assert_eq!(session.handle(phone(PhoneMessage::LockOpen), clock.at(500)), [Action::CtlUnread { number: 1 }]);
        typed(&mut session, 1, "111111", Some(kept()), 600, &clock);
        session.handle(Event::AwaySaved { ok: true }, clock.at(610));
        assert_eq!(session.handle(phone(PhoneMessage::LockOpen), clock.at(700)), [Action::CtlUnread { number: 1 }]);
        assert_eq!(ticks(&mut session, 3_000, &clock), []);
        // Right, after one wrong: the count is saved before the answer.
        typed(&mut session, 1, CODE, Some(kept()), 5_000, &clock);
        session.handle(Event::AwaySaved { ok: true }, clock.at(5_010));
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(5_100));
        assert_eq!(session.handle(phone(PhoneMessage::LockOpen), clock.at(6_000)), [press(1, LockKey::Ctrl)]);
        assert!(!session.away.record().owed);
    }

    /// Rule 2: the session the bond is made in is under the QR key, before Matches and after it.
    #[cfg(feature = "dev")]
    #[test]
    fn lock_open_in_a_qr_session_is_not_bonded() {
        let clock = Clock::new();
        let no = lock_answer(false, LockWord::NotBonded, None);
        let mut session = bonding(&clock);
        session.set_reach(Reach::Full);
        session.set_lock_picture(true);
        assert_eq!(session.handle(phone(PhoneMessage::LockOpen), clock.at(500)), no);
        let mut session = key_sent(&clock);
        session.handle(phone(PhoneMessage::BondKept), clock.at(6_000));
        assert!(session.control_view().is_some_and(|view| view.bonded && view.allow));
        session.set_reach(Reach::Full);
        session.set_lock_picture(true);
        assert_eq!(session.handle(phone(PhoneMessage::LockOpen), clock.at(7_000)), no);
    }

    /// Rule 4: Space once, 1 s after the ask, if the lock picture is still up.
    #[cfg(feature = "dev")]
    #[test]
    fn space_goes_once_1_s_later_only_while_the_lock_picture_stays() {
        let clock = Clock::new();
        let mut session = trying(&clock);
        assert_eq!(ticks(&mut session, 2_500, &clock), []);
        // The session wakes itself for it.
        assert_eq!(session.next_deadline(), Some(clock.instant(3_000)));
        assert_eq!(ticks(&mut session, 2_999, &clock), []);
        assert_eq!(ticks(&mut session, 3_000, &clock), [press(1, LockKey::Space)]);
        session.handle(pressed(1, LockKey::Space), clock.at(3_010));
        assert_eq!(ticks(&mut session, 3_100, &clock), []);
        assert_eq!(ticks(&mut session, 3_900, &clock), []);
        // The picture is gone before that second is over: no Space, and the try is over at once.
        let mut session = trying(&clock);
        session.set_lock_picture(false);
        assert_eq!(ticks(&mut session, 2_500, &clock), lock_answer(false, LockWord::State, Some(LockKey::Ctrl)));
        session.set_lock_picture(true);
        assert_eq!(ticks(&mut session, 3_000, &clock), []);
        // The page went away meanwhile: no Space either.
        let mut session = trying(&clock);
        session.handle(phone(PhoneMessage::Pause), clock.at(2_200));
        assert_eq!(ticks(&mut session, 3_000, &clock), lock_answer(false, LockWord::State, Some(LockKey::Ctrl)));
    }

    /// Ctrl opened the box right before that second, and the watcher has not seen it yet: Space goes
    /// out, and the input thread refuses it. That is no end: the read that comes says it was Ctrl.
    /// With no such read the try ends `none` at its 2 s, and no other key goes out.
    #[cfg(feature = "dev")]
    #[test]
    fn a_refused_space_waits_for_the_desk_read() {
        let clock = Clock::new();
        let refused = |result: LockPress| {
            let mut session = trying(&clock);
            assert_eq!(ticks(&mut session, 3_000, &clock), [press(1, LockKey::Space)]);
            let word = Event::LockPressed { n: 1, key: LockKey::Space, result };
            let said = of_the_try(session.handle(word, clock.at(3_010)));
            (session, said)
        };
        for result in [LockPress::OtherDesktop, LockPress::NotLocked] {
            let (mut session, said) = refused(result);
            assert_eq!(said, [], "{result:?}");
            session.set_lock_picture(false);
            let actions = session.handle(Event::Desktop(Desk::Lock), clock.at(3_100));
            assert_eq!(actions[..2], lock_answer(true, LockWord::Ctrl, Some(LockKey::Ctrl)), "{result:?}");
            assert_eq!(ticks(&mut session, 4_000, &clock), [], "{result:?}");
            // The read never comes.
            let (mut session, _) = refused(result);
            assert_eq!(session.next_deadline(), Some(clock.instant(4_000)), "{result:?}");
            assert_eq!(ticks(&mut session, 3_100, &clock), [], "{result:?}");
            assert_eq!(ticks(&mut session, 3_999, &clock), [], "{result:?}");
            assert_eq!(ticks(&mut session, 4_000, &clock), lock_answer(false, LockWord::None, Some(LockKey::Ctrl)), "{result:?}");
            // Unlocked at the PC, or another desktop: over at once, as before.
            for event in [Event::Locked(false), Event::Desktop(Desk::Prompt)] {
                let (mut session, _) = refused(result);
                let actions = of_the_try(session.handle(event, clock.at(3_100)));
                assert_eq!(actions, lock_answer(false, LockWord::State, Some(LockKey::Ctrl)), "{result:?}");
            }
        }
        // Every other no to Space ends the try, as before.
        for (result, r) in [
            (LockPress::Grant, LockWord::State),
            (LockPress::Desk, LockWord::State),
            (LockPress::Unread, LockWord::State),
            (LockPress::Own, LockWord::State),
            (LockPress::Failed, LockWord::Error),
        ] {
            let (mut session, said) = refused(result);
            assert_eq!(said[..1], [ctl(HelperMessage::LockOpen { ok: false, r })], "{result:?}");
            assert_eq!(ticks(&mut session, 4_000, &clock), [], "{result:?}");
        }
    }

    /// The PIN box is up when the desktop reads as the lock screen: yes, with the last key pressed,
    /// at that read. The lock's end that comes with it, and the threads' moves, say nothing more. Any
    /// other desktop is a no.
    #[cfg(feature = "dev")]
    #[test]
    fn the_try_ends_ok_when_the_desk_turns_lock() {
        let clock = Clock::new();
        let mut session = trying(&clock);
        // The reader's fact is gone by then.
        session.set_lock_picture(false);
        let actions = session.handle(Event::Desktop(Desk::Lock), clock.at(2_300));
        assert_eq!(actions[..2], lock_answer(true, LockWord::Ctrl, Some(LockKey::Ctrl)));
        assert_eq!(actions[2], moves(1, Desk::Lock));
        for event in [Event::Locked(false), stands(1), shows(1)] {
            assert_eq!(of_the_try(session.handle(event, clock.at(2_400))), []);
        }
        assert_eq!(ticks(&mut session, 3_000, &clock), []);
        // After Space it was Space.
        let mut session = trying(&clock);
        ticks(&mut session, 3_000, &clock);
        session.handle(pressed(1, LockKey::Space), clock.at(3_010));
        let actions = session.handle(Event::Desktop(Desk::Lock), clock.at(3_200));
        assert_eq!(actions[..2], lock_answer(true, LockWord::Space, Some(LockKey::Space)));
        for desk in [Desk::Prompt, Desk::Signin, Desk::Unreachable] {
            let mut session = trying(&clock);
            let actions = session.handle(Event::Desktop(desk), clock.at(2_300));
            assert_eq!(of_the_try(actions), lock_answer(false, LockWord::State, Some(LockKey::Ctrl)), "{desk:?}");
            assert_eq!(ticks(&mut session, 3_000, &clock), [], "{desk:?}");
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_try_ends_none_after_2_s() {
        let clock = Clock::new();
        let mut session = trying(&clock);
        ticks(&mut session, 3_000, &clock);
        session.handle(pressed(1, LockKey::Space), clock.at(3_010));
        assert_eq!(ticks(&mut session, 3_999, &clock), []);
        assert_eq!(ticks(&mut session, 4_000, &clock), lock_answer(false, LockWord::None, Some(LockKey::Space)));
        // One answer: a PIN box that opens later is no word on it.
        assert_eq!(of_the_try(session.handle(Event::Desktop(Desk::Lock), clock.at(4_100))), []);
    }

    /// Rule 3: someone unlocks at the PC in that second. No Space goes to the desktop.
    #[cfg(feature = "dev")]
    #[test]
    fn an_unlock_at_the_pc_cancels_the_space() {
        let clock = Clock::new();
        let mut session = trying(&clock);
        let actions = of_the_try(session.handle(Event::Locked(false), clock.at(2_500)));
        assert_eq!(actions, lock_answer(false, LockWord::State, Some(LockKey::Ctrl)));
        assert_eq!(ticks(&mut session, 3_000, &clock), []);
        assert_eq!(ticks(&mut session, 4_000, &clock), []);
    }

    /// Pick 4: locked alone is not the lock picture. Another account's desktop shows as locked, and
    /// so does a lock only the face told of: no key goes there. The reader makes the fact (`app.rs`,
    /// `only_the_cores_own_lock_on_the_normal_desktop_is_the_lock_picture`).
    #[cfg(feature = "dev")]
    #[test]
    fn another_accounts_lock_is_not_the_lock_picture() {
        let clock = Clock::new();
        let mut session = on_the_lock_picture(watched_with(&clock, bonded()), 900, &clock);
        session.set_lock_picture(false);
        assert_eq!(session.handle(phone(PhoneMessage::LockOpen), clock.at(2_000)), lock_answer(false, LockWord::State, None));
        assert_eq!(ticks(&mut session, 3_000, &clock), []);
    }

    /// Rule 6: with the PIN box up, control is asked for and given as at any lock screen, and away the
    /// mark of the lock owed is saved before anything of the input.
    #[cfg(feature = "dev")]
    #[test]
    fn control_on_the_pin_box_is_asked_as_today() {
        let clock = Clock::new();
        let on_the_pin_box = |session: &mut Session, at: u64| {
            session.set_lock_picture(false);
            assert_eq!(session.handle(Event::Desktop(Desk::Lock), clock.at(at))[..2], lock_answer(true, LockWord::Ctrl, Some(LockKey::Ctrl)));
            for event in [Event::Locked(false), stands(1), shows(1)] {
                session.handle(event, clock.at(at + 10));
            }
        };
        let check = input(InputOrder::SelfCheck { g: 1, w: WIDTH, h: HEIGHT });
        let mut session = trying(&clock);
        on_the_pin_box(&mut session, 2_300);
        assert_eq!(act(&mut session, ask(1), clock.at(3_000)), [Action::PublishGrant(1), check.clone()]);
        // Away: the mark, and only then the self-check.
        let (session, _) = opened(&clock);
        let mut session = on_the_lock_picture(session, 1_200, &clock);
        session.handle(phone(PhoneMessage::LockOpen), clock.at(2_000));
        session.handle(pressed(1, LockKey::Ctrl), clock.at(2_010));
        on_the_pin_box(&mut session, 2_300);
        assert!(!session.away.record().owed);
        let actions = act(&mut session, ask(1), clock.at(3_000));
        assert!(matches!(actions[..], [Action::PublishGrant(1), Action::SaveAway(away::Record { owed: true, .. })]), "{actions:?}");
        assert_eq!(act(&mut session, Event::AwaySaved { ok: true }, clock.at(3_010)), [check]);
    }

    /// A new ask, and the session's end, end the try: the page hears it while `ctl` is open, before
    /// the `bye`. With the link gone only the line is written.
    #[cfg(feature = "dev")]
    #[test]
    fn an_ask_or_the_sessions_end_drops_the_try() {
        let clock = Clock::new();
        let dropped = lock_answer(false, LockWord::State, Some(LockKey::Ctrl));
        let mut session = trying(&clock);
        let actions = session.handle(ask(1), clock.at(2_300));
        assert_eq!(actions[..2], dropped);
        // The ask is judged as today: the PC is locked.
        assert!(actions.contains(&no(1, CtlNo::Locked)), "{actions:?}");
        assert_eq!(ticks(&mut session, 3_000, &clock), []);
        let mut session = trying(&clock);
        let actions = session.handle(Event::StopWatching, clock.at(2_300));
        assert_eq!(actions[..3], [&dropped[..], &[bye(ByeReason::Stopped)]].concat());
        let mut session = trying(&clock);
        let actions = session.handle(Event::LinkClosed { number: 1, reason: CloseReason::Silent }, clock.at(2_300));
        assert_eq!(of_the_try(actions), dropped[1..]);
    }

    /// Reading 15: with no touch the helper ends the chain itself, 10 minutes, 60 s and 5 s after the
    /// last touch or the right code. The clock is the chain's: a session by the pass takes it over,
    /// and the pass is no touch.
    #[test]
    fn the_helper_ends_a_silent_chain_itself() {
        let clock = Clock::new();
        let idle = away::Timing::REAL.idle_ms();
        let opened_at = 1_005;
        let (mut session, _) = opened(&clock);
        assert!(!ends_with(&act(&mut session, tick(bytes(0)), clock.at(opened_at + idle - 1)), 1, ByeReason::Idle));
        let actions = act(&mut session, tick(bytes(0)), clock.at(opened_at + idle));
        assert!(ends_with(&actions, 1, ByeReason::Idle), "{actions:?}");
        assert!(!session.away.in_chain(1));
        // Carried on by the pass: the second session ends at the first one's time.
        let (mut session, pass) = opened(&clock);
        silent(&mut session, 1, 30_000, &clock);
        away_linked(&mut session, 2, NOON + 31, 31_000, &clock);
        session.handle(ctl_open(2), clock.at(31_200));
        session.handle(Event::Path { number: 2, door: Door::Forwarded }, clock.at(31_250));
        session.handle(Event::Phone { number: 2, message: PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters")) }, clock.at(32_000));
        assert!(session.away.in_chain(2));
        assert!(!ends_with(&act(&mut session, tick(bytes(0)), clock.at(opened_at + idle - 1)), 2, ByeReason::Idle));
        assert!(ends_with(&act(&mut session, tick(bytes(0)), clock.at(opened_at + idle)), 2, ByeReason::Idle));
    }

    /// Reading 20, rule 9: the untick ends an away session at once, a grant in it first, with `bye`
    /// `away_off`; a session that waits for its code too. A home session keeps its picture, and its
    /// grant ends, as at any stop at the PC, with Allow control left as it is.
    #[test]
    fn an_untick_ends_an_away_session_at_once_and_keeps_a_home_picture() {
        let clock = Clock::new();
        let mut session = granted_away(waiting(&clock), &clock);
        let actions = act(&mut session, Event::Away { on: false }, clock.at(3_000));
        assert!(ends_with(&actions, 1, ByeReason::AwayOff), "{actions:?}");
        let released = actions.iter().position(|action| matches!(action, Action::Input { order: InputOrder::End(_), .. }));
        let bye_at = actions.iter().position(|action| *action == bye(ByeReason::AwayOff));
        assert!(released.is_some() && released < bye_at, "{actions:?}");
        assert!(actions.contains(&Action::ForgetCode) && written_off(&actions), "{actions:?}");
        assert!(!session.away_on());
        // Waiting for its code: the same.
        let mut session = waiting(&clock);
        let actions = act(&mut session, Event::Away { on: false }, clock.at(500));
        assert!(ends_with(&actions, 1, ByeReason::AwayOff), "{actions:?}");
        // A home session, ticked: no `bye`, no close, the picture goes on; its grant ends.
        let mut session = controlled(&clock);
        session.handle(Event::Away { on: true }, clock.at(1_200));
        let actions = act(&mut session, Event::Away { on: false }, clock.at(2_000));
        let ending = ended(1, Some(Trigger::Ended), Some(OffReason::Tray));
        assert_eq!(actions[..ending.len()], ending[..], "{actions:?}");
        assert!(!actions.iter().any(|action| matches!(
            action,
            Action::CloseLink { .. } | Action::StopVideo { .. } | Action::SendCtl { message: HelperMessage::Bye(_), .. }
        )), "{actions:?}");
        assert!(session.control_view().expect("control").allow);
        assert_eq!(session.tray_view(), view(Icon::Watching, "Someone is watching"));
        assert!(!session.away_on());
    }

    /// Review finding 1 (S1, rule 9): a ticked session has its forwarded socket from its link's
    /// start, before its path is read. Every way the switch goes off ends it at once, so the socket
    /// is closed then: with `bye` `away_off` once `ctl` is open, else with the link's close alone.
    #[test]
    fn an_untick_ends_a_session_whose_path_is_not_read() {
        let clock = Clock::new();
        let closes = |actions: &[Action]| actions.contains(&Action::CloseLink { number: 1 });
        // Linked, `ctl` not open, the path not read: each untick closes the link.
        for event in [Event::Away { on: false }, Event::Untick { by: away::By::Stop }, Event::Untick { by: away::By::Bond }] {
            let mut session = ticked(&clock);
            away_linked(&mut session, 1, NOON, 0, &clock);
            let actions = act(&mut session, event.clone(), clock.at(300));
            assert!(closes(&actions), "{event:?}: {actions:?}");
            assert!(!session.away_on());
            // The path read after changes nothing: the session is over.
            assert!(!sends(&act(&mut session, Event::Path { number: 1, door: Door::Forwarded }, clock.at(400))));
        }
        // `ctl` open: the page hears `bye` `away_off`.
        let mut session = ticked(&clock);
        away_linked(&mut session, 1, NOON, 0, &clock);
        session.handle(ctl_open(1), clock.at(200));
        let actions = act(&mut session, Event::Away { on: false }, clock.at(300));
        assert!(ends_with(&actions, 1, ByeReason::AwayOff), "{actions:?}");
        // The link started with its forwarded socket, not linked yet.
        let mut session = ticked(&clock);
        session.handle(start2(1, NOON), clock.at(0));
        session.handle(Event::Outside { number: 1, address: Some(Ipv4Addr::LOCALHOST) }, clock.at(20));
        let actions = act(&mut session, Event::Away { on: false }, clock.at(30));
        assert!(closes(&actions), "{actions:?}");
        // The end time, by the clock.
        let mut session = ticked(&clock);
        session.set_away(away::Record { on: true, until: NOON + 2, ..away::Record::default() });
        away_linked(&mut session, 1, NOON, 0, &clock);
        let actions = act(&mut session, tick(bytes(0)), clock.at(2_000));
        assert!(closes(&actions), "{actions:?}");
        assert!(!session.away_on());
        // A session that read home first keeps its picture, as any home session does.
        let mut session = ticked(&clock);
        away_linked(&mut session, 1, NOON, 0, &clock);
        session.handle(ctl_open(1), clock.at(200));
        session.handle(Event::Path { number: 1, door: Door::Home }, clock.at(250));
        assert!(!closes(&act(&mut session, Event::Away { on: false }, clock.at(300))));
    }

    /// Review finding 2 (rule 5): before the code nobody sees anything, so the tray is as before a
    /// session, its path read or not, locked or not. The right code makes it "Someone is watching".
    #[test]
    fn the_tray_is_as_before_a_session_until_the_code() {
        let clock = Clock::new();
        let mut session = ticked(&clock);
        away_linked(&mut session, 1, NOON, 0, &clock);
        session.handle(ctl_open(1), clock.at(200));
        assert_eq!(session.tray_view(), view(Icon::Idle, "Ready"), "the path not read");
        session.handle(Event::Path { number: 1, door: Door::Forwarded }, clock.at(250));
        assert_eq!(session.tray_view(), view(Icon::Idle, "Ready"), "waiting for the code");
        session.handle(Event::Locked(true), clock.at(300));
        assert_eq!(session.tray_view(), view(Icon::Idle, "Ready"), "locked");
        session.handle(Event::Locked(false), clock.at(350));
        typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock);
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100));
        assert_eq!(session.tray_view(), view(Icon::Watching, "Someone is watching"));
    }

    /// Reading 20: the bond going and Stop RigWake Screen untick, as the tray's untick does, each by
    /// its own word; the chain's lock says `stop` for Stop RigWake Screen. Unticked already, neither
    /// does anything.
    #[test]
    fn the_bond_going_and_stop_rigwake_screen_untick() {
        let clock = Clock::new();
        let mut session = granted_away(waiting(&clock), &clock);
        let actions = act(&mut session, Event::Untick { by: away::By::Stop }, clock.at(3_000));
        assert!(ends_with(&actions, 1, ByeReason::AwayOff), "{actions:?}");
        assert_eq!(paid(&actions), [lock_again("stop", Some(1))]);
        assert!(actions.contains(&Action::AwayOff(away::By::Stop)) && actions.contains(&Action::ForgetCode) && written_off(&actions));
        assert!(!session.away_on());
        let mut session = waiting(&clock);
        let actions = act(&mut session, Event::Untick { by: away::By::Bond }, clock.at(500));
        assert!(ends_with(&actions, 1, ByeReason::AwayOff), "{actions:?}");
        assert!(actions.contains(&Action::AwayOff(away::By::Bond)) && actions.contains(&Action::ForgetCode) && written_off(&actions));
        assert!(!session.away_on());
        for by in [away::By::Stop, away::By::Bond] {
            let mut session = watched(&clock);
            assert_eq!(act(&mut session, Event::Untick { by }, clock.at(500)), [], "{by:?}");
        }
    }

    /// Reading 9: the tenth wrong code in a row is counted, saved unticked with its code gone, then
    /// answered; the session ends with `bye` `away_off`, and the switch is off by `limit`.
    #[test]
    fn a_limit_unticks_and_says_away_off() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        let mut at = 1_000;
        for _ in 0..9 {
            typed(&mut session, 1, "111111", Some(kept()), at, &clock);
            session.handle(Event::AwaySaved { ok: true }, clock.at(at + 10));
            at += 2_100;
        }
        assert_eq!(
            typed(&mut session, 1, "111111", Some(kept()), at, &clock),
            [Action::ForgetCode, Action::SaveAway(away::Record { on: false, row: 10, all: 10, ..away::Record::default() })]
        );
        let actions = act(&mut session, Event::AwaySaved { ok: true }, clock.at(at + 10));
        let answered = actions.iter().position(|action| *action == answer_of(Answer::Wrong(Tried::Code)));
        let bye_at = actions.iter().position(|action| *action == bye(ByeReason::AwayOff));
        assert!(answered.is_some() && answered < bye_at, "{actions:?}");
        assert!(ends_with(&actions, 1, ByeReason::AwayOff) && actions.contains(&Action::AwayOff(away::By::Limit)), "{actions:?}");
        // The limit's own notice says it (the executor's): no notice of a wrong code for the tenth.
        assert!(!actions.contains(&Action::NotifyAwayWrong), "{actions:?}");
        assert!(!session.away_on());
    }

    /// "A wrong code also shows a notice at the PC": after its save, with its answer. A wrong pass
    /// and a right code show none.
    #[test]
    fn a_wrong_code_shows_a_notice_at_the_pc() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        typed(&mut session, 1, "111111", Some(kept()), 1_000, &clock);
        assert_eq!(
            act(&mut session, Event::AwaySaved { ok: true }, clock.at(1_010)),
            [answer_of(Answer::Wrong(Tried::Code)), Action::NotifyAwayWrong]
        );
        let mut session = waiting(&clock);
        session.handle(pass_of("AbCdEfGhIjKlMnOpQrSt-_"), clock.at(1_000));
        assert!(!act(&mut session, Event::AwaySaved { ok: true }, clock.at(1_010)).contains(&Action::NotifyAwayWrong));
        let mut session = waiting(&clock);
        assert!(!typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock).contains(&Action::NotifyAwayWrong));
    }

    /// The switch's end time unticks it by itself: a running away session ends with `bye`
    /// `away_off`, and with nobody watching the clock still runs, each second while it is ticked.
    #[test]
    fn the_end_time_ends_a_running_away_session() {
        let clock = Clock::new();
        let until = NOON + 60;
        let mut session = ticked(&clock);
        session.set_away(away::Record { on: true, until, ..away::Record::default() });
        away_linked(&mut session, 1, NOON, 0, &clock);
        session.handle(ctl_open(1), clock.at(200));
        session.handle(Event::Path { number: 1, door: Door::Forwarded }, clock.at(250));
        typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock);
        assert!(!ends_with(&act(&mut session, tick(bytes(0)), clock.at(59_000)), 1, ByeReason::AwayOff));
        let actions = act(&mut session, tick(bytes(0)), clock.at(60_000));
        assert!(ends_with(&actions, 1, ByeReason::AwayOff), "{actions:?}");
        assert!(actions.contains(&Action::AwayOff(away::By::EndTime)) && actions.contains(&Action::ForgetCode) && written_off(&actions));
        assert!(!session.away_on());
        // Idle and ticked: the next tick is due within a second, and the end time unticks.
        let mut session = ticked(&clock);
        session.set_away(away::Record { on: true, until, ..away::Record::default() });
        session.handle(Event::Away { on: true }, clock.at(58_500));
        assert!(session.next_deadline().is_some_and(|at| at <= clock.instant(59_500)));
        let actions = act(&mut session, Event::Tick { totals: None }, clock.at(60_000));
        assert!(actions.contains(&Action::AwayOff(away::By::EndTime)) && written_off(&actions), "{actions:?}");
        assert!(!session.away_on());
    }

    /// The last away session is kept in the away file's three values at its chain's end, and given
    /// to the tray: when, how long, with control.
    #[test]
    fn the_last_away_session_is_kept_in_three_values() {
        let clock = Clock::new();
        assert_eq!(ticked(&clock).away_last(), Last::default());
        let mut session = granted_away(waiting(&clock), &clock);
        let actions = act(&mut session, phone(PhoneMessage::Bye("closed".into())), clock.at(4_100));
        let last = Last { at: NOON + 1, s: 3, ctl: true };
        assert!(actions.contains(&Action::SaveAway(away::Record { on: true, owed: true, last, ..away::Record::default() })), "{actions:?}");
        assert_eq!(session.away_last(), last);
        // With no grant: `ctl` false.
        let (mut session, _) = opened(&clock);
        session.handle(phone(PhoneMessage::Bye("closed".into())), clock.at(10_100));
        assert_eq!(session.away_last(), Last { at: NOON + 1, s: 9, ctl: false });
    }

    // ---- Stage 3, build step 2, Part H: the modes and the data figure (readings 16 and 17) ----

    /// The counters with `video` bytes sent as pictures and `socket` bytes at the sockets both ways.
    fn counted(video: u64, socket: u64) -> Totals {
        Totals { video_bytes: video, socket_bytes: socket, ..Totals::default() }
    }

    fn mode(mode: AwayMode) -> Event {
        phone(PhoneMessage::Mode(mode))
    }

    /// The `mode` log lines among `actions`, as (m, by).
    fn mode_lines(actions: &[Action]) -> Vec<(String, String)> {
        fields_of(actions, "mode")
            .into_iter()
            .map(|fields| {
                assert_eq!(fields.first(), Some(&("session", 1.into())), "{fields:?}");
                let word = |name: &str| match fields.iter().find(|(field, _)| *field == name) {
                    Some((_, Value::String(word))) => word.clone(),
                    other => panic!("{name}: {other:?}"),
                };
                (word("m"), word("by"))
            })
            .collect()
    }

    /// The bitrates the encoder was told among `actions`.
    fn bitrates(actions: &[Action]) -> Vec<u32> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::Video { order: VideoOrder::SetBitrate(bitrate), .. } => Some(*bitrate),
                _ => None,
            })
            .collect()
    }

    /// Reading 16: every away session starts in Saver, a new one by the pass too: the link's cap,
    /// 30 pictures at 1.5 Mb/s, the page told, the log line. Its bitrate follows the estimate at
    /// 85 % between 0.5 Mb/s and 85 % of the cap.
    #[test]
    fn an_away_session_starts_in_saver() {
        let clock = Clock::new();
        let mut session = waiting(&clock);
        let actions = session.handle(Event::Phone { number: 1, message: PhoneMessage::Code(sent(CODE)) }, clock.at(1_000));
        assert_eq!(split(actions).0, [Action::ReadCode { number: 1, sent: sent(CODE) }]);
        let actions = session.handle(Event::CodeRead { number: 1, sent: sent(CODE), kept: Some(kept()) }, clock.at(1_005));
        assert_eq!(mode_lines(&actions), [("saver".to_string(), "start".to_string())]);
        let actions = split(actions).0;
        let at = actions.iter().position(|action| *action == Action::CodeOk { number: 1 }).expect("the code to the link");
        assert_eq!(
            actions[at + 1..at + 4],
            [
                Action::Mode { number: 1, mode: AwayMode::Saver },
                video(VideoOrder::Rate { fps: 30, bitrate: AWAY_START_TARGET }),
                ctl(HelperMessage::Mode(AwayMode::Saver)),
            ]
        );
        // The first second's step: the estimate the link starts from gives the same 1.5 Mb/s.
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100));
        assert_eq!(bitrates(&act(&mut session, tick(counted(250_000, 260_000)), clock.at(2_200))), Vec::<u32>::new());
        // A low estimate: no lower than 0.5 Mb/s, where home stays at 3.
        let actions = act(&mut session, Event::Estimate { number: 1, bps: 100_000 }, clock.at(2_300));
        assert_eq!(bitrates(&actions), [AWAY_FLOOR]);
        let actions = act(&mut session, tick(counted(500_000, 520_000)), clock.at(3_300));
        assert_eq!(bitrates(&actions), Vec::<u32>::new());
        // A high one: at most 85 % of Saver's 2 Mb/s.
        let actions = act(&mut session, Event::Estimate { number: 1, bps: 30_000_000 }, clock.at(3_400));
        assert_eq!(bitrates(&actions), [1_700_000]);

        // A session by the pass starts in Saver again, whatever the last one was in.
        let (mut session, pass) = opened(&clock);
        session.handle(mode(AwayMode::Full), clock.at(2_000));
        silent(&mut session, 1, 30_000, &clock);
        away_linked(&mut session, 2, NOON + 31, 31_000, &clock);
        session.handle(ctl_open(2), clock.at(31_200));
        session.handle(Event::Path { number: 2, door: Door::Forwarded }, clock.at(31_250));
        let pass = PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters"));
        let actions = split(session.handle(Event::Phone { number: 2, message: pass }, clock.at(32_000))).0;
        assert!(actions.contains(&Action::Mode { number: 2, mode: AwayMode::Saver }), "{actions:?}");
        assert!(actions.contains(&Action::Video { number: 2, order: VideoOrder::Rate { fps: 30, bitrate: AWAY_START_TARGET } }), "{actions:?}");
        assert!(actions.contains(&Action::SendCtl { number: 2, message: HelperMessage::Mode(AwayMode::Saver) }), "{actions:?}");
    }

    /// Reading 16: the page's `mode` sets the cap, the pictures and the target, says the mode in
    /// force and logs it `by` the page. The same mode again is only said. Before the code, and in a
    /// home session, `mode` is no message: dropped and counted.
    #[test]
    fn the_page_sets_the_mode_after_the_code() {
        let clock = Clock::new();
        let (mut session, _) = opened(&clock);
        let (actions, lines) = split(session.handle(mode(AwayMode::Normal), clock.at(2_000)));
        assert_eq!(
            actions,
            [
                Action::Mode { number: 1, mode: AwayMode::Normal },
                video(VideoOrder::Rate { fps: 60, bitrate: AWAY_START_TARGET }),
                ctl(HelperMessage::Mode(AwayMode::Normal)),
            ]
        );
        assert_eq!(lines, ["mode"]);
        assert_eq!(mode_lines(&session.handle(mode(AwayMode::Full), clock.at(2_100))), [("full".to_string(), "page".to_string())]);
        // The same again: said, nothing changed, nothing logged.
        let (actions, lines) = split(session.handle(mode(AwayMode::Full), clock.at(2_200)));
        assert_eq!((actions, lines), (vec![ctl(HelperMessage::Mode(AwayMode::Full))], vec![]));
        // In Full the target goes up to 85 % of 40 Mb/s.
        session.handle(tick(counted(5_000_000, 5_100_000)), clock.at(3_300));
        let actions = act(&mut session, Event::Estimate { number: 1, bps: 20_000_000 }, clock.at(4_400));
        assert_eq!(bitrates(&actions), [17_000_000]);
        // Back to Saver: the target is cut at once with the rate, to Saver's top.
        let actions = act(&mut session, mode(AwayMode::Saver), clock.at(4_500));
        assert_eq!(actions[1], video(VideoOrder::Rate { fps: 30, bitrate: 1_700_000 }));

        // Before the code.
        let mut session = waiting(&clock);
        assert_eq!(act(&mut session, mode(AwayMode::Normal), clock.at(500)), [Action::CtlUnread { number: 1 }]);
    }

    /// Reading 16: a home session has no cap and takes no mode: none is set at its start, its
    /// `mode` is dropped and counted, its bitrate is today's.
    #[test]
    fn a_home_session_has_no_cap_and_takes_no_mode() {
        let clock = Clock::new();
        // From the start to `ctl`: no mode.
        let mut session = new_session(&clock, Counts::default());
        let mut all = Vec::new();
        for (event, at) in [
            (Event::Start { sid: sid(1), t: NOON }, 0),
            (ready(1, WIDTH, HEIGHT), 50),
            (offer(1), 100),
            (Event::Published { number: 1, outcome: Ok(()) }, 150),
            (answer(1, NOON), 200),
            (Event::Connected { number: 1, profile: Profile::High }, 300),
            (ctl_open(1), 400),
        ] {
            all.extend(session.handle(event, clock.at(at)));
        }
        assert!(mode_lines(&all).is_empty(), "{all:?}");
        let (all, _) = split(all);
        assert!(!all.iter().any(|action| matches!(
            action,
            Action::Mode { .. } | Action::Video { order: VideoOrder::Rate { .. }, .. } | Action::SendCtl { message: HelperMessage::Mode(_), .. }
        )), "{all:?}");
        for mut session in [session, {
            let mut ticked = watched_with(&clock, bonded());
            ticked.handle(Event::Away { on: true }, clock.at(450));
            ticked
        }] {
            for each in [AwayMode::Saver, AwayMode::Normal, AwayMode::Full] {
                assert_eq!(act(&mut session, mode(each), clock.at(500)), [Action::CtlUnread { number: 1 }]);
            }
            // Today's bitrate: from 3 Mb/s up to 40.
            session.handle(tick(counted(5_000_000, 5_100_000)), clock.at(1_400));
            let actions = act(&mut session, Event::Estimate { number: 1, bps: 100_000_000 }, clock.at(2_500));
            assert_eq!(bitrates(&actions), [40_000_000]);
        }
    }

    /// The `data` messages among `actions`, in MB.
    fn figures(actions: &[Action]) -> Vec<f64> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::SendCtl { message: HelperMessage::Data { mb }, .. } => Some(*mb),
                _ => None,
            })
            .collect()
    }

    /// Reading 17: the figure is the bytes at the PC's sockets both ways, not the pictures alone,
    /// for the whole chain: the session's bytes before its code, and each session of the chain. It
    /// goes to the page each second, in MB (the wire gives it one decimal, `channel::text`).
    #[test]
    fn the_figure_counts_both_ways_at_the_socket_for_the_chain() {
        let clock = Clock::new();
        let (mut session, pass) = opened(&clock);
        // The first second: 1.25 MB at the sockets, of them 1 MB of pictures.
        let actions = act(&mut session, tick(counted(1_000_000, 1_250_000)), clock.at(1_200));
        assert_eq!(figures(&actions), [1.25]);
        assert_eq!(session.away.chain_bytes(), Some(1_250_000));
        // Each second after it the new bytes are added.
        let actions = act(&mut session, tick(counted(1_500_000, 2_040_000)), clock.at(2_200));
        assert_eq!(figures(&actions), [2.04]);
        assert_eq!(session.away.chain_bytes(), Some(2_040_000));
        // No new second, no new figure.
        assert_eq!(figures(&act(&mut session, tick(counted(1_600_000, 2_100_000)), clock.at(2_500))), Vec::<f64>::new());
        // The next session of the chain counts from its own zero, added to the chain's.
        silent(&mut session, 1, 30_000, &clock);
        away_linked(&mut session, 2, NOON + 31, 31_000, &clock);
        session.handle(ctl_open(2), clock.at(31_200));
        session.handle(Event::Path { number: 2, door: Door::Forwarded }, clock.at(31_250));
        let pass = PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters"));
        session.handle(Event::Phone { number: 2, message: pass }, clock.at(32_000));
        session.handle(ready(2, WIDTH, HEIGHT), clock.at(32_100));
        let actions = session.handle(tick(counted(400_000, 500_000)), clock.at(32_200));
        let said: Vec<_> = actions
            .iter()
            .filter_map(|action| match action {
                Action::SendCtl { number: 2, message: HelperMessage::Data { mb } } => Some(*mb),
                _ => None,
            })
            .collect();
        assert!(session.away.chain_bytes().is_some_and(|bytes| bytes >= 2_040_000 + 500_000), "{:?}", session.away.chain_bytes());
        assert_eq!(said.len(), 1, "{actions:?}");
        assert!(said[0] >= 2.5, "{said:?}");
    }

    /// Reading 17: a home session has no figure, nor an away session before its code.
    #[test]
    fn no_figure_at_home() {
        let clock = Clock::new();
        let mut session = watched(&clock);
        assert_eq!(figures(&act(&mut session, tick(counted(1_000_000, 1_250_000)), clock.at(1_400))), Vec::<f64>::new());
        assert_eq!(figures(&act(&mut session, tick(counted(2_000_000, 2_500_000)), clock.at(2_400))), Vec::<f64>::new());
        assert_eq!(session.away.chain_bytes(), None);
        // Ticked, but home.
        let mut session = watched_with(&clock, bonded());
        session.handle(Event::Away { on: true }, clock.at(450));
        assert_eq!(figures(&act(&mut session, tick(counted(1_000_000, 1_250_000)), clock.at(1_400))), Vec::<f64>::new());
        // Before the code.
        let mut session = waiting(&clock);
        assert_eq!(figures(&act(&mut session, tick(counted(0, 30_000)), clock.at(1_200))), Vec::<f64>::new());
        assert_eq!(session.away.chain_bytes(), None);
    }

    // ---- Stage 3, build step 2, Part I: the test commands and the log ----

    /// The line `away_session` at a chain's end: its last session, how long the chain ran, the path's
    /// kind, with control or not, its megabytes with one decimal, and why it ended. Once a chain, at
    /// its end; none for a session that never had its code, nor at home.
    #[test]
    fn the_away_session_line_at_a_chains_end() {
        let clock = Clock::new();
        let mut session = granted_away(waiting(&clock), &clock);
        session.handle(tick(counted(0, 2_500_000)), clock.at(2_200));
        let actions = session.handle(phone(PhoneMessage::Bye("closed".into())), clock.at(4_100));
        assert_eq!(
            fields_of(&actions, "away_session"),
            [vec![("session", 1.into()), ("s", 3.into()), ("kind", "direct".into()), ("ctl", true.into()), ("mb", 2.5.into()), ("why", "bye".into())]]
        );
        // Carried on by the pass and ended by its 90 s: one line, the last session's number.
        let (mut session, pass) = opened(&clock);
        silent(&mut session, 1, 30_000, &clock);
        away_linked(&mut session, 2, NOON + 31, 31_000, &clock);
        session.handle(ctl_open(2), clock.at(31_200));
        session.handle(Event::Path { number: 2, door: Door::Forwarded }, clock.at(31_250));
        let carried = session.handle(Event::Phone { number: 2, message: PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters")) }, clock.at(32_000));
        assert_eq!(fields_of(&carried, "away_session"), Vec::<Vec<(&str, Value)>>::new());
        silent(&mut session, 2, 40_000, &clock);
        let late = session.handle(tick(bytes(0)), clock.at(130_000));
        let lines = fields_of(&late, "away_session");
        assert_eq!(lines.len(), 1, "{late:?}");
        assert_eq!(lines[0][0], ("session", 2.into()));
        assert_eq!(lines[0][5], ("why", "late".into()));
        // No code, no chain, no line; nor at home.
        let mut session = waiting(&clock);
        let actions = session.handle(phone(PhoneMessage::Bye("closed".into())), clock.at(3_000));
        assert_eq!(fields_of(&actions, "away_session"), Vec::<Vec<(&str, Value)>>::new());
        let mut session = watched_with(&clock, bonded());
        session.handle(Event::Away { on: true }, clock.at(450));
        let actions = session.handle(phone(PhoneMessage::Bye("closed".into())), clock.at(3_000));
        assert_eq!(fields_of(&actions, "away_session"), Vec::<Vec<(&str, Value)>>::new());
    }

    /// `away end`: the end time is now. The switch goes off as at its end time, by `end_time`: an
    /// away session ends with `bye` `away_off`, the code goes, the file is written unticked. With
    /// the switch off it does nothing.
    #[cfg(feature = "dev")]
    #[test]
    fn away_end_unticks_as_the_end_time_does() {
        let clock = Clock::new();
        let (mut session, _) = opened(&clock);
        let actions = act(&mut session, Event::AwayEnd, clock.at(3_000));
        assert!(ends_with(&actions, 1, ByeReason::AwayOff), "{actions:?}");
        assert!(actions.contains(&Action::AwayOff(away::By::EndTime)) && actions.contains(&Action::ForgetCode) && written_off(&actions), "{actions:?}");
        assert!(!session.away_on());
        // Idle and ticked with no end time: the same, with nobody to end.
        let mut session = ticked(&clock);
        let actions = act(&mut session, Event::AwayEnd, clock.at(500));
        assert!(actions.contains(&Action::AwayOff(away::By::EndTime)) && written_off(&actions), "{actions:?}");
        assert!(!session.away_on());
        assert_eq!(act(&mut session, Event::AwayEnd, clock.at(600)), []);
    }

    /// `away end` does what the end time does, and no more: a home session ticked keeps its picture
    /// and its grant, as at the real end time, where the tray's untick would end the grant.
    #[cfg(feature = "dev")]
    #[test]
    fn away_end_keeps_a_home_grant_as_the_end_time_does() {
        let clock = Clock::new();
        let mut by_command = controlled(&clock);
        by_command.handle(Event::Away { on: true }, clock.at(1_200));
        let mut by_time = controlled(&clock);
        by_time.set_away(away::Record { on: true, until: NOON + 2, ..away::Record::default() });
        let command = act(&mut by_command, Event::AwayEnd, clock.at(2_000));
        let time = act(&mut by_time, tick(bytes(0)), clock.at(2_000));
        for (session, actions) in [(&by_command, &command), (&by_time, &time)] {
            assert!(actions.contains(&Action::AwayOff(away::By::EndTime)), "{actions:?}");
            assert!(!actions.iter().any(|action| matches!(action, Action::CloseLink { .. } | Action::Input { .. })), "{actions:?}");
            assert!(session.control_view().and_then(|view| view.since).is_some(), "{actions:?}");
            assert!(!session.away_on());
        }
    }

    /// `pass late`: the pass's 90 s are over. Given in an away session, the next session's pass is
    /// wrong as late, counted, and the keypad is asked for; the chain ended at its 90 s, as `late`.
    #[cfg(feature = "dev")]
    #[test]
    fn pass_late_then_the_next_session_needs_the_code() {
        let clock = Clock::new();
        let (mut session, pass) = opened(&clock);
        assert_eq!(act(&mut session, Event::PassLate, clock.at(5_000)), []);
        silent(&mut session, 1, 30_000, &clock);
        let ended = session.handle(tick(bytes(0)), clock.at(30_100));
        assert_eq!(fields_of(&ended, "away_session").first().map(|line| line[5].clone()), Some(("why", "late".into())), "{ended:?}");
        session.handle(Event::AwaySaved { ok: true }, clock.at(30_110));
        away_linked(&mut session, 2, NOON + 31, 31_000, &clock);
        session.handle(ctl_open(2), clock.at(31_200));
        session.handle(Event::Path { number: 2, door: Door::Forwarded }, clock.at(31_250));
        let tried = act(&mut session, Event::Phone { number: 2, message: PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters")) }, clock.at(32_000));
        assert!(matches!(tried[..], [Action::SaveAway(away::Record { row: 1, all: 1, .. })]), "{tried:?}");
        let answered = session.handle(Event::AwaySaved { ok: true }, clock.at(32_010));
        assert!(answered.contains(&Action::SendCtl { number: 2, message: HelperMessage::Code(Answer::Wrong(Tried::Pass(PassWhy::Late))) }), "{answered:?}");
        assert_eq!(fields_of(&answered, "pass"), [vec![("session", 2.into()), ("ok", false.into()), ("why", "late".into())]]);
        assert!(!starts_video(&answered) && !session.away.in_chain(2) && session.away.waits(2));
    }

    /// `still soon`: "Still there?" in 10 s and 5 s, so the helper ends a silent chain 20 s after its
    /// last touch, also for the rules made again from the file afterwards.
    #[cfg(feature = "dev")]
    #[test]
    fn still_soon_ends_a_silent_chain_in_20_s() {
        let clock = Clock::new();
        let mut session = ticked(&clock);
        assert_eq!(act(&mut session, Event::StillSoon, clock.at(0)), []);
        session.set_away(away::Record { on: true, ..away::Record::default() });
        away_linked(&mut session, 1, NOON, 0, &clock);
        session.handle(ctl_open(1), clock.at(200));
        session.handle(Event::Path { number: 1, door: Door::Forwarded }, clock.at(250));
        typed(&mut session, 1, CODE, Some(kept()), 1_000, &clock);
        session.handle(ready(1, WIDTH, HEIGHT), clock.at(1_100));
        assert!(!ends_with(&act(&mut session, tick(bytes(0)), clock.at(1_005 + 20_000 - 1)), 1, ByeReason::Idle));
        assert!(ends_with(&act(&mut session, tick(bytes(0)), clock.at(1_005 + 20_000)), 1, ByeReason::Idle));
    }

    /// Rule 14, build step 2's part in the session (Part I): every line of the step the session
    /// writes, in sessions that wait, take a wrong code and the right one, get a grant and its mark,
    /// count their megabytes, follow by a pass, try a wrong pass and end, then searched: no code, no
    /// pass, no address, no port; each line with the plan's fields only. The core's are app.rs's twin.
    #[test]
    fn no_line_of_this_step_holds_a_code_a_pass_an_address_or_a_port() {
        let clock = Clock::new();
        let mut lines: Vec<LogLine> = Vec::new();
        let mut passes: Vec<String> = Vec::new();
        let mut keep = |actions: Vec<Action>, passes: &mut Vec<String>| {
            for action in actions {
                match action {
                    Action::Log(line) => lines.push(line),
                    Action::SendCtl { message: HelperMessage::Pass(pass), .. } => passes.push(pass.text().to_string()),
                    _ => {}
                }
            }
        };
        let mut session = ticked(&clock);
        away_linked(&mut session, 1, NOON, 0, &clock);
        keep(session.handle(ctl_open(1), clock.at(200)), &mut passes);
        keep(session.handle(Event::Path { number: 1, door: Door::Forwarded }, clock.at(250)), &mut passes);
        // A wrong code, then the right one.
        keep(typed(&mut session, 1, "111111", Some(kept()), 1_000, &clock), &mut passes);
        keep(session.handle(Event::AwaySaved { ok: true }, clock.at(1_010)), &mut passes);
        keep(typed(&mut session, 1, CODE, Some(kept()), 3_100, &clock), &mut passes);
        keep(session.handle(Event::AwaySaved { ok: true }, clock.at(3_110)), &mut passes);
        keep(session.handle(ready(1, WIDTH, HEIGHT), clock.at(3_200)), &mut passes);
        // A grant and its mark; the megabytes; the mode from the page.
        keep(session.handle(ask(1), clock.at(4_000)), &mut passes);
        keep(session.handle(Event::AwaySaved { ok: true }, clock.at(4_010)), &mut passes);
        keep(session.handle(tick(counted(0, 1_250_000)), clock.at(4_300)), &mut passes);
        keep(session.handle(mode(AwayMode::Normal), clock.at(4_400)), &mut passes);
        // Silent; the next session by the pass, then a wrong pass in the one after.
        keep(silent(&mut session, 1, 30_000, &clock), &mut passes);
        let pass = passes.last().cloned().expect("a pass");
        away_linked(&mut session, 2, NOON + 31, 31_000, &clock);
        keep(session.handle(ctl_open(2), clock.at(31_200)), &mut passes);
        keep(session.handle(Event::Path { number: 2, door: Door::Forwarded }, clock.at(31_250)), &mut passes);
        keep(session.handle(Event::Phone { number: 2, message: PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters")) }, clock.at(32_000)), &mut passes);
        keep(silent(&mut session, 2, 40_000, &clock), &mut passes);
        away_linked(&mut session, 3, NOON + 41, 41_000, &clock);
        keep(session.handle(ctl_open(3), clock.at(41_200)), &mut passes);
        keep(session.handle(Event::Path { number: 3, door: Door::Forwarded }, clock.at(41_250)), &mut passes);
        keep(session.handle(Event::Phone { number: 3, message: PhoneMessage::Pass(SentPass::read(&pass).expect("22 letters")) }, clock.at(42_000)), &mut passes);
        keep(session.handle(Event::AwaySaved { ok: true }, clock.at(42_010)), &mut passes);
        // The lock owed, read locked.
        keep(session.handle(Event::LockAgainRead { why: "void", asked: true, locked: true, nobody: false }, clock.at(45_000)), &mut passes);
        let wanted: [(&str, &[&str]); 7] = [
            ("code_ask", &["session"]),
            ("away_code", &["session", "ok", "row", "all", "saved"]),
            ("pass", &["session", "ok", "why"]),
            ("away_session", &["session", "s", "kind", "ctl", "mb", "why"]),
            ("lock_owed", &["session", "grant", "saved", "end_lock"]),
            ("lock_again", &["why", "asked", "locked"]),
            ("mode", &["session", "m", "by"]),
        ];
        for (event, names) in wanted {
            let made: Vec<&LogLine> = lines.iter().filter(|line| line.event == event).collect();
            assert!(!made.is_empty(), "no {event} line in {lines:?}");
            for line in made {
                assert!(line.fields.iter().all(|(name, _)| names.contains(name)), "{line:?}");
            }
        }
        assert!(passes.len() >= 2, "{passes:?}");
        // Every line these sessions wrote, searched.
        for line in &lines {
            let text = crate::json::object(&line.fields);
            assert_eq!(crate::log::scrub(&text), text, "{line:?}");
            let made_up = [CODE.to_string(), "111111".into(), Ipv4Addr::LOCALHOST.to_string(), format!("{:016x}", 1), OFFER.into()];
            for held in made_up.iter().chain(&passes) {
                assert!(!text.contains(held.as_str()), "{held} in {text}");
            }
        }
    }
}
