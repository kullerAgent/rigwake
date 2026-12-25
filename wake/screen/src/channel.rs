//! The data channels' messages: the `ctl` texts the helper sends and the ones the page
//! sends it, and the `fast` packet. Pure.

use std::fmt;

use serde_json::Value;

use crate::away::{Answer, Pass, SentCode, SentPass};
use crate::base64;
use crate::bond::Say;
use crate::cursor::Shape;
use crate::input::gate::Can;
use crate::json;
use crate::link::policy::AwayMode;

/// The `fast` packet for the pointer. It is made in `cursor.rs`, next to the tracker that
/// decides when one is due.
pub use crate::cursor::pointer_packet;

/// What the PC is showing, as `state` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Showing {
    /// The picture.
    Live,
    /// The PC is locked: Windows said so.
    Locked,
    /// Windows refuses capture: an admin prompt, or the sign-in screen.
    Secure,
    /// There is no picture to capture: the capture was lost, or the monitor is off.
    NoSignal,
    /// A link under the QR key: it carries the bond and never a picture.
    Unbonded,
    /// Stage 3: an away session waits for its code. Nothing of the PC is shown or told.
    Code,
}

impl Showing {
    /// The word `state` carries.
    pub fn word(self) -> &'static str {
        match self {
            Showing::Live => "live",
            Showing::Locked => "locked",
            Showing::Secure => "secure",
            Showing::NoSignal => "nosignal",
            Showing::Unbonded => "unbonded",
            Showing::Code => "code",
        }
    }
}

/// One of Windows' own screens, on the secure desktop, for the page's label on the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// A permission prompt.
    Prompt,
    /// The lock screen.
    Lock,
    /// The sign-in screen: nobody is signed in.
    Signin,
}

impl Screen {
    /// The word `d` carries.
    pub fn word(self) -> &'static str {
        match self {
            Screen::Prompt => "prompt",
            Screen::Lock => "lock",
            Screen::Signin => "signin",
        }
    }
}

/// Why the helper ends a session on purpose, as its `bye` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByeReason {
    /// Stop watching, in the tray.
    Stopped,
    /// The helper is closing.
    Quit,
    /// A newer `start` was accepted.
    Replaced,
    /// The pairing was replaced or removed.
    Unpaired,
    /// 60 s after the page's `pause` with no `resume`.
    Hidden,
    /// The encoder couldn't be set up, or failed and couldn't be restarted.
    Error,
    /// The pairing died before its bond was made: its window, its tries or its starts ran out,
    /// or the code didn't match.
    Expired,
    /// Stage 3: the switch Allow away from home was unticked.
    AwayOff,
    /// Stage 3: no right code in 2 minutes, or nobody answered "Still there?".
    Idle,
}

impl ByeReason {
    /// The word `bye` carries.
    pub fn word(self) -> &'static str {
        match self {
            ByeReason::Stopped => "stopped",
            ByeReason::Quit => "quit",
            ByeReason::Replaced => "replaced",
            ByeReason::Unpaired => "unpaired",
            ByeReason::Hidden => "hidden",
            ByeReason::Error => "error",
            ByeReason::Expired => "expired",
            ByeReason::AwayOff => "away_off",
            ByeReason::Idle => "idle",
        }
    }
}

/// Where the picture comes from, as `hello` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Src {
    Desktop,
    Pattern,
}

impl Src {
    /// The word `hello` carries.
    pub fn word(self) -> &'static str {
        match self {
            Src::Desktop => "desktop",
            Src::Pattern => "pattern",
        }
    }
}

/// The control protocol's version, as `hello`'s `ctl` says it. Only a build that can do control
/// sends the field at all.
pub const CTL_VERSION: u32 = 1;

/// Stage 3, reading 9: `hello`'s `away`, last, in every build. It says only "this helper reads a
/// form 2 start".
pub const AWAY_VERSION: u32 = 1;

/// Unlock from the phone, rule 8: `hello`'s `lock`, last, only from a build that can do control. It
/// says only "this helper reads `lock_open`".
pub const LOCK_VERSION: u32 = 1;

/// The path a session's link went by, as the page is told it (stage 3, reading 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Path {
    /// By the home socket.
    Home,
    /// By the forwarded socket, from a knocked address.
    Direct,
}

impl Path {
    pub fn word(self) -> &'static str {
        match self {
            Path::Home => "home",
            Path::Direct => "direct",
        }
    }
}

/// Why an ask for control is refused, as `ctl_no` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CtlNo {
    /// The helper was started as administrator.
    Elevated,
    /// No phone is bonded for control.
    NotBonded,
    /// Allow control is unticked.
    Off,
    /// The PC is locked, or Windows' session is away.
    Locked,
    /// The PC isn't showing the desktop, or the page is paused.
    State,
    /// An ask is setting up or cleaning up, or control is on already.
    Busy,
    /// Over five asks in a minute.
    TooMany,
    /// The self-check failed: the PC's scale can't be trusted.
    Dpi,
    /// The stop hotkey couldn't be registered.
    NoHotkey,
    /// On the lock screen or the sign-in screen: the stop keys were never heard on the secure
    /// desktop yet. One press at the PC while it shows opens it.
    StopFirst,
    /// On the lock screen or the sign-in screen: the stop keys can't be set there.
    NoStop,
    /// Anything else: the input channel couldn't be added, or setting up took too long.
    Error,
}

impl CtlNo {
    pub const ALL: [CtlNo; 12] = [
        CtlNo::Elevated,
        CtlNo::NotBonded,
        CtlNo::Off,
        CtlNo::Locked,
        CtlNo::State,
        CtlNo::Busy,
        CtlNo::TooMany,
        CtlNo::Dpi,
        CtlNo::NoHotkey,
        CtlNo::StopFirst,
        CtlNo::NoStop,
        CtlNo::Error,
    ];

    /// The word `ctl_no` carries.
    pub fn word(self) -> &'static str {
        match self {
            CtlNo::Elevated => "elevated",
            CtlNo::NotBonded => "not_bonded",
            CtlNo::Off => "off",
            CtlNo::Locked => "locked",
            CtlNo::State => "state",
            CtlNo::Busy => "busy",
            CtlNo::TooMany => "too_many",
            CtlNo::Dpi => "dpi",
            CtlNo::NoHotkey => "no_hotkey",
            // The same two words as a suspended grant's, written once.
            CtlNo::StopFirst => OffReason::StopFirst.word(),
            CtlNo::NoStop => OffReason::NoStop.word(),
            CtlNo::Error => "error",
        }
    }
}

/// How a `lock_open` ended, as the helper's answer says it. The first two come with `ok` true: the
/// key after which the lock picture opened. Every other word comes with `ok` false.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LockWord {
    Ctrl,
    Space,
    /// The helper was started as administrator.
    Elevated,
    /// No phone is bonded, or this session isn't under the bond.
    NotBonded,
    /// Allow control is unticked.
    Off,
    /// Control is on or being set up, or a try is under way.
    Busy,
    /// The PC isn't showing the lock picture, or it stopped showing it during the try.
    State,
    /// The secure desktop's two, as `CtlNo`'s: no try says them yet.
    StopFirst,
    NoStop,
    /// Under 2 s after the last one, or over five in a minute.
    TooMany,
    /// Neither key opened it.
    None,
    /// The key couldn't be sent.
    Error,
}

impl LockWord {
    pub const ALL: [LockWord; 12] = [
        LockWord::Ctrl,
        LockWord::Space,
        LockWord::Elevated,
        LockWord::NotBonded,
        LockWord::Off,
        LockWord::Busy,
        LockWord::State,
        LockWord::StopFirst,
        LockWord::NoStop,
        LockWord::TooMany,
        LockWord::None,
        LockWord::Error,
    ];

    /// The word the answer carries. Those that `ctl_no` has too are written once, there.
    pub fn word(self) -> &'static str {
        match self {
            LockWord::Ctrl => "ctrl",
            LockWord::Space => "space",
            LockWord::Elevated => CtlNo::Elevated.word(),
            LockWord::NotBonded => CtlNo::NotBonded.word(),
            LockWord::Off => CtlNo::Off.word(),
            LockWord::Busy => CtlNo::Busy.word(),
            LockWord::State => CtlNo::State.word(),
            LockWord::StopFirst => CtlNo::StopFirst.word(),
            LockWord::NoStop => CtlNo::NoStop.word(),
            LockWord::TooMany => CtlNo::TooMany.word(),
            LockWord::None => "none",
            LockWord::Error => CtlNo::Error.word(),
        }
    }
}

/// Why control is on, as `control` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OnReason {
    /// The grant just started.
    Granted,
    /// Back after an admin prompt or no signal, or after a size change, on a new epoch.
    Back,
}

impl OnReason {
    /// The word `control` carries.
    pub fn word(self) -> &'static str {
        match self {
            OnReason::Granted => "granted",
            OnReason::Back => "back",
        }
    }
}

/// Why control is off, as `control` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OffReason {
    /// An admin prompt or the sign-in screen: control comes back by itself.
    Secure,
    /// No picture: control comes back by itself.
    NoSignal,
    /// The page's `ctl_end`.
    Ended,
    /// The page's `pause`: the grant is held until `resume`.
    Paused,
    /// The PC locked, or Windows' session went away.
    Locked,
    /// The page's `lock_pc`.
    LockPc,
    /// The stop hotkey at the PC.
    Hotkey,
    /// Stop control in the tray.
    Tray,
    /// Allow control unticked.
    AllowOff,
    /// The self-check failed on a size change.
    Dpi,
    /// Too many bad input packets.
    Protocol,
    /// Anything else, the end of the epochs too.
    Error,
    /// On the secure desktop, where the stop keys were never heard yet: the grant is held until the
    /// desktop changes. A press there opens it for the next ask, and ends this grant as a stop does.
    StopFirst,
    /// The stop keys can't be set on the desktop that shows: the grant is held until it changes.
    NoStop,
    /// Development only, `pause old`: the page's `pause` answered as helper 0.2.0 does. The grant
    /// ends, and the page hears `paused` with keep false. Not in `ALL`.
    #[cfg(feature = "dev")]
    PausedOld,
    /// The split build: no face has reported the red icon on the normal desktop, so the grant is
    /// held until one does. Keep true. Not in `ALL`.
    #[cfg(any(feature = "dev", feature = "inject"))]
    Face,
    /// The split build: the third end of a face inside a minute ended the grant. The page hears
    /// `face` with keep false. Not in `ALL`.
    #[cfg(any(feature = "dev", feature = "inject"))]
    FaceGone,
}

impl OffReason {
    pub const ALL: [OffReason; 14] = [
        OffReason::Secure,
        OffReason::NoSignal,
        OffReason::Ended,
        OffReason::Paused,
        OffReason::Locked,
        OffReason::LockPc,
        OffReason::Hotkey,
        OffReason::Tray,
        OffReason::AllowOff,
        OffReason::Dpi,
        OffReason::Protocol,
        OffReason::Error,
        OffReason::StopFirst,
        OffReason::NoStop,
    ];

    /// The word `control` carries.
    pub fn word(self) -> &'static str {
        match self {
            OffReason::Secure => "secure",
            OffReason::NoSignal => "nosignal",
            OffReason::Ended => "ended",
            OffReason::Paused => "paused",
            OffReason::Locked => "locked",
            OffReason::LockPc => "lock_pc",
            OffReason::Hotkey => "hotkey",
            OffReason::Tray => "tray",
            OffReason::AllowOff => "allow_off",
            OffReason::Dpi => "dpi",
            OffReason::Protocol => "protocol",
            OffReason::Error => "error",
            OffReason::StopFirst => "stop_first",
            OffReason::NoStop => "nostop",
            #[cfg(feature = "dev")]
            OffReason::PausedOld => "paused",
            #[cfg(any(feature = "dev", feature = "inject"))]
            OffReason::Face | OffReason::FaceGone => "face",
        }
    }

    /// Whether the grant is kept: only a suspension keeps it, and control comes back by itself.
    /// `paused` is one since full access, build step 1: the grant is held while the phone's app is
    /// away, and comes back at its `resume`. So is `face` in the split build, while no face shows, and
    /// so are the stop keys' two, until the desktop changes.
    pub fn keep(self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        if self == OffReason::Face {
            return true;
        }
        matches!(self, OffReason::Secure | OffReason::NoSignal | OffReason::Paused | OffReason::StopFirst | OffReason::NoStop)
    }
}

/// Control on or off, as `control` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlNow {
    /// On, for grant `g`, on epoch `e`.
    On { g: u64, e: u16, r: OnReason },
    /// Off, for grant `g`.
    Off { g: u64, r: OffReason },
}

/// The words of a `can` or a `want` list, in the design's order.
pub fn can_words(can: Can) -> Value {
    let words: Vec<&str> =
        [(can.ptr, "ptr"), (can.key, "key"), (can.txt, "txt")].into_iter().filter(|(on, _)| *on).map(|(_, word)| word).collect();
    words.into()
}

/// A message the helper sends on `ctl`.
#[derive(Debug, Clone, PartialEq)]
pub enum HelperMessage {
    /// Sent first, and again when the picture's size becomes known or changes. `v` is
    /// always 1. A size of 0 x 0: no monitor yet.
    Hello { w: u32, h: u32, fps: u32, src: Src, hdr: bool, ver: &'static str },
    /// The same hello from a build that can do control: `ctl` before `away`, and `lock` last.
    HelloCtl { w: u32, h: u32, fps: u32, src: Src, hdr: bool, ver: &'static str },
    /// Whether a phone is bonded and Allow control is ticked. Right after hello, and whenever
    /// either changes.
    CtlState { bonded: bool, allow: bool },
    /// The answer to ask `a`: grant `g`, what it allows, and the PC's double-click time in ms
    /// when the sink can say.
    Grant { a: u16, g: u64, can: Can, dbl: Option<u32> },
    /// Ask `a` refused, and why.
    CtlNo { a: u16, r: CtlNo },
    /// Control on or off.
    Control(ControlNow),
    /// What the PC is showing.
    State(Showing),
    /// `state` `live` with `d`: the picture shows one of Windows' own screens. No other state says
    /// `d`, and a page that doesn't know it reads `live`.
    LiveOn(Screen),
    /// A new pointer shape, with its hot spot.
    Shape(Shape),
    /// Once a second. `mbps`: the video sent in that second; `est`: the estimate, in bits
    /// per second; `enc_ms`: the second's mean encode time; `fps`: the frames sent.
    Stats { mbps: f64, est: u64, enc_ms: f64, fps: u32 },
    /// The answer to `ping`. `t1`: ms since the helper's time base, which stamps the frames too.
    Pong { id: u64, t1: f64 },
    /// Ending on purpose.
    Bye(ByeReason),
    /// One of the bond's: `bond_nonce`, `bond_show`, `bond_key` or `bond_no`.
    Bond(Say),
    /// `lock_pc` with `ok` false: the core's own read 2 s after Lock PC says the PC did not lock.
    /// The only `lock_pc` the helper sends.
    NotLocked,
    /// The one answer to `lock_open`: whether the lock picture opened, and the key or why not.
    LockOpen { ok: bool, r: LockWord },
    /// The end-lock tick, for the page's note: whether the PC locks by itself after away control.
    EndLock { on: bool },
    /// `path`: the way the link went, after `hello`, and again only if a home session turns away.
    Path(Path),
    /// Stage 3: the answer to a code or a pass, `code` with `ok`. Wrong says nothing else.
    Code(Answer),
    /// Stage 3: the pass, after a right code or a good pass. Its text is wiped once sent, and it is
    /// in no Debug text.
    Pass(Pass),
    /// Stage 3, step 2, Part H (reading 16): the away mode in force, after the code and after each
    /// `mode` of the page. A home session hears none.
    Mode(AwayMode),
    /// Reading 17: the away chain's bytes at the PC's sockets both ways so far, in MB, each second.
    Data { mb: f64 },
}

/// `number` with this many decimals, as JSON. NaN and infinity, which JSON has no word
/// for, go out as 0.
fn rounded(number: f64, decimals: i32) -> Value {
    let scale = 10f64.powi(decimals);
    let number = (number * scale).round() / scale;
    Value::from(if number.is_finite() { number } else { 0.0 })
}

/// The JSON text of a helper message, its fields in the order the spec lists them.
pub fn text(message: &HelperMessage) -> String {
    match message {
        HelperMessage::Hello { w, h, fps, src, hdr, ver } => json::object(&[
            ("y", "hello".into()),
            ("v", 1.into()),
            ("w", (*w).into()),
            ("h", (*h).into()),
            ("fps", (*fps).into()),
            ("src", src.word().into()),
            ("hdr", (*hdr).into()),
            ("ver", (*ver).into()),
            ("away", AWAY_VERSION.into()),
        ]),
        HelperMessage::HelloCtl { w, h, fps, src, hdr, ver } => json::object(&[
            ("y", "hello".into()),
            ("v", 1.into()),
            ("w", (*w).into()),
            ("h", (*h).into()),
            ("fps", (*fps).into()),
            ("src", src.word().into()),
            ("hdr", (*hdr).into()),
            ("ver", (*ver).into()),
            ("ctl", CTL_VERSION.into()),
            ("away", AWAY_VERSION.into()),
            ("lock", LOCK_VERSION.into()),
        ]),
        HelperMessage::CtlState { bonded, allow } => {
            json::object(&[("y", "ctl_state".into()), ("bonded", (*bonded).into()), ("allow", (*allow).into())])
        }
        HelperMessage::Grant { a, g, can, dbl } => {
            let mut fields = vec![("y", "grant".into()), ("a", (*a).into()), ("g", (*g).into()), ("can", can_words(*can))];
            if let Some(dbl) = dbl {
                fields.push(("dbl", (*dbl).into()));
            }
            json::object(&fields)
        }
        HelperMessage::CtlNo { a, r } => json::object(&[("y", "ctl_no".into()), ("a", (*a).into()), ("r", r.word().into())]),
        HelperMessage::Control(ControlNow::On { g, e, r }) => json::object(&[
            ("y", "control".into()),
            ("on", true.into()),
            ("g", (*g).into()),
            ("e", (*e).into()),
            ("r", r.word().into()),
            ("keep", true.into()),
        ]),
        HelperMessage::Control(ControlNow::Off { g, r }) => json::object(&[
            ("y", "control".into()),
            ("on", false.into()),
            ("g", (*g).into()),
            ("r", r.word().into()),
            ("keep", r.keep().into()),
        ]),
        HelperMessage::State(showing) => json::object(&[("y", "state".into()), ("s", showing.word().into())]),
        HelperMessage::LiveOn(screen) => {
            json::object(&[("y", "state".into()), ("s", Showing::Live.word().into()), ("d", screen.word().into())])
        }
        HelperMessage::Shape(shape) => json::object(&[
            ("y", "shape".into()),
            ("id", shape.id.into()),
            ("w", shape.rgba.width.into()),
            ("h", shape.rgba.height.into()),
            ("hx", shape.hot_x.into()),
            ("hy", shape.hot_y.into()),
            // Standard base64 with padding: the page reads it with `atob`.
            ("rgba", base64::encode_std(&shape.rgba.pixels).into()),
        ]),
        HelperMessage::Stats { mbps, est, enc_ms, fps } => json::object(&[
            ("y", "stats".into()),
            ("mbps", rounded(*mbps, 1)),
            ("est", (*est).into()),
            ("enc_ms", rounded(*enc_ms, 2)),
            ("fps", (*fps).into()),
        ]),
        HelperMessage::Pong { id, t1 } => {
            json::object(&[("y", "pong".into()), ("id", (*id).into()), ("t1", rounded(*t1, 2))])
        }
        HelperMessage::Bye(reason) => json::object(&[("y", "bye".into()), ("r", reason.word().into())]),
        HelperMessage::Bond(say) => say.text(),
        HelperMessage::NotLocked => json::object(&[("y", "lock_pc".into()), ("ok", false.into())]),
        HelperMessage::LockOpen { ok, r } => json::object(&[("y", "lock_open".into()), ("ok", (*ok).into()), ("r", r.word().into())]),
        HelperMessage::EndLock { on } => json::object(&[("y", "end_lock".into()), ("on", (*on).into())]),
        HelperMessage::Path(path) => json::object(&[("y", "path".into()), ("k", path.word().into())]),
        HelperMessage::Code(answer) => answer.message(),
        HelperMessage::Pass(pass) => pass.message(),
        HelperMessage::Mode(mode) => json::object(&[("y", "mode".into()), ("m", mode.word().into())]),
        HelperMessage::Data { mb } => json::object(&[("y", "data".into()), ("mb", rounded(*mb, 1))]),
    }
}

/// A value of the page's bond messages, `c` or `nP`, as the message holds it. `bond::read32`
/// reads it; Debug shows nothing of it, so no log line or panic text can hold it.
#[derive(Clone, PartialEq, Eq)]
pub struct Unshown(pub String);

impl Unshown {
    pub fn text(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Unshown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Unshown").finish_non_exhaustive()
    }
}

/// A message the page sends on `ctl`.
#[derive(Debug, Clone, PartialEq)]
pub enum PhoneMessage {
    /// A clock exchange: `t0` is the page's clock, in ms.
    Ping { id: u64, t0: f64 },
    /// The page went to the background.
    Pause,
    /// The page came back.
    Resume,
    /// The page ends the session; the reason is one plain word ("closed").
    Bye(String),
    /// The page asks for control: ask number `a`, 1 to 65535, and what it wants.
    CtlAsk { a: u16, want: Can },
    /// The page ends control, or gives up an ask that is setting up.
    CtlEnd,
    /// The page asks the PC to lock. Taken only while control is on.
    LockPc,
    /// The page asks for the lock picture to be opened, so the PIN box shows. It names no key.
    LockOpen,
    /// The bond's first step: the page's commitment `c`.
    BondAsk { c: Unshown },
    /// The page's random number nP, after `bond_nonce`.
    BondOpen { n: Unshown },
    /// The page stored the bond: **Yes, finish** was tapped.
    BondKept,
    /// The page gave up the bond: Cancel on its card.
    BondEnd,
    /// Stage 3: the away code typed on the page's keypad, six digits. Read only before the code.
    Code(SentCode),
    /// Stage 3: the pass given back, in place of the code, in a session that follows by itself.
    Pass(SentPass),
    /// Stage 3, step 2, Part G (reading 15): a real touch on the page, one in 5 s at most. It feeds
    /// an away chain's "Still there?" clock; nothing else reads it.
    Touch,
    /// Part H (reading 16): the mode the page asks for. Read only in an away session after its code.
    Mode(AwayMode),
}

impl PhoneMessage {
    /// Whether this is one of control's messages, the bond's included, which only a build that
    /// can do control reads.
    pub fn is_control(&self) -> bool {
        matches!(
            self,
            PhoneMessage::CtlAsk { .. }
                | PhoneMessage::CtlEnd
                | PhoneMessage::LockPc
                | PhoneMessage::LockOpen
                | PhoneMessage::BondAsk { .. }
                | PhoneMessage::BondOpen { .. }
                | PhoneMessage::BondKept
                | PhoneMessage::BondEnd
        )
    }
}

/// The `want` list: one to three of "ptr", "key" and "txt", each at most once, in any order.
fn want(value: &Value) -> Option<Can> {
    let words = value.as_array()?;
    if words.is_empty() || words.len() > 3 {
        return None;
    }
    let mut can = Can { ptr: false, key: false, txt: false };
    for word in words {
        let slot = match word.as_str()? {
            "ptr" => &mut can.ptr,
            "key" => &mut can.key,
            "txt" => &mut can.txt,
            _ => return None,
        };
        if *slot {
            return None;
        }
        *slot = true;
    }
    Some(can)
}

/// The longest text the page's messages need, with room to spare. Anything longer isn't read.
const PHONE_MOST: usize = 1024;
/// The longest reason a `bye` from the page may give.
const REASON_MOST: usize = 32;

/// True for a reason that is one plain word: lowercase letters, digits, `_` and `-`. So
/// whatever the page says, the session can write it to the log.
fn plain_word(text: &str) -> bool {
    (1..=REASON_MOST).contains(&text.len())
        && text.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-')
}

/// Reads a message from the page. It must have exactly its fields, of the right kinds;
/// anything else is None, and the caller counts it without writing it anywhere.
pub fn parse_phone(text: &str) -> Option<PhoneMessage> {
    if text.len() > PHONE_MOST {
        return None;
    }
    // `y` says which fields the message has; `json::exact` then wants exactly those.
    let y = serde_json::from_str::<Value>(text).ok()?.get("y")?.as_str()?.to_string();
    match y.as_str() {
        "ping" => {
            let fields = json::exact(text, &["y", "id", "t0"])?;
            Some(PhoneMessage::Ping { id: fields["id"].as_u64()?, t0: fields["t0"].as_f64()? })
        }
        "pause" => json::exact(text, &["y"]).map(|_| PhoneMessage::Pause),
        "resume" => json::exact(text, &["y"]).map(|_| PhoneMessage::Resume),
        "bye" => {
            let fields = json::exact(text, &["y", "r"])?;
            let reason = fields["r"].as_str()?;
            plain_word(reason).then(|| PhoneMessage::Bye(reason.to_string()))
        }
        "ctl_ask" => {
            let fields = json::exact(text, &["y", "a", "want"])?;
            let a = u16::try_from(fields["a"].as_u64()?).ok().filter(|a| *a >= 1)?;
            Some(PhoneMessage::CtlAsk { a, want: want(&fields["want"])? })
        }
        "ctl_end" => json::exact(text, &["y"]).map(|_| PhoneMessage::CtlEnd),
        "lock_pc" => json::exact(text, &["y"]).map(|_| PhoneMessage::LockPc),
        "lock_open" => json::exact(text, &["y"]).map(|_| PhoneMessage::LockOpen),
        // Any text: the bond reads it as 32 bytes, or refuses it with `bad`.
        "bond_ask" => {
            let fields = json::exact(text, &["y", "c"])?;
            Some(PhoneMessage::BondAsk { c: Unshown(fields["c"].as_str()?.to_string()) })
        }
        "bond_open" => {
            let fields = json::exact(text, &["y", "n"])?;
            Some(PhoneMessage::BondOpen { n: Unshown(fields["n"].as_str()?.to_string()) })
        }
        "bond_kept" => json::exact(text, &["y"]).map(|_| PhoneMessage::BondKept),
        "bond_end" => json::exact(text, &["y"]).map(|_| PhoneMessage::BondEnd),
        // Stage 3: six digits as a text, and 22 of base64url's letters, nothing else.
        "code" => {
            let fields = json::exact(text, &["y", "c"])?;
            SentCode::read(fields["c"].as_str()?).map(PhoneMessage::Code)
        }
        "pass" => {
            let fields = json::exact(text, &["y", "p"])?;
            SentPass::read(fields["p"].as_str()?).map(PhoneMessage::Pass)
        }
        "touch" => json::exact(text, &["y"]).map(|_| PhoneMessage::Touch),
        // One of the three words, nothing else.
        "mode" => {
            let fields = json::exact(text, &["y", "m"])?;
            AwayMode::read(fields["m"].as_str()?).map(PhoneMessage::Mode)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bond::{BondNo, Made, Secret, channel_name};
    use crate::cursor::{self, MAX_TEXT, Rgba, ShapeInfo, ShapeKind};

    #[test]
    fn hello_state_stats_pong_bye_texts() {
        let hello = HelperMessage::Hello { w: 1280, h: 720, fps: 60, src: Src::Desktop, hdr: false, ver: "0.1.0" };
        assert_eq!(
            text(&hello),
            r#"{"y":"hello","v":1,"w":1280,"h":720,"fps":60,"src":"desktop","hdr":false,"ver":"0.1.0","away":1}"#
        );
        // No monitor yet: the size is 0 x 0 (a later hello brings it).
        let hello = HelperMessage::Hello { w: 0, h: 0, fps: 60, src: Src::Pattern, hdr: true, ver: "0.2.0" };
        assert_eq!(
            text(&hello),
            r#"{"y":"hello","v":1,"w":0,"h":0,"fps":60,"src":"pattern","hdr":true,"ver":"0.2.0","away":1}"#
        );

        for (showing, word) in [
            (Showing::Live, "live"),
            (Showing::Locked, "locked"),
            (Showing::Secure, "secure"),
            (Showing::NoSignal, "nosignal"),
        ] {
            assert_eq!(text(&HelperMessage::State(showing)), format!(r#"{{"y":"state","s":"{word}"}}"#));
        }
        // Full access, build step 3: one of Windows' own screens shows. `d` rides on `live` only.
        for (screen, word) in [(Screen::Prompt, "prompt"), (Screen::Lock, "lock"), (Screen::Signin, "signin")] {
            assert_eq!(text(&HelperMessage::LiveOn(screen)), format!(r#"{{"y":"state","s":"live","d":"{word}"}}"#));
        }

        // mbps with one decimal, enc_ms with two.
        let stats = HelperMessage::Stats { mbps: 23.456, est: 24_000_000, enc_ms: 3.14159, fps: 60 };
        assert_eq!(text(&stats), r#"{"y":"stats","mbps":23.5,"est":24000000,"enc_ms":3.14,"fps":60}"#);
        let stats = HelperMessage::Stats { mbps: 0.04, est: 0, enc_ms: 0.0, fps: 0 };
        assert_eq!(text(&stats), r#"{"y":"stats","mbps":0.0,"est":0,"enc_ms":0.0,"fps":0}"#);
        // A number JSON can't hold is sent as 0, never as null.
        let stats = HelperMessage::Stats { mbps: f64::NAN, est: 1, enc_ms: f64::INFINITY, fps: 1 };
        assert_eq!(text(&stats), r#"{"y":"stats","mbps":0.0,"est":1,"enc_ms":0.0,"fps":1}"#);

        // t1 in ms with two decimals.
        assert_eq!(text(&HelperMessage::Pong { id: 7, t1: 1234.5678 }), r#"{"y":"pong","id":7,"t1":1234.57}"#);
        let pong = HelperMessage::Pong { id: u64::MAX, t1: 0.0 };
        assert_eq!(text(&pong), format!(r#"{{"y":"pong","id":{},"t1":0.0}}"#, u64::MAX));

        for (reason, word) in [
            (ByeReason::Stopped, "stopped"),
            (ByeReason::Quit, "quit"),
            (ByeReason::Replaced, "replaced"),
            (ByeReason::Unpaired, "unpaired"),
            (ByeReason::Hidden, "hidden"),
            (ByeReason::Error, "error"),
            // Stage 3, build step 2, Part E: the switch unticked, and no right code in 2 minutes.
            (ByeReason::AwayOff, "away_off"),
            (ByeReason::Idle, "idle"),
        ] {
            assert_eq!(text(&HelperMessage::Bye(reason)), format!(r#"{{"y":"bye","r":"{word}"}}"#));
        }
    }

    // ---- Stage 3, build step 2, Part E: the away session's messages ----

    /// A made-up pass of 22 letters.
    const PASS: &str = "AbCdEfGhIjKlMnOpQrSt-_";

    #[test]
    fn the_wrong_answer_has_exactly_two_fields() {
        use crate::away::{Answer, Last, PassWhy, Tried};
        // A wrong code and every wrong pass read the same: nothing of what was tried, nothing left.
        for tried in [Tried::Code, Tried::Pass(PassWhy::None), Tried::Pass(PassWhy::Late), Tried::Pass(PassWhy::Wrong)] {
            assert_eq!(text(&HelperMessage::Code(Answer::Wrong(tried))), r#"{"y":"code","ok":false}"#);
        }
        // The right one: the wrong ones since the last right one, and the last away session.
        let right = Answer::Right { wrong: 3, last: Last { at: 1_766_000_000, s: 754, ctl: true } };
        assert_eq!(
            text(&HelperMessage::Code(right)),
            r#"{"y":"code","ok":true,"wrong":3,"at":1766000000,"s":754,"ctl":true}"#
        );
        assert_eq!(
            text(&HelperMessage::Code(Answer::Right { wrong: 0, last: Last::default() })),
            r#"{"y":"code","ok":true,"wrong":0,"at":0,"s":0,"ctl":false}"#
        );
        // The code is asked by `state`; the pass goes as its own message.
        assert_eq!(Showing::Code.word(), "code");
        assert_eq!(text(&HelperMessage::State(Showing::Code)), r#"{"y":"state","s":"code"}"#);
        let pass = crate::away::Pass::of(&[7; crate::away::PASS_BYTES]);
        assert_eq!(text(&HelperMessage::Pass(pass.clone())), format!(r#"{{"y":"pass","p":"{}"}}"#, pass.text()));
        // Neither the code nor the pass is in a message's debug text.
        let sent = crate::away::SentCode::read("482913").expect("six digits");
        assert!(!format!("{:?}", PhoneMessage::Code(sent)).contains("482913"));
        assert!(!format!("{:?}", HelperMessage::Pass(pass.clone())).contains(pass.text()));
    }

    #[test]
    fn new_messages_need_exact_fields() {
        use crate::away::{SentCode, SentPass};
        let code = |c: &str| PhoneMessage::Code(SentCode::read(c).expect("six digits"));
        let pass = |p: &str| PhoneMessage::Pass(SentPass::read(p).expect("22 letters"));
        assert_eq!(parse_phone(r#"{"y":"code","c":"482913"}"#), Some(code("482913")));
        assert_eq!(parse_phone(r#"{"y":"code","c":"000000"}"#), Some(code("000000")));
        assert_eq!(parse_phone(&format!(r#"{{"y":"pass","p":"{PASS}"}}"#)), Some(pass(PASS)));
        // The code's and the pass's messages are no control: a build without control reads them.
        assert!(!code("482913").is_control() && !pass(PASS).is_control());
        for bad in [
            // A field too many, or too few.
            r#"{"y":"code","c":"482913","ok":true}"#.to_string(),
            r#"{"y":"code"}"#.into(),
            r#"{"y":"code","p":"482913"}"#.into(),
            // Not six digits as a text.
            r#"{"y":"code","c":"48291"}"#.into(),
            r#"{"y":"code","c":"4829130"}"#.into(),
            r#"{"y":"code","c":"48291a"}"#.into(),
            r#"{"y":"code","c":" 48291"}"#.into(),
            r#"{"y":"code","c":"４８２９１３"}"#.into(),
            r#"{"y":"code","c":482913}"#.into(),
            r#"{"y":"code","c":null}"#.into(),
            // The helper's own answers are no message of the page.
            r#"{"y":"code","ok":false}"#.into(),
            // A pass with a field too many, or not 22 of base64url's letters.
            format!(r#"{{"y":"pass","p":"{PASS}","c":"482913"}}"#),
            r#"{"y":"pass"}"#.into(),
            format!(r#"{{"y":"pass","p":"{}"}}"#, &PASS[1..]),
            format!(r#"{{"y":"pass","p":"{PASS}A"}}"#),
            format!(r#"{{"y":"pass","p":"{}+"}}"#, &PASS[1..]),
            format!(r#"{{"y":"pass","p":"{}="}}"#, &PASS[1..]),
            r#"{"y":"pass","p":7}"#.into(),
            // `touch` has no field.
            r#"{"y":"touch","t":1}"#.into(),
            r#"{"y":"touch","on":true}"#.into(),
        ] {
            assert_eq!(parse_phone(&bad), None, "{bad}");
        }
        // Part G, reading 15: a real touch on the phone, one word and nothing else. It is no control.
        assert_eq!(parse_phone(r#"{"y":"touch"}"#), Some(PhoneMessage::Touch));
        assert!(!PhoneMessage::Touch.is_control());
    }

    /// Part H, reading 16: the page's `mode` is one of the three words, with exactly its two fields.
    #[test]
    fn a_mode_word_the_helper_does_not_know_is_dropped() {
        for (word, mode) in [("saver", AwayMode::Saver), ("normal", AwayMode::Normal), ("full", AwayMode::Full)] {
            let message = parse_phone(&format!(r#"{{"y":"mode","m":"{word}"}}"#));
            assert_eq!(message, Some(PhoneMessage::Mode(mode)));
            assert!(!PhoneMessage::Mode(mode).is_control());
        }
        for bad in [
            r#"{"y":"mode","m":"ultra"}"#,
            r#"{"y":"mode","m":"Saver"}"#,
            r#"{"y":"mode","m":"FULL"}"#,
            r#"{"y":"mode","m":" normal"}"#,
            r#"{"y":"mode","m":""}"#,
            r#"{"y":"mode","m":"home"}"#,
            r#"{"y":"mode","m":1}"#,
            r#"{"y":"mode","m":null}"#,
            r#"{"y":"mode","m":["saver"]}"#,
            r#"{"y":"mode"}"#,
            r#"{"y":"mode","m":"saver","fps":30}"#,
            r#"{"y":"mode","mode":"saver"}"#,
            // The helper's `data` is no message of the page.
            r#"{"y":"data","mb":1.5}"#,
        ] {
            assert_eq!(parse_phone(bad), None, "{bad}");
        }
    }

    /// Part H, readings 16 and 17: the helper's `mode` says the one in force, `data` the chain's
    /// bytes in MB with one decimal; the fields as the page reads them.
    #[test]
    fn the_helper_says_the_mode_and_the_figure() {
        assert_eq!(text(&HelperMessage::Mode(AwayMode::Saver)), r#"{"y":"mode","m":"saver"}"#);
        assert_eq!(text(&HelperMessage::Mode(AwayMode::Normal)), r#"{"y":"mode","m":"normal"}"#);
        assert_eq!(text(&HelperMessage::Mode(AwayMode::Full)), r#"{"y":"mode","m":"full"}"#);
        assert_eq!(text(&HelperMessage::Data { mb: 12.34 }), r#"{"y":"data","mb":12.3}"#);
        assert_eq!(text(&HelperMessage::Data { mb: 0.0 }), r#"{"y":"data","mb":0.0}"#);
        assert_eq!(text(&HelperMessage::Data { mb: 1.25 }), r#"{"y":"data","mb":1.3}"#);
        assert_eq!(text(&HelperMessage::Data { mb: 2048.0 }), r#"{"y":"data","mb":2048.0}"#);
    }

    #[test]
    fn shape_text_has_standard_base64() {
        let shape = cursor::Shape {
            id: 5,
            rgba: Rgba { width: 2, height: 1, pixels: vec![0xfb, 0xff, 0xfe, 0xff, 0, 0, 0, 0] },
            hot_x: 1,
            hot_y: 0,
        };
        assert_eq!(
            text(&HelperMessage::Shape(shape)),
            r#"{"y":"shape","id":5,"w":2,"h":1,"hx":1,"hy":0,"rgba":"+//+/wAAAAA="}"#
        );

        // The largest shape `cursor::shape` makes, with the longest numbers, fits the limit,
        // and its pixels read back.
        let info = ShapeInfo { kind: ShapeKind::Color, width: 256, height: 256, pitch: 1024, hot_x: 255, hot_y: 255 };
        let bytes: Vec<u8> = (0..1024 * 256).map(|i| (i % 251) as u8).collect();
        for side in [256, 128, 96, 95, 64] {
            let info = ShapeInfo { width: side, height: side, ..info };
            let shape = cursor::shape(u16::MAX, &info, &bytes).expect("a shape");
            let message = text(&HelperMessage::Shape(shape.clone()));
            assert!(message.len() <= MAX_TEXT, "{side}: {} bytes", message.len());
            let fields: Value = serde_json::from_str(&message).expect("JSON");
            assert_eq!(fields["w"], shape.rgba.width);
            let rgba = fields["rgba"].as_str().expect("a string");
            assert!(rgba.ends_with('=') == (shape.rgba.pixels.len() % 3 != 0), "{side}");
            let url = rgba.trim_end_matches('=').replace('+', "-").replace('/', "_");
            assert_eq!(base64::decode_url(&url), Some(shape.rgba.pixels), "{side}");
        }
    }

    #[test]
    fn phone_messages_need_exact_fields() {
        let ping = parse_phone(r#"{"y":"ping","id":3,"t0":12345.678}"#);
        assert_eq!(ping, Some(PhoneMessage::Ping { id: 3, t0: 12345.678 }));
        // Any order of fields; a whole number of ms is a number too.
        assert_eq!(parse_phone(r#"{"t0":5,"y":"ping","id":0}"#), Some(PhoneMessage::Ping { id: 0, t0: 5.0 }));
        assert_eq!(parse_phone(r#"{"y":"pause"}"#), Some(PhoneMessage::Pause));
        assert_eq!(parse_phone(r#"{"y":"resume"}"#), Some(PhoneMessage::Resume));
        assert_eq!(parse_phone(r#"{"y":"bye","r":"closed"}"#), Some(PhoneMessage::Bye("closed".to_string())));
        assert_eq!(parse_phone(r#"{"r":"later_v2","y":"bye"}"#), Some(PhoneMessage::Bye("later_v2".to_string())));

        let too_long = format!(r#"{{"y":"bye","r":"{}"}}"#, "a".repeat(33));
        for bad in [
            // A field missing, or one too many.
            r#"{"y":"ping","id":3}"#,
            r#"{"y":"ping","t0":3}"#,
            r#"{"y":"ping","id":3,"t0":1,"x":1}"#,
            r#"{"y":"pause","x":1}"#,
            r#"{"y":"resume","r":"closed"}"#,
            r#"{"y":"bye"}"#,
            r#"{"y":"bye","r":"closed","x":1}"#,
            // A field of the wrong kind.
            r#"{"y":"ping","id":-1,"t0":1}"#,
            r#"{"y":"ping","id":1.5,"t0":1}"#,
            r#"{"y":"ping","id":"3","t0":1}"#,
            r#"{"y":"ping","id":3,"t0":"1"}"#,
            r#"{"y":"ping","id":3,"t0":null}"#,
            r#"{"y":"bye","r":5}"#,
            // A reason that isn't one plain word.
            r#"{"y":"bye","r":""}"#,
            r#"{"y":"bye","r":"Closed"}"#,
            r#"{"y":"bye","r":"closed now"}"#,
            r#"{"y":"bye","r":"<b>"}"#,
            &too_long,
        ] {
            assert_eq!(parse_phone(bad), None, "{bad}");
        }
    }

    // ---- Stage 2: control ----

    #[test]
    fn hello_from_a_build_that_speaks_control_says_ctl_last() {
        let hello = HelperMessage::HelloCtl { w: 1280, h: 720, fps: 60, src: Src::Pattern, hdr: false, ver: "0.1.0" };
        assert_eq!(
            text(&hello),
            r#"{"y":"hello","v":1,"w":1280,"h":720,"fps":60,"src":"pattern","hdr":false,"ver":"0.1.0","ctl":1,"away":1,"lock":1}"#
        );
        assert_eq!(CTL_VERSION, 1);
        // The same fields as stage 1's hello, in the same order, with `ctl` before stage 3's `away`
        // and `lock` after it.
        let stage1 = HelperMessage::Hello { w: 1280, h: 720, fps: 60, src: Src::Pattern, hdr: false, ver: "0.1.0" };
        assert_eq!(text(&hello), text(&stage1).replace(",\"away\":1}", ",\"ctl\":1,\"away\":1,\"lock\":1}"));
    }

    /// Unlock from the phone, rule 8: a build that can do control says `"lock":1` as its last field:
    /// "this helper reads `lock_open`". A build that can't never says it.
    #[test]
    fn hello_ctl_says_lock_1_last() {
        assert_eq!(LOCK_VERSION, 1);
        for src in [Src::Desktop, Src::Pattern] {
            for (w, h, hdr) in [(0, 0, false), (1280, 720, true), (u32::MAX, u32::MAX, false)] {
                let said = text(&HelperMessage::HelloCtl { w, h, fps: 60, src, hdr, ver: "0.5.0" });
                assert!(said.ends_with(",\"ctl\":1,\"away\":1,\"lock\":1}"), "{said}");
                assert_eq!(said.matches("\"lock\"").count(), 1, "{said}");
                let plain = text(&HelperMessage::Hello { w, h, fps: 60, src, hdr, ver: "0.5.0" });
                assert!(!plain.contains("lock"), "{plain}");
            }
        }
    }

    /// Stage 3, reading 9: every hello, of every build, says `"away":1`: "this helper reads form 2",
    /// no more. It is the last field, but for `lock` in a build that can do control. The version is
    /// not changed by it.
    #[test]
    fn hello_says_away_1_last() {
        assert_eq!(AWAY_VERSION, 1);
        for src in [Src::Desktop, Src::Pattern] {
            for (w, h, hdr) in [(0, 0, false), (1280, 720, true), (u32::MAX, u32::MAX, false)] {
                let plain = HelperMessage::Hello { w, h, fps: 60, src, hdr, ver: "0.4.0" };
                let with_ctl = HelperMessage::HelloCtl { w, h, fps: 60, src, hdr, ver: "0.4.0" };
                for (message, last) in [(plain, ",\"away\":1}"), (with_ctl, ",\"away\":1,\"lock\":1}")] {
                    let said = text(&message);
                    assert!(said.ends_with(last), "{said}");
                    assert_eq!(said.matches("\"away\"").count(), 1, "{said}");
                    let fields: Value = serde_json::from_str(&said).expect("JSON");
                    assert_eq!(fields["ver"], "0.4.0");
                    assert_eq!(fields["v"], 1);
                }
            }
        }
    }

    /// Stage 3, reading 8: the path's word on `ctl`, `home` or `direct`, and nothing else.
    #[test]
    fn the_path_says_home_or_direct() {
        assert_eq!(text(&HelperMessage::Path(Path::Home)), r#"{"y":"path","k":"home"}"#);
        assert_eq!(text(&HelperMessage::Path(Path::Direct)), r#"{"y":"path","k":"direct"}"#);
        assert_eq!((Path::Home.word(), Path::Direct.word()), ("home", "direct"));
    }

    #[test]
    fn ctl_state_grant_and_ctl_no_texts() {
        let state = |bonded, allow| text(&HelperMessage::CtlState { bonded, allow });
        assert_eq!(state(true, false), r#"{"y":"ctl_state","bonded":true,"allow":false}"#);
        assert_eq!(state(false, false), r#"{"y":"ctl_state","bonded":false,"allow":false}"#);
        assert_eq!(state(true, true), r#"{"y":"ctl_state","bonded":true,"allow":true}"#);

        let grant = HelperMessage::Grant { a: 3, g: 7, can: Can::ALL, dbl: Some(500) };
        assert_eq!(text(&grant), r#"{"y":"grant","a":3,"g":7,"can":["ptr","key","txt"],"dbl":500}"#);
        // `dbl` is left out when the sink can't say; `can` lists what is allowed, in the design's order.
        let grant = HelperMessage::Grant { a: 65_535, g: 1, can: Can { ptr: true, key: false, txt: true }, dbl: None };
        assert_eq!(text(&grant), r#"{"y":"grant","a":65535,"g":1,"can":["ptr","txt"]}"#);
        let grant = HelperMessage::Grant { a: 1, g: u64::MAX, can: Can { ptr: false, key: true, txt: false }, dbl: None };
        assert_eq!(text(&grant), format!(r#"{{"y":"grant","a":1,"g":{},"can":["key"]}}"#, u64::MAX));

        for (reason, word) in [
            (CtlNo::Elevated, "elevated"),
            (CtlNo::NotBonded, "not_bonded"),
            (CtlNo::Off, "off"),
            (CtlNo::Locked, "locked"),
            (CtlNo::State, "state"),
            (CtlNo::Busy, "busy"),
            (CtlNo::TooMany, "too_many"),
            (CtlNo::Dpi, "dpi"),
            (CtlNo::NoHotkey, "no_hotkey"),
            (CtlNo::StopFirst, "stop_first"),
            (CtlNo::NoStop, "nostop"),
            (CtlNo::Error, "error"),
        ] {
            assert_eq!(reason.word(), word);
            assert_eq!(text(&HelperMessage::CtlNo { a: 3, r: reason }), format!(r#"{{"y":"ctl_no","a":3,"r":"{word}"}}"#));
        }
        assert_eq!(CtlNo::ALL.len(), 12);
    }

    #[test]
    fn control_on_has_its_epoch_and_off_has_none() {
        let on = |g, e, r| text(&HelperMessage::Control(ControlNow::On { g, e, r }));
        assert_eq!(on(7, 1, OnReason::Granted), r#"{"y":"control","on":true,"g":7,"e":1,"r":"granted","keep":true}"#);
        assert_eq!(on(7, 65_535, OnReason::Back), r#"{"y":"control","on":true,"g":7,"e":65535,"r":"back","keep":true}"#);

        // Off: control comes back by itself (keep true) only after an admin prompt, no signal, or
        // the phone's app away and back.
        for (reason, word, keep) in [
            (OffReason::Secure, "secure", true),
            (OffReason::NoSignal, "nosignal", true),
            (OffReason::Ended, "ended", false),
            (OffReason::Paused, "paused", true),
            (OffReason::Locked, "locked", false),
            (OffReason::LockPc, "lock_pc", false),
            (OffReason::Hotkey, "hotkey", false),
            (OffReason::Tray, "tray", false),
            (OffReason::AllowOff, "allow_off", false),
            (OffReason::Dpi, "dpi", false),
            (OffReason::Protocol, "protocol", false),
            (OffReason::Error, "error", false),
            // The stop keys on the secure desktop: not heard there yet, or not set there.
            (OffReason::StopFirst, "stop_first", true),
            (OffReason::NoStop, "nostop", true),
        ] {
            assert_eq!((reason.word(), reason.keep()), (word, keep));
            let off = text(&HelperMessage::Control(ControlNow::Off { g: 9, r: reason }));
            assert_eq!(off, format!(r#"{{"y":"control","on":false,"g":9,"r":"{word}","keep":{keep}}}"#));
        }
        assert_eq!(OffReason::ALL.len(), 14);
    }

    #[test]
    fn control_phone_messages_need_exact_fields() {
        let ask = |a: u16, ptr, key, txt| Some(PhoneMessage::CtlAsk { a, want: Can { ptr, key, txt } });
        assert_eq!(parse_phone(r#"{"y":"ctl_ask","a":3,"want":["ptr","key","txt"]}"#), ask(3, true, true, true));
        // Any order of fields and of words; one or two words; the whole range of `a`.
        assert_eq!(parse_phone(r#"{"want":["txt","ptr"],"a":1,"y":"ctl_ask"}"#), ask(1, true, false, true));
        assert_eq!(parse_phone(r#"{"y":"ctl_ask","a":65535,"want":["key"]}"#), ask(65_535, false, true, false));
        assert_eq!(parse_phone(r#"{"y":"ctl_end"}"#), Some(PhoneMessage::CtlEnd));
        assert_eq!(parse_phone(r#"{"y":"lock_pc"}"#), Some(PhoneMessage::LockPc));
        // The page's own message is 48 bytes, as the design says.
        assert_eq!(r#"{"y":"ctl_ask","a":3,"want":["ptr","key","txt"]}"#.len(), 48);

        for bad in [
            // `a` out of its range, or not a whole number.
            r#"{"y":"ctl_ask","a":0,"want":["ptr"]}"#,
            r#"{"y":"ctl_ask","a":65536,"want":["ptr"]}"#,
            r#"{"y":"ctl_ask","a":-1,"want":["ptr"]}"#,
            r#"{"y":"ctl_ask","a":1.5,"want":["ptr"]}"#,
            r#"{"y":"ctl_ask","a":"3","want":["ptr"]}"#,
            r#"{"y":"ctl_ask","a":null,"want":["ptr"]}"#,
            // `want`: one to three of the three words, each once.
            r#"{"y":"ctl_ask","a":3,"want":[]}"#,
            r#"{"y":"ctl_ask","a":3,"want":["ptr","ptr"]}"#,
            r#"{"y":"ctl_ask","a":3,"want":["ptr","key","txt","ptr"]}"#,
            r#"{"y":"ctl_ask","a":3,"want":["mouse"]}"#,
            r#"{"y":"ctl_ask","a":3,"want":["PTR"]}"#,
            r#"{"y":"ctl_ask","a":3,"want":[1]}"#,
            r#"{"y":"ctl_ask","a":3,"want":"ptr"}"#,
            r#"{"y":"ctl_ask","a":3,"want":null}"#,
            // A field missing, or one too many.
            r#"{"y":"ctl_ask","a":3}"#,
            r#"{"y":"ctl_ask","want":["ptr"]}"#,
            r#"{"y":"ctl_ask","a":3,"want":["ptr"],"g":1}"#,
            r#"{"y":"ctl_end","g":1}"#,
            r#"{"y":"lock_pc","now":true}"#,
            // The helper's own messages are never the page's.
            r#"{"y":"grant","a":3,"g":7,"can":["ptr"]}"#,
            r#"{"y":"ctl_no","a":3,"r":"off"}"#,
            r#"{"y":"ctl_state","bonded":true,"allow":true}"#,
            r#"{"y":"control","on":true,"g":7,"e":1,"r":"granted","keep":true}"#,
        ] {
            assert_eq!(parse_phone(bad), None, "{bad}");
        }
        // Longer than any message the page sends: not even read.
        let long = format!(r#"{{"y":"ctl_end"{}}}"#, " ".repeat(1100));
        assert_eq!(parse_phone(&long), None);
    }

    #[test]
    fn the_control_messages_are_known_as_such() {
        let ask = PhoneMessage::CtlAsk { a: 1, want: Can::ALL };
        for message in [ask, PhoneMessage::CtlEnd, PhoneMessage::LockPc, PhoneMessage::LockOpen] {
            assert!(message.is_control(), "{message:?}");
        }
        for message in [PhoneMessage::Ping { id: 1, t0: 1.0 }, PhoneMessage::Pause, PhoneMessage::Resume, PhoneMessage::Bye("closed".into())] {
            assert!(!message.is_control(), "{message:?}");
        }
    }

    // ---- Unlock from the phone, and the end-lock tick ----

    /// Rule 1: the page only asks. Nothing in the message names a key, a time or a count, so any
    /// field at all makes it one the helper can't read.
    #[test]
    fn lock_open_is_read_with_no_field() {
        assert_eq!(parse_phone(r#"{"y":"lock_open"}"#), Some(PhoneMessage::LockOpen));
        for bad in [
            r#"{"y":"lock_open","key":"space"}"#,
            r#"{"y":"lock_open","key":57}"#,
            r#"{"y":"lock_open","now":true}"#,
            r#"{"y":"lock_open","a":1}"#,
            r#"{"y":"lock_open","ok":true,"r":"ctrl"}"#,
            r#"{"y":"lock_open "}"#,
            r#"{"y":"LOCK_OPEN"}"#,
            r#"["lock_open"]"#,
        ] {
            assert_eq!(parse_phone(bad), None, "{bad}");
        }
    }

    /// The end-lock tick is unticked at the PC only: no text of the page names it.
    #[test]
    fn the_phone_cannot_name_end_lock() {
        for bad in [r#"{"y":"end_lock","on":true}"#, r#"{"y":"end_lock","on":false}"#, r#"{"y":"end_lock"}"#] {
            assert_eq!(parse_phone(bad), None, "{bad}");
        }
        assert_eq!(text(&HelperMessage::EndLock { on: false }), r#"{"y":"end_lock","on":false}"#);
        assert_eq!(text(&HelperMessage::EndLock { on: true }), r#"{"y":"end_lock","on":true}"#);
    }

    #[test]
    fn lock_open_answers_as_text() {
        let words = [
            (LockWord::Ctrl, "ctrl", true),
            (LockWord::Space, "space", true),
            (LockWord::Elevated, "elevated", false),
            (LockWord::NotBonded, "not_bonded", false),
            (LockWord::Off, "off", false),
            (LockWord::Busy, "busy", false),
            (LockWord::State, "state", false),
            (LockWord::StopFirst, "stop_first", false),
            (LockWord::NoStop, "nostop", false),
            (LockWord::TooMany, "too_many", false),
            (LockWord::None, "none", false),
            (LockWord::Error, "error", false),
        ];
        for (r, word, ok) in words {
            assert_eq!(r.word(), word);
            assert_eq!(text(&HelperMessage::LockOpen { ok, r }), format!(r#"{{"y":"lock_open","ok":{ok},"r":"{word}"}}"#));
        }
        assert_eq!(LockWord::ALL.map(LockWord::word), words.map(|(_, word, _)| word));
    }

    // ---- Stage 2: the bond ----

    #[test]
    fn an_unbonded_link_and_an_expired_pairing_have_their_words() {
        assert_eq!(Showing::Unbonded.word(), "unbonded");
        assert_eq!(text(&HelperMessage::State(Showing::Unbonded)), r#"{"y":"state","s":"unbonded"}"#);
        assert_eq!(ByeReason::Expired.word(), "expired");
        assert_eq!(text(&HelperMessage::Bye(ByeReason::Expired)), r#"{"y":"bye","r":"expired"}"#);
    }

    #[test]
    fn the_bonds_messages_from_the_helper_are_the_designs() {
        let say = |say: Say| text(&HelperMessage::Bond(say));
        let nonce = say(Say::Nonce([0xff; 32]));
        assert_eq!(nonce, format!(r#"{{"y":"bond_nonce","n":"{}"}}"#, base64::encode_url(&[0xff; 32])));
        assert_eq!(nonce.len(), 68);
        assert_eq!(say(Say::Show(120)), r#"{"y":"bond_show","s":120}"#);
        assert_eq!(say(Say::Show(120)).len(), 25);
        let made = Made { secret: Secret([7; 32]), up: channel_name(&[1; 16]), down: channel_name(&[2; 16]), made: 9 };
        let key = say(Say::Key(made.clone()));
        let fields: Value = serde_json::from_str(&key).expect("JSON");
        assert_eq!(fields["y"], "bond_key");
        assert_eq!(fields["k"], base64::encode_url(&[7; 32]).as_str());
        assert_eq!((fields["u"].as_str(), fields["d"].as_str()), (Some(made.up.as_str()), Some(made.down.as_str())));
        assert!(key.starts_with(r#"{"y":"bond_key","k":""#), "{key}");
        assert_eq!(key.len(), 132);
        for no in BondNo::ALL {
            assert_eq!(say(Say::No(no)), format!(r#"{{"y":"bond_no","r":"{}"}}"#, no.word()));
        }
    }

    #[test]
    fn the_bonds_messages_from_the_page_need_exact_fields() {
        let value = base64::encode_url(&[0x3c; 32]);
        let ask = format!(r#"{{"y":"bond_ask","c":"{value}"}}"#);
        assert_eq!(ask.len(), 66);
        assert_eq!(parse_phone(&ask), Some(PhoneMessage::BondAsk { c: Unshown(value.clone()) }));
        let open = format!(r#"{{"n":"{value}","y":"bond_open"}}"#);
        assert_eq!(open.len(), 67);
        assert_eq!(parse_phone(&open), Some(PhoneMessage::BondOpen { n: Unshown(value.clone()) }));
        assert_eq!(parse_phone(r#"{"y":"bond_kept"}"#), Some(PhoneMessage::BondKept));
        assert_eq!(r#"{"y":"bond_kept"}"#.len(), 17);
        assert_eq!(parse_phone(r#"{"y":"bond_end"}"#), Some(PhoneMessage::BondEnd));
        assert_eq!(r#"{"y":"bond_end"}"#.len(), 16);
        // Any text is read here: the bond refuses one that isn't 32 bytes of base64url with
        // `bond_no` / `bad`, so the page hears why.
        assert_eq!(parse_phone(r#"{"y":"bond_ask","c":"short"}"#), Some(PhoneMessage::BondAsk { c: Unshown("short".into()) }));
        assert_eq!(parse_phone(r#"{"y":"bond_open","n":""}"#), Some(PhoneMessage::BondOpen { n: Unshown(String::new()) }));

        for bad in [
            // A field missing, one too many, or of the wrong kind.
            r#"{"y":"bond_ask"}"#.to_string(),
            format!(r#"{{"y":"bond_ask","c":"{value}","n":"{value}"}}"#),
            format!(r#"{{"y":"bond_ask","n":"{value}"}}"#),
            r#"{"y":"bond_ask","c":5}"#.to_string(),
            r#"{"y":"bond_ask","c":null}"#.to_string(),
            r#"{"y":"bond_ask","c":["a"]}"#.to_string(),
            r#"{"y":"bond_open"}"#.to_string(),
            format!(r#"{{"y":"bond_open","c":"{value}"}}"#),
            r#"{"y":"bond_open","n":1}"#.to_string(),
            r#"{"y":"bond_kept","ok":true}"#.to_string(),
            r#"{"y":"bond_end","r":"cancel"}"#.to_string(),
            // The helper's own messages are never the page's.
            format!(r#"{{"y":"bond_nonce","n":"{value}"}}"#),
            r#"{"y":"bond_show","s":120}"#.to_string(),
            r#"{"y":"bond_no","r":"busy"}"#.to_string(),
            format!(r#"{{"y":"bond_key","k":"{value}","u":"rws-a","d":"rws-b"}}"#),
            // Longer than any message the page sends: not even read.
            format!(r#"{{"y":"bond_ask","c":"{}"}}"#, "A".repeat(1100)),
        ] {
            assert_eq!(parse_phone(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_bonds_page_messages_are_controls_and_their_values_never_show() {
        let value = base64::encode_url(&[0x3c; 32]);
        for message in [
            PhoneMessage::BondAsk { c: Unshown(value.clone()) },
            PhoneMessage::BondOpen { n: Unshown(value.clone()) },
            PhoneMessage::BondKept,
            PhoneMessage::BondEnd,
        ] {
            // A stage 1 helper, or a build that doesn't speak control, counts them unread.
            assert!(message.is_control(), "{message:?}");
            assert!(!format!("{message:?}").contains(&value), "{message:?}");
        }
        assert_eq!(Unshown(value.clone()).text(), value);
    }

    #[test]
    fn unknown_phone_messages_are_none() {
        // A good message, but longer than any the page sends: it isn't even read.
        let long = format!(r#"{{"y":"pause"{}}}"#, " ".repeat(1100));
        assert_eq!(parse_phone(&format!(r#"{{"y":"pause"{}}}"#, " ".repeat(100))), Some(PhoneMessage::Pause));
        for bad in [
            "",
            "ping",
            "{}",
            "[]",
            "null",
            "5",
            r#""pause""#,
            r#"{"y":5}"#,
            r#"{"y":null}"#,
            r#"{"y":"PAUSE"}"#,
            r#"{"y":"hello","v":1}"#,
            r#"{"y":"state","s":"live"}"#,
            r#"{"y":"pong","id":1,"t1":1}"#,
            r#"{"y":"stats","mbps":1,"est":1,"enc_ms":1,"fps":1}"#,
            r#"{"y":"pause"} {"y":"resume"}"#,
            r#"{"y":"pause""#,
            &long,
        ] {
            assert_eq!(parse_phone(bad), None, "{bad}");
        }
    }
}
