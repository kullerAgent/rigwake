//! The messages between the core, the face and the ask: one JSON object a line, at most 1 KB.
//! Design: docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md, "The pipe".
//!
//! Pure: it writes and reads lines, and says which way carries which message. Each pipe is one
//! way, so a reader is made for one way, chosen by the side that reads (`Reader::<FromFace>` on the
//! core's end of a face's pipe): nothing in a line can say who sent it. A bad line (over 1 KB, not
//! JSON, a word that way doesn't carry, or the wrong fields) ends the pipe it came on.
//!
//! What goes to the face is what the tray shows: the icon, the status line, how Allow control
//! shows and a notice's kind. Never a window's title, typed text, an address or a device's name.
//! The bond's 6 digits, and stage 3's away code, are only in `ask`, from the core to the ask.
//!
//! Stage 3, build step 2, Part D (reading 7 and rule 9 of
//! docs/superpowers/plans/2026-12-21-rigwake-screen-stage3-step2-safety.md): Allow away from home is
//! given only through the ask. A face can ask (`away_ask`) and take away (`away_off`), never give:
//! the ask's three answers for how long (`day`, `week`, `open`) are words only an ask may say.

#[cfg(any(feature = "dev", feature = "inject"))]
use std::collections::VecDeque;
use std::fmt;
use std::marker::PhantomData;
#[cfg(any(feature = "dev", feature = "inject"))]
use std::sync::Arc;
#[cfg(any(feature = "dev", feature = "inject"))]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(any(feature = "dev", feature = "inject"))]
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::bond;
use crate::control::KillSwitch;
use crate::json;
use crate::tray::{AllowItem, Icon};

/// The longest line, in bytes, without its line end.
pub const MOST: usize = 1024;
/// The longest status line a view carries, in characters: the tray's tip holds fewer. Cut to this,
/// even a status all in escapes fits a line.
pub const STATUS_MOST: usize = 115;

/// The four ways of the pipes: each face and each ask has one pipe to read and one to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    CoreToFace,
    FaceToCore,
    CoreToAsk,
    AskToCore,
}

/// Which words each way carries: the table every reader checks before it reads a field. A face
/// that says `yes`, an ask that says `stop_control`, or either saying a core message, is a word its
/// way doesn't carry.
const WORDS: &[(Way, &str)] = &[
    (Way::CoreToFace, "view"),
    (Way::CoreToFace, "notice"),
    (Way::CoreToFace, "lock"),
    // The core asks for a sign of life, and the face answers it: the same word, each its own way.
    (Way::CoreToFace, "alive"),
    // The Timer: put the PC to sleep. Not `sleep`, which is the face's word for Stop RigWake Screen.
    (Way::CoreToFace, "suspend"),
    (Way::FaceToCore, "stop_control"),
    (Way::FaceToCore, "stop_watching"),
    (Way::FaceToCore, "allow_off"),
    (Way::FaceToCore, "sleep"),
    (Way::FaceToCore, "close"),
    (Way::FaceToCore, "allow_ask"),
    (Way::FaceToCore, "shown"),
    (Way::FaceToCore, "session"),
    (Way::FaceToCore, "alive"),
    // Stage 3: Allow away from home, asked for (only asks) and unticked (takes away).
    (Way::FaceToCore, "away_ask"),
    (Way::FaceToCore, "away_off"),
    // Lock the PC after away control: its untick asked for (only asks), and ticked again.
    (Way::FaceToCore, "end_lock_ask"),
    (Way::FaceToCore, "end_lock_on"),
    // The Timer: "Clear the timer", and what Windows said to `suspend`.
    (Way::FaceToCore, "timer_clear"),
    (Way::FaceToCore, "suspended"),
    (Way::CoreToAsk, "ask"),
    (Way::AskToCore, "yes"),
    (Way::AskToCore, "no"),
    (Way::AskToCore, "closed"),
    (Way::AskToCore, "shown"),
    // Stage 3: the away question's three answers for how long.
    (Way::AskToCore, "day"),
    (Way::AskToCore, "week"),
    (Way::AskToCore, "open"),
];

/// The development build's own words: pretend presses and clicks from the core, and the menu's
/// test items from the face. The installed build carries none of them.
#[cfg(feature = "dev")]
const DEV_WORDS: &[(Way, &str)] = &[
    (Way::CoreToFace, "dev_press"),
    // The test commands `face freeze`, `face flood` and `face late`.
    (Way::CoreToFace, "dev_freeze"),
    (Way::CoreToFace, "dev_flood"),
    (Way::CoreToFace, "dev_late"),
    // The test command `face close`.
    (Way::CoreToFace, "dev_close"),
    (Way::FaceToCore, "dev_drop"),
    (Way::FaceToCore, "dev_locked"),
    (Way::CoreToAsk, "dev_click"),
];

/// Every word `way` carries, in the table's order, the development build's after.
pub fn words(way: Way) -> Vec<&'static str> {
    let of = |table: &[(Way, &'static str)]| -> Vec<&'static str> {
        table.iter().filter(|(said, _)| *said == way).map(|(_, word)| *word).collect()
    };
    #[cfg(feature = "dev")]
    return [of(WORDS), of(DEV_WORDS)].concat();
    #[cfg(not(feature = "dev"))]
    of(WORDS)
}

/// Whether `way` carries the message `word`.
pub fn may_say(way: Way, word: &str) -> bool {
    words(way).contains(&word)
}

/// A message of one way: its word, its fields, and how it is read back.
pub trait Message: Sized {
    /// The way it goes.
    const WAY: Way;
    /// Its word, in `y`.
    fn word(&self) -> &'static str;
    /// Its fields after `y`, in order.
    fn fields(&self) -> Vec<(&'static str, Value)>;
    /// The message of `word` from a line's fields (`y` among them), if they are exactly its own.
    fn read(word: &str, fields: &Map<String, Value>) -> Option<Self>;
}

/// The line of `message`: one JSON object, `y` first, with no line end.
pub fn line<M: Message>(message: &M) -> String {
    let mut fields = vec![("y", Value::from(message.word()))];
    fields.extend(message.fields());
    json::object(&fields)
}

/// Why a line was refused. Each ends the pipe it came on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bad {
    /// Over `MOST` bytes.
    Long,
    /// Not JSON, or not an object with its word in `y`.
    NotJson,
    /// A word this way doesn't carry.
    NotTheirs,
    /// A word of this way with fields it doesn't have.
    Fields,
    /// The pipe had ended already.
    Ended,
}

/// The reading end of one pipe, for the messages of one way. After a bad line it reads nothing
/// more.
pub struct Reader<M> {
    ended: bool,
    way: PhantomData<M>,
}

impl<M: Message> Default for Reader<M> {
    fn default() -> Self {
        Reader { ended: false, way: PhantomData }
    }
}

impl<M: Message> Reader<M> {
    pub fn new() -> Self {
        Reader::default()
    }

    /// A bad line came: the pipe is over.
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// The message in `text`, one line without its end. A bad line ends the pipe.
    pub fn read(&mut self, text: &str) -> Result<M, Bad> {
        if self.ended {
            return Err(Bad::Ended);
        }
        let read = judge::<M>(text);
        if read.is_err() {
            self.ended = true;
        }
        read
    }
}

/// The message of way `M::WAY` in `text`, or why not.
fn judge<M: Message>(text: &str) -> Result<M, Bad> {
    if text.len() > MOST {
        return Err(Bad::Long);
    }
    let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(text) else {
        return Err(Bad::NotJson);
    };
    let Some(word) = fields.get("y").and_then(Value::as_str) else {
        return Err(Bad::NotJson);
    };
    if !may_say(M::WAY, word) {
        return Err(Bad::NotTheirs);
    }
    M::read(word, &fields).ok_or(Bad::Fields)
}

/// `fields`, if besides `y` they are exactly `names`.
fn only<'a>(fields: &'a Map<String, Value>, names: &[&str]) -> Option<&'a Map<String, Value>> {
    (fields.len() == names.len() + 1 && names.iter().all(|name| *name != "y" && fields.contains_key(*name))).then_some(fields)
}

/// The one of `all` whose word is `text`.
fn pick<T: Copy>(all: &[T], word: fn(T) -> &'static str, text: &Value) -> Option<T> {
    let text = text.as_str()?;
    all.iter().copied().find(|value| word(*value) == text)
}

const ICONS: [Icon; 6] = [Icon::NotPaired, Icon::Idle, Icon::Watching, Icon::Paused, Icon::Error, Icon::Controlled];

pub(crate) fn icon_word(icon: Icon) -> &'static str {
    match icon {
        Icon::NotPaired => "not_paired",
        Icon::Idle => "idle",
        Icon::Watching => "watching",
        Icon::Paused => "paused",
        Icon::Error => "error",
        Icon::Controlled => "controlled",
    }
}

const ALLOWS: [AllowItem; 4] = [AllowItem::Absent, AllowItem::NoBond, AllowItem::Off, AllowItem::On];

fn allow_word(allow: AllowItem) -> &'static str {
    match allow {
        AllowItem::Absent => "absent",
        AllowItem::NoBond => "no_bond",
        AllowItem::Off => "off",
        AllowItem::On => "on",
    }
}

/// Stage 3: the tray's second line, about Allow away from home, by its kind: the face has the
/// words (`tray::away_line`), so the line holds no text of the core's and always fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AwayLine {
    /// No second line.
    #[default]
    None,
    /// "Away: another program uses RigWake's port."
    PortTaken,
    /// Away is allowed until this moment, unix seconds; 0 until it is unticked.
    Until(u64),
}

impl AwayLine {
    fn word(self) -> &'static str {
        match self {
            AwayLine::None => "none",
            AwayLine::PortTaken => "port_taken",
            AwayLine::Until(_) => "until",
        }
    }

    /// Its moment, 0 for none.
    fn until(self) -> u64 {
        match self {
            AwayLine::Until(at) => at,
            AwayLine::None | AwayLine::PortTaken => 0,
        }
    }

    /// The line of `word` and `until`: a moment only with `until`.
    fn read(word: &str, until: u64) -> Option<AwayLine> {
        match word {
            "none" if until == 0 => Some(AwayLine::None),
            "port_taken" if until == 0 => Some(AwayLine::PortTaken),
            "until" => Some(AwayLine::Until(until)),
            _ => None,
        }
    }
}

/// What the face shows: the icon, the status line, how Allow control shows, and stage 3's Allow
/// away from home and its line. Which items are greyed follows from the icon and the two items by
/// the menu's one rule (`tray::menu`): Stop control only while the phone is in control, and then
/// nothing that gives access.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub icon: Icon,
    /// At most `STATUS_MOST` characters.
    pub status: String,
    pub allow: AllowItem,
    /// Stage 3: how Allow away from home shows, in the same four ways.
    pub away: AllowItem,
    /// Stage 3: the tray's second line.
    pub line: AwayLine,
    /// Stage 3, step 2, Part G: the last away session, for the same line: when it began (0 for
    /// none), how long it ran, and whether it had control.
    pub last: crate::away::Last,
    /// How Lock the PC after away control shows: ticked, unticked, or not at all.
    pub end_lock: AllowItem,
    /// Its number, which the face's `shown` gives back: the core counts only the answer to the
    /// newest view it sent. The core sets it when it sends the view.
    pub n: u64,
    /// The Timer's next sleep and next wake, unix seconds, 0 for none. A sleep that waits has its
    /// moment behind it.
    pub next_sleep: u64,
    pub next_wake: u64,
    /// Development build: whether Pretend the PC is locked is ticked.
    #[cfg(feature = "dev")]
    pub locked: bool,
}

impl View {
    /// The view, its status cut to `STATUS_MOST` characters, numbered 0, with no away item, no
    /// second line, no item for the lock at the end and nothing of the Timer ahead.
    pub fn new(icon: Icon, status: &str, allow: AllowItem) -> View {
        View {
            icon,
            status: status.chars().take(STATUS_MOST).collect(),
            allow,
            away: AllowItem::Absent,
            line: AwayLine::None,
            last: crate::away::Last::default(),
            end_lock: AllowItem::Absent,
            n: 0,
            next_sleep: 0,
            next_wake: 0,
            #[cfg(feature = "dev")]
            locked: false,
        }
    }
}

/// A notice for the face to show, by its kind. The face has the words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    /// "Your phone started watching this screen".
    Watching,
    /// The warning at a grant.
    Control,
    /// The bond's: Windows wouldn't hide the code window.
    NotHidden,
    /// The bond's: the phone didn't confirm.
    Unconfirmed,
    /// Reading 15: no ask was started, as the owner's account is a standard one.
    NoAdmin,
    /// Reading 15: no ask was started, as Windows' permission prompt is switched off.
    NoPrompt,
    /// Stage 3: "Your phone started watching this screen from outside your home.", after the right
    /// away code only.
    AwayWatching,
    /// Stage 3: "A wrong away code was tried."
    AwayWrong,
    /// Stage 3: "Allow away from home was switched off: too many wrong codes."
    AwayLimit,
}

const KINDS: [NoticeKind; 9] = [
    NoticeKind::Watching,
    NoticeKind::Control,
    NoticeKind::NotHidden,
    NoticeKind::Unconfirmed,
    NoticeKind::NoAdmin,
    NoticeKind::NoPrompt,
    NoticeKind::AwayWatching,
    NoticeKind::AwayWrong,
    NoticeKind::AwayLimit,
];

impl NoticeKind {
    /// The kind of one of the bond's notices.
    pub fn of_bond(notice: bond::Notice) -> NoticeKind {
        match notice {
            bond::Notice::NotHidden => NoticeKind::NotHidden,
            bond::Notice::Unconfirmed => NoticeKind::Unconfirmed,
        }
    }

    fn word(self) -> &'static str {
        match self {
            NoticeKind::Watching => "watching",
            NoticeKind::Control => "control",
            NoticeKind::NotHidden => "not_hidden",
            NoticeKind::Unconfirmed => "unconfirmed",
            NoticeKind::NoAdmin => "no_admin",
            NoticeKind::NoPrompt => "no_prompt",
            NoticeKind::AwayWatching => "away_watching",
            NoticeKind::AwayWrong => "away_wrong",
            NoticeKind::AwayLimit => "away_limit",
        }
    }
}

/// Development build: one of the face's menu items, for a pretend press.
#[cfg(feature = "dev")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    StopControl,
    StopWatching,
    AllowOff,
    Sleep,
    AllowAsk,
    /// Stage 3: Allow away from home, unticked: it only asks (`away ask`).
    AwayAsk,
    /// Stage 3: Allow away from home, ticked: the untick (`away off`).
    AwayOff,
    /// Lock the PC after away control, ticked: it only asks.
    EndLock,
    /// "Clear the timer".
    TimerClear,
}

#[cfg(feature = "dev")]
const ITEMS: [Item; 9] = [
    Item::StopControl,
    Item::StopWatching,
    Item::AllowOff,
    Item::Sleep,
    Item::AllowAsk,
    Item::AwayAsk,
    Item::AwayOff,
    Item::EndLock,
    Item::TimerClear,
];

#[cfg(feature = "dev")]
impl Item {
    /// What the face says when this item is pressed.
    pub fn said(self) -> FromFace {
        match self {
            Item::StopControl => FromFace::StopControl,
            Item::StopWatching => FromFace::StopWatching,
            Item::AllowOff => FromFace::AllowOff,
            Item::Sleep => FromFace::Sleep,
            Item::AllowAsk => FromFace::AllowAsk,
            Item::AwayAsk => FromFace::AwayAsk,
            Item::AwayOff => FromFace::AwayOff,
            Item::EndLock => FromFace::EndLockAsk,
            Item::TimerClear => FromFace::TimerClear,
        }
    }

    fn word(self) -> &'static str {
        self.said().word()
    }
}

/// From the core to the face.
#[derive(Debug, Clone, PartialEq)]
pub enum ToFace {
    /// Show this.
    View(View),
    /// Show this notice.
    Notice(NoticeKind),
    /// Lock PC: call Windows' lock now.
    Lock,
    /// Say `alive`: the core's ask for a sign of life, each second.
    Alive,
    /// The Timer: put the PC to sleep now, once, and say `suspended` when that call comes back.
    Suspend,
    /// Development build: act as if the owner pressed this item.
    #[cfg(feature = "dev")]
    DevPress(Item),
    /// Development build, `face freeze`: the face's window stops, as a hung one would.
    #[cfg(feature = "dev")]
    DevFreeze,
    /// Development build, `face flood`: the face says more lines at once than the core reads.
    #[cfg(feature = "dev")]
    DevFlood,
    /// Development build, `face late`: the face's next `shown` comes first with an older view's
    /// number, then with the true one.
    #[cfg(feature = "dev")]
    DevLate,
    /// Development build, `face close`: the face asks its own window to close, as something outside
    /// would.
    #[cfg(feature = "dev")]
    DevClose,
}

impl Message for ToFace {
    const WAY: Way = Way::CoreToFace;

    fn word(&self) -> &'static str {
        match self {
            ToFace::View(_) => "view",
            ToFace::Notice(_) => "notice",
            ToFace::Lock => "lock",
            ToFace::Alive => "alive",
            ToFace::Suspend => "suspend",
            #[cfg(feature = "dev")]
            ToFace::DevPress(_) => "dev_press",
            #[cfg(feature = "dev")]
            ToFace::DevFreeze => "dev_freeze",
            #[cfg(feature = "dev")]
            ToFace::DevFlood => "dev_flood",
            #[cfg(feature = "dev")]
            ToFace::DevLate => "dev_late",
            #[cfg(feature = "dev")]
            ToFace::DevClose => "dev_close",
        }
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        match self {
            ToFace::View(view) => {
                let fields = vec![
                    ("icon", icon_word(view.icon).into()),
                    ("status", view.status.as_str().into()),
                    ("allow", allow_word(view.allow).into()),
                    ("away", allow_word(view.away).into()),
                    ("line", view.line.word().into()),
                    ("until", view.line.until().into()),
                    ("last_at", view.last.at.into()),
                    ("last_s", view.last.s.into()),
                    ("last_ctl", view.last.ctl.into()),
                    ("end_lock", allow_word(view.end_lock).into()),
                    ("n", view.n.into()),
                    ("next_sleep", view.next_sleep.into()),
                    ("next_wake", view.next_wake.into()),
                ];
                #[cfg(feature = "dev")]
                let fields = [fields, vec![("locked", view.locked.into())]].concat();
                fields
            }
            ToFace::Notice(kind) => vec![("k", kind.word().into())],
            ToFace::Lock | ToFace::Alive | ToFace::Suspend => vec![],
            #[cfg(feature = "dev")]
            ToFace::DevPress(item) => vec![("m", item.word().into())],
            #[cfg(feature = "dev")]
            ToFace::DevFreeze | ToFace::DevFlood | ToFace::DevLate | ToFace::DevClose => vec![],
        }
    }

    fn read(word: &str, fields: &Map<String, Value>) -> Option<ToFace> {
        let plain = |said: ToFace| only(fields, &[]).map(|_| said);
        match word {
            "view" => {
                let names = [
                    "icon", "status", "allow", "away", "line", "until", "last_at", "last_s", "last_ctl", "end_lock", "n", "next_sleep",
                    "next_wake",
                    #[cfg(feature = "dev")]
                    "locked",
                ];
                let fields = only(fields, &names)?;
                let status = fields["status"].as_str().filter(|status| status.chars().count() <= STATUS_MOST)?;
                Some(ToFace::View(View {
                    icon: pick(&ICONS, icon_word, &fields["icon"])?,
                    status: status.to_string(),
                    allow: pick(&ALLOWS, allow_word, &fields["allow"])?,
                    away: pick(&ALLOWS, allow_word, &fields["away"])?,
                    line: AwayLine::read(fields["line"].as_str()?, fields["until"].as_u64()?)?,
                    last: crate::away::Last {
                        at: fields["last_at"].as_u64()?,
                        s: fields["last_s"].as_u64()?,
                        ctl: fields["last_ctl"].as_bool()?,
                    },
                    end_lock: pick(&ALLOWS, allow_word, &fields["end_lock"])?,
                    n: fields["n"].as_u64()?,
                    next_sleep: fields["next_sleep"].as_u64()?,
                    next_wake: fields["next_wake"].as_u64()?,
                    #[cfg(feature = "dev")]
                    locked: fields["locked"].as_bool()?,
                }))
            }
            "notice" => Some(ToFace::Notice(pick(&KINDS, NoticeKind::word, &only(fields, &["k"])?["k"])?)),
            "lock" => plain(ToFace::Lock),
            "alive" => plain(ToFace::Alive),
            "suspend" => plain(ToFace::Suspend),
            #[cfg(feature = "dev")]
            "dev_press" => Some(ToFace::DevPress(pick(&ITEMS, Item::word, &only(fields, &["m"])?["m"])?)),
            #[cfg(feature = "dev")]
            "dev_freeze" => plain(ToFace::DevFreeze),
            #[cfg(feature = "dev")]
            "dev_flood" => plain(ToFace::DevFlood),
            #[cfg(feature = "dev")]
            "dev_late" => plain(ToFace::DevLate),
            #[cfg(feature = "dev")]
            "dev_close" => plain(ToFace::DevClose),
            _ => None,
        }
    }
}

/// The lock and session notices the face's window hears from Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionNews {
    /// The PC locked.
    Locked,
    /// The PC unlocked.
    Unlocked,
    /// The PC woke from sleep.
    Resumed,
    /// The owner is signing out, or Windows is shutting down. Any program of the owner's can tell the
    /// window so too: with a core it ends that face only.
    End,
    /// Windows' session was disconnected, taken over by Remote Desktop, left by it, or signed out.
    Away,
}

const NEWS: [SessionNews; 5] = [SessionNews::Locked, SessionNews::Unlocked, SessionNews::Resumed, SessionNews::End, SessionNews::Away];

impl SessionNews {
    fn word(self) -> &'static str {
        match self {
            SessionNews::Locked => "lock",
            SessionNews::Unlocked => "unlock",
            SessionNews::Resumed => "resumed",
            SessionNews::End => "end",
            SessionNews::Away => "away",
        }
    }
}

/// From the face to the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FromFace {
    /// Stop control: ends the grant, viewing goes on.
    StopControl,
    StopWatching,
    /// Allow control unticked.
    AllowOff,
    /// Stop RigWake Screen. In one process it is Quit, as in helper 0.2.0.
    Sleep,
    /// Something outside asked the face's window to close. It ends that face only: the core stays
    /// awake and starts a new one, and control waits for its red icon.
    Close,
    /// A click on Allow control while it is unticked. It only asks: the core opens the ask. It
    /// gives nothing by itself.
    AllowAsk,
    /// The face now shows this icon, from the view of this number.
    Shown(Icon, u64),
    /// What Windows told the face's window.
    Session(SessionNews),
    /// The face's window answers the core's ask for a sign of life.
    Alive,
    /// Stage 3: a click on Allow away from home while it is unticked. It only asks: the core opens
    /// the ask. It gives nothing by itself.
    AwayAsk,
    /// Stage 3: Allow away from home unticked. Taking away needs nothing (rule 9).
    AwayOff,
    /// A click on Lock the PC after away control while it is ticked. It only asks: the core opens
    /// the ask. It unticks nothing by itself.
    EndLockAsk,
    /// Lock the PC after away control ticked again. It gives the phone nothing, so it needs no ask.
    EndLockOn,
    /// "Clear the timer": what the phone set for later is taken back. It needs no ask.
    TimerClear,
    /// The call `suspend` asked for came back: 0, the PC slept; else Windows' number, and it stays
    /// on. For the log only.
    Suspended(u32),
    /// Development build: the menu's drop of the link, for this many seconds.
    #[cfg(feature = "dev")]
    DevDrop(u64),
    /// Development build: the menu's Pretend the PC is locked, set to this.
    #[cfg(feature = "dev")]
    DevLocked(bool),
}

impl Message for FromFace {
    const WAY: Way = Way::FaceToCore;

    fn word(&self) -> &'static str {
        match self {
            FromFace::StopControl => "stop_control",
            FromFace::StopWatching => "stop_watching",
            FromFace::AllowOff => "allow_off",
            FromFace::Sleep => "sleep",
            FromFace::Close => "close",
            FromFace::AllowAsk => "allow_ask",
            FromFace::Shown(..) => "shown",
            FromFace::Session(_) => "session",
            FromFace::Alive => "alive",
            FromFace::AwayAsk => "away_ask",
            FromFace::AwayOff => "away_off",
            FromFace::EndLockAsk => "end_lock_ask",
            FromFace::EndLockOn => "end_lock_on",
            FromFace::TimerClear => "timer_clear",
            FromFace::Suspended(_) => "suspended",
            #[cfg(feature = "dev")]
            FromFace::DevDrop(_) => "dev_drop",
            #[cfg(feature = "dev")]
            FromFace::DevLocked(_) => "dev_locked",
        }
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        match self {
            FromFace::StopControl
            | FromFace::StopWatching
            | FromFace::AllowOff
            | FromFace::Sleep
            | FromFace::Close
            | FromFace::AllowAsk
            | FromFace::Alive
            | FromFace::AwayAsk
            | FromFace::AwayOff
            | FromFace::EndLockAsk
            | FromFace::EndLockOn
            | FromFace::TimerClear => vec![],
            FromFace::Suspended(err) => vec![("err", (*err).into())],
            FromFace::Shown(icon, n) => vec![("icon", icon_word(*icon).into()), ("n", (*n).into())],
            FromFace::Session(news) => vec![("what", news.word().into())],
            #[cfg(feature = "dev")]
            FromFace::DevDrop(seconds) => vec![("s", (*seconds).into())],
            #[cfg(feature = "dev")]
            FromFace::DevLocked(on) => vec![("on", (*on).into())],
        }
    }

    fn read(word: &str, fields: &Map<String, Value>) -> Option<FromFace> {
        let plain = |said: FromFace| only(fields, &[]).map(|_| said);
        match word {
            "stop_control" => plain(FromFace::StopControl),
            "stop_watching" => plain(FromFace::StopWatching),
            "allow_off" => plain(FromFace::AllowOff),
            "sleep" => plain(FromFace::Sleep),
            "close" => plain(FromFace::Close),
            "allow_ask" => plain(FromFace::AllowAsk),
            "shown" => {
                let fields = only(fields, &["icon", "n"])?;
                Some(FromFace::Shown(pick(&ICONS, icon_word, &fields["icon"])?, fields["n"].as_u64()?))
            }
            "session" => Some(FromFace::Session(pick(&NEWS, SessionNews::word, &only(fields, &["what"])?["what"])?)),
            "alive" => plain(FromFace::Alive),
            "away_ask" => plain(FromFace::AwayAsk),
            "away_off" => plain(FromFace::AwayOff),
            "end_lock_ask" => plain(FromFace::EndLockAsk),
            "end_lock_on" => plain(FromFace::EndLockOn),
            "timer_clear" => plain(FromFace::TimerClear),
            "suspended" => Some(FromFace::Suspended(u32::try_from(only(fields, &["err"])?["err"].as_u64()?).ok()?)),
            // As the test command's: 1 to 60 s.
            #[cfg(feature = "dev")]
            "dev_drop" => {
                let seconds = only(fields, &["s"])?["s"].as_u64().filter(|seconds| (1..=60).contains(seconds))?;
                Some(FromFace::DevDrop(seconds))
            }
            #[cfg(feature = "dev")]
            "dev_locked" => Some(FromFace::DevLocked(only(fields, &["on"])?["on"].as_bool()?)),
            _ => None,
        }
    }
}

/// Whether the face's message takes access away, so that it raises the stopped mark on the thread
/// that hears it, before the session hears: the five clicks (Stop control, Stop watching, Allow
/// control's untick, Stop RigWake Screen, and stage 3's untick of Allow away from home, rule 9),
/// and Windows' lock and the session ending or going away, as the tray's thread does for them today.
/// A close asked of the face's window and the session ending stop input as early, by a mark of their
/// own (`raise_if_stop`). Every message is sorted here, with no catch-all.
pub fn raises_stop(said: &FromFace) -> bool {
    match said {
        FromFace::StopControl | FromFace::StopWatching | FromFace::AllowOff | FromFace::Sleep | FromFace::Close => true,
        FromFace::AwayOff => true,
        FromFace::Session(SessionNews::Locked | SessionNews::End | SessionNews::Away) => true,
        FromFace::Session(SessionNews::Unlocked | SessionNews::Resumed) => false,
        // Both only ask.
        FromFace::AllowAsk | FromFace::AwayAsk => false,
        // The lock at the end: its untick only asks, and its tick changes nothing of a grant.
        FromFace::EndLockAsk | FromFace::EndLockOn => false,
        // The Timer's two: neither touches what the phone may do now.
        FromFace::TimerClear | FromFace::Suspended(_) => false,
        FromFace::Shown(..) | FromFace::Alive => false,
        // The session's thread raises the mark for the pretend lock, as for a real one.
        #[cfg(feature = "dev")]
        FromFace::DevDrop(_) | FromFace::DevLocked(_) => false,
    }
}

/// Whether the message is the end of the face that says it, and of that face only: a close asked of its
/// window, or Windows' session end told to it. Any program of the owner's can send a window either one,
/// so neither may end more than the face (Stop 2, and step 3's security review, S1). At a real
/// session end the core's own reads end the grant: the sign-in screen, or another account.
fn ends_its_face(said: &FromFace) -> bool {
    matches!(said, FromFace::Close | FromFace::Session(SessionNews::End))
}

/// Raises the stopped mark when face `face`'s message takes access away, and says whether it did.
/// Called on the thread that heard it, before the message is passed on. The face's own end
/// (`ends_its_face`) raises the close mark to that face's number and leaves the grant's: from then on
/// nothing is injected, and control can come back once the session has dealt with that face's end and
/// the new face shows red.
pub fn raise_if_stop(kill: &KillSwitch, face: u64, said: &FromFace) -> bool {
    let stop = raises_stop(said);
    if ends_its_face(said) {
        kill.close_face(face);
    } else if stop {
        kill.raise();
    }
    stop
}

/// The bond's 6 digits, for the code question only. Like the code itself, Debug doesn't show them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Digits([u8; 6]);

impl Digits {
    /// The digits of `code`, leading zeros kept.
    pub fn of(code: bond::Code) -> Digits {
        let mut digits = [b'0'; 6];
        for (place, digit) in digits.iter_mut().zip(code.digits().bytes()) {
            *place = digit;
        }
        Digits(digits)
    }

    /// Stage 3: the away code's digits, for the code window only (reading 7). The code holds six
    /// ASCII digits only, so they are copied as they are.
    pub fn of_away(code: &crate::away::AwayCode) -> Digits {
        Digits(*code.digits())
    }

    /// The digits as text: "048213".
    pub fn text(&self) -> &str {
        // Only ASCII digits are ever kept.
        std::str::from_utf8(&self.0).unwrap_or("")
    }

    /// Exactly six ASCII digits, or None.
    fn read(text: &str) -> Option<Digits> {
        let bytes: [u8; 6] = text.as_bytes().try_into().ok()?;
        bytes.iter().all(u8::is_ascii_digit).then_some(Digits(bytes))
    }
}

impl fmt::Debug for Digits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Digits").finish_non_exhaustive()
    }
}

/// The ask's questions: full access's two, stage 3's two, and the untick of the lock at the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// Allow control: "Let the paired phone control this PC?"
    Allow,
    /// The bond's code: the 6 digits, Matches, Doesn't match. `again` as stage 2's code window
    /// has it.
    Code { digits: Digits, again: bool },
    /// Stage 3: "Allow this phone to connect from outside your home?", with three buttons for how
    /// long and Cancel.
    Away,
    /// Stage 3: the away code, painted, with one button, Done.
    AwayCode { digits: Digits },
    /// "Stop locking the PC after away control?", with Don't lock and Cancel.
    EndLock,
}

/// One of the ask's buttons: the judge's dead time is each button's own, and in the development
/// build a pretend click names one. Yes is Allow control, Matches, Done and Don't lock; No is Cancel
/// and Doesn't match; Day, Week and Open are the away question's 1 day, 1 week and Until I untick it.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Yes,
    No,
    Day,
    Week,
    Open,
}

#[cfg(feature = "dev")]
const BUTTONS: [Button; 5] = [Button::Yes, Button::No, Button::Day, Button::Week, Button::Open];

#[cfg(any(feature = "dev", feature = "inject"))]
impl Button {
    /// Its word, as the development build's pretend click names it.
    #[cfg(feature = "dev")]
    pub fn word(self) -> &'static str {
        match self {
            Button::Yes => "yes",
            Button::No => "no",
            Button::Day => "day",
            Button::Week => "week",
            Button::Open => "open",
        }
    }

    /// The ask's answer when it is clicked.
    pub fn answer(self) -> FromAsk {
        match self {
            Button::Yes => FromAsk::Yes,
            Button::No => FromAsk::No,
            Button::Day => FromAsk::Day,
            Button::Week => FromAsk::Week,
            Button::Open => FromAsk::Open,
        }
    }
}

/// The buttons of `question`, in the order they are read: left to right, then the next row.
#[cfg(any(feature = "dev", feature = "inject"))]
pub fn buttons(question: Question) -> &'static [Button] {
    match question {
        Question::Allow | Question::Code { .. } | Question::EndLock => &[Button::No, Button::Yes],
        Question::Away => &[Button::Day, Button::Week, Button::Open, Button::No],
        Question::AwayCode { .. } => &[Button::Yes],
    }
}

/// From the core to the ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToAsk {
    /// Ask this.
    Ask(Question),
    /// Development build: act as if the owner clicked this button.
    #[cfg(feature = "dev")]
    DevClick(Button),
}

impl Message for ToAsk {
    const WAY: Way = Way::CoreToAsk;

    fn word(&self) -> &'static str {
        match self {
            ToAsk::Ask(_) => "ask",
            #[cfg(feature = "dev")]
            ToAsk::DevClick(_) => "dev_click",
        }
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        match self {
            ToAsk::Ask(Question::Allow) => vec![("q", "allow".into())],
            ToAsk::Ask(Question::Code { digits, again }) => {
                vec![("q", "code".into()), ("digits", digits.text().into()), ("again", (*again).into())]
            }
            ToAsk::Ask(Question::Away) => vec![("q", "away".into())],
            ToAsk::Ask(Question::AwayCode { digits }) => vec![("q", "away_code".into()), ("digits", digits.text().into())],
            ToAsk::Ask(Question::EndLock) => vec![("q", "end_lock".into())],
            #[cfg(feature = "dev")]
            ToAsk::DevClick(button) => vec![("b", button.word().into())],
        }
    }

    fn read(word: &str, fields: &Map<String, Value>) -> Option<ToAsk> {
        match word {
            "ask" => match fields.get("q")?.as_str()? {
                "allow" => only(fields, &["q"]).map(|_| ToAsk::Ask(Question::Allow)),
                "code" => {
                    let fields = only(fields, &["q", "digits", "again"])?;
                    let digits = Digits::read(fields["digits"].as_str()?)?;
                    Some(ToAsk::Ask(Question::Code { digits, again: fields["again"].as_bool()? }))
                }
                "away" => only(fields, &["q"]).map(|_| ToAsk::Ask(Question::Away)),
                "away_code" => {
                    let fields = only(fields, &["q", "digits"])?;
                    Some(ToAsk::Ask(Question::AwayCode { digits: Digits::read(fields["digits"].as_str()?)? }))
                }
                "end_lock" => only(fields, &["q"]).map(|_| ToAsk::Ask(Question::EndLock)),
                _ => None,
            },
            #[cfg(feature = "dev")]
            "dev_click" => Some(ToAsk::DevClick(pick(&BUTTONS, Button::word, &only(fields, &["b"])?["b"])?)),
            _ => None,
        }
    }
}

/// From the ask to the core: the click, the close, or that it is up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FromAsk {
    Yes,
    No,
    /// Stage 3: the away question's 1 day, 1 week and Until I untick it.
    Day,
    Week,
    Open,
    Closed,
    /// The window is up: how it is hidden from capture, and whether the ask runs at high. A window
    /// Windows wouldn't hide is never shown, so it never says this. The development build's
    /// stand-in has no window.
    Shown { hidden: bond::Hidden, high: bool },
}

const HIDDEN: [bond::Hidden; 3] = [bond::Hidden::Exclude, bond::Hidden::Monitor, bond::Hidden::NoWindow];

/// The development build's stand-in's `shown`: it has no window, and claims no high level.
#[cfg(feature = "dev")]
pub const STAND_IN_SHOWN: FromAsk = FromAsk::Shown { hidden: bond::Hidden::NoWindow, high: false };

impl Message for FromAsk {
    const WAY: Way = Way::AskToCore;

    fn word(&self) -> &'static str {
        match self {
            FromAsk::Yes => "yes",
            FromAsk::No => "no",
            FromAsk::Day => "day",
            FromAsk::Week => "week",
            FromAsk::Open => "open",
            FromAsk::Closed => "closed",
            FromAsk::Shown { .. } => "shown",
        }
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        match self {
            FromAsk::Shown { hidden, high } => vec![("hidden", hidden.word().into()), ("high", (*high).into())],
            _ => vec![],
        }
    }

    fn read(word: &str, fields: &Map<String, Value>) -> Option<FromAsk> {
        if word == "shown" {
            let fields = only(fields, &["hidden", "high"])?;
            return Some(FromAsk::Shown { hidden: pick(&HIDDEN, bond::Hidden::word, &fields["hidden"])?, high: fields["high"].as_bool()? });
        }
        only(fields, &[])?;
        match word {
            "yes" => Some(FromAsk::Yes),
            "no" => Some(FromAsk::No),
            "day" => Some(FromAsk::Day),
            "week" => Some(FromAsk::Week),
            "open" => Some(FromAsk::Open),
            "closed" => Some(FromAsk::Closed),
            _ => None,
        }
    }
}

/// Which asks' `shown` the core takes. The installed core's ask is the real window: it must be
/// hidden from capture (left out, or black) and run at high. The development core's is the
/// stand-in, which has no window.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShownRule {
    Window,
    StandIn,
}

/// This build's rule.
#[cfg(any(feature = "dev", feature = "inject"))]
pub const SHOWN_RULE: ShownRule = if cfg!(feature = "dev") { ShownRule::StandIn } else { ShownRule::Window };

#[cfg(any(feature = "dev", feature = "inject"))]
impl ShownRule {
    /// Whether an ask that says it is up this way may be asked at all. False: the core closes it
    /// and counts no answer from it.
    pub fn takes(self, hidden: bond::Hidden, high: bool) -> bool {
        match self {
            ShownRule::Window => high && matches!(hidden, bond::Hidden::Exclude | bond::Hidden::Monitor),
            ShownRule::StandIn => hidden == bond::Hidden::NoWindow,
        }
    }
}

/// How long a face's ends are counted: a third inside it ends the grant.
#[cfg(any(feature = "dev", feature = "inject"))]
pub const FACE_ENDS_WINDOW: Duration = Duration::from_secs(60);
/// The ends inside the window that a face is started again at once after, the third included.
#[cfg(any(feature = "dev", feature = "inject"))]
pub const FACE_ENDS_MOST: usize = 3;
/// After more ends than that inside the window, a face is started no sooner than this after the
/// last end, so a face that can't start is not started over and over.
#[cfg(any(feature = "dev", feature = "inject"))]
pub const FACE_RETRY: Duration = Duration::from_secs(10);

/// What the core does after a face's end.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FaceEnd {
    /// The third end inside a minute, or a later one: the grant ends.
    pub third: bool,
    /// When the next face is started.
    pub start_at: Instant,
}

/// The count of a face's ends, for the split build's rules: a face that ends is started again at
/// once, and the third end inside a minute ends the grant.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Default)]
pub struct FaceEnds(VecDeque<Instant>);

#[cfg(any(feature = "dev", feature = "inject"))]
impl FaceEnds {
    /// A face ended at `at` (counted by the caller once for each face).
    pub fn ended(&mut self, at: Instant) -> FaceEnd {
        while self.0.front().is_some_and(|end| at.saturating_duration_since(*end) >= FACE_ENDS_WINDOW) {
            self.0.pop_front();
        }
        self.0.push_back(at);
        let count = self.0.len();
        let start_at = if count <= FACE_ENDS_MOST { at } else { at + FACE_RETRY };
        FaceEnd { third: count >= FACE_ENDS_MOST, start_at }
    }
}

// ---- What a part may say to the core: step 1's point 2.1 -----------------------------------------
//
// A part runs with the user's rights, so a normal program can make it say anything, as fast as it
// likes. The core reads at most `LINES_A_SECOND` lines from each part in any second: one more ends
// that pipe as a bad line does, unread. And what it read waits for the session thread in a queue of
// a fixed size: a part whose queue is full has ended too.

/// The most lines the core reads from one part in any second.
#[cfg(any(feature = "dev", feature = "inject"))]
pub const LINES_A_SECOND: usize = 20;

/// The count of one part's lines in the last second.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Default)]
pub struct LineCap(VecDeque<Instant>);

#[cfg(any(feature = "dev", feature = "inject"))]
impl LineCap {
    /// A line came at `now`: true if it may be read, false if it is one more than the cap in the
    /// second up to `now`. A line refused is not counted.
    pub fn take(&mut self, now: Instant) -> bool {
        while self.0.front().is_some_and(|at| now.saturating_duration_since(*at) >= Duration::from_secs(1)) {
            self.0.pop_front();
        }
        if self.0.len() >= LINES_A_SECOND {
            return false;
        }
        self.0.push_back(now);
        true
    }
}

/// The queue from one part to the session thread: at most `most` of its messages wait there at a
/// time. Each message holds a `Place` until the session thread takes it off its inbox.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone)]
pub struct PartQueue {
    held: Arc<AtomicUsize>,
    most: usize,
}

/// One message's place in a part's queue, given back when it goes.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug)]
pub struct Place(Arc<AtomicUsize>);

#[cfg(any(feature = "dev", feature = "inject"))]
impl PartQueue {
    pub fn new(most: usize) -> PartQueue {
        PartQueue { held: Arc::new(AtomicUsize::new(0)), most }
    }

    /// A place for one more message, or None when the queue is full.
    pub fn take(&self) -> Option<Place> {
        let most = self.most;
        self.held.try_update(Ordering::AcqRel, Ordering::Acquire, |held| (held < most).then_some(held + 1)).ok()?;
        Some(Place(Arc::clone(&self.held)))
    }

    /// How many places are held now.
    pub fn held(&self) -> usize {
        self.held.load(Ordering::Acquire)
    }
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What the core's reader of a face's pipe does with one line.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug)]
pub enum FaceLine {
    /// A sign of life: the reader keeps its time. It takes no place.
    Alive,
    /// Nothing: a face's unlock that the core's own read does not believe.
    Skip,
    /// Hand it to the session thread in this place. A stop has raised the stopped mark already.
    Pass(FromFace, Place),
    /// The pipe is done: read no more. `stop`, a stop in the last line, and then, when `untick`,
    /// Allow control's untick (`FromFace::AllowOff`) are handed on with no place, the mark raised
    /// already.
    End { stop: Option<FromFace>, untick: bool },
}

/// The core's reader of one face's pipe: step 1's point 2.1, and step 2's security review, finding
/// 3. Each line is read as the face's words, at most `LINES_A_SECOND` a second, and each message
/// takes a place in the face's queue; a bad line, one more than the cap, or a full queue ends the
/// pipe, and so does the core's end of the face. But a stop is never lost to any of them: the line
/// that ends the pipe is still read for a stop (`raises_stop`), whose mark goes up on this thread and
/// which is handed on with no place. That costs one line at most, as nothing is read after it. And a
/// face that misbehaves (a bad line, the cap, a full queue) takes access away as Allow control's
/// untick does, so that what a flood hid can't be undone by the phone asking again. The core's own
/// end of a face is no misbehaving: it unticks nothing. Nor is a close asked of the face's window, or
/// Windows' session end.
/// Pure: the caller reads the pipe and sends the notes.
#[cfg(any(feature = "dev", feature = "inject"))]
pub struct FaceReader {
    /// The face's number, for its close mark.
    face: u64,
    read: Reader<FromFace>,
    cap: LineCap,
    queue: PartQueue,
    done: bool,
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl FaceReader {
    pub fn new(face: u64, queue: PartQueue) -> FaceReader {
        FaceReader { face, read: Reader::new(), cap: LineCap::default(), queue, done: false }
    }

    /// One line `text` from the face, at `now`. `over`: the core is ending this face. `believed`
    /// says whether the core takes a message as it is (a face's unlock only when its own read
    /// agrees).
    pub fn line(&mut self, text: &str, now: Instant, over: bool, kill: &KillSwitch, believed: &dyn Fn(&FromFace) -> bool) -> FaceLine {
        if self.done {
            return FaceLine::End { stop: None, untick: false };
        }
        // The face's end, or one line more than the cap: the pipe ends here, read only for a stop.
        if over || !self.cap.take(now) {
            let stop = self.read.read(text).ok().filter(raises_stop);
            return self.end(stop, !over, kill);
        }
        let Ok(said) = self.read.read(text) else {
            return self.end(None, true, kill);
        };
        if said == FromFace::Alive {
            return FaceLine::Alive;
        }
        if !believed(&said) {
            return FaceLine::Skip;
        }
        let stop = raise_if_stop(kill, self.face, &said);
        match self.queue.take() {
            Some(place) => FaceLine::Pass(said, place),
            None => self.end(stop.then_some(said), true, kill),
        }
    }

    /// The pipe itself stopped on a bad line (over `MOST` bytes, or not text): the face misbehaved.
    pub fn bad_line(&mut self, kill: &KillSwitch) -> FaceLine {
        if self.done {
            return FaceLine::End { stop: None, untick: false };
        }
        self.end(None, true, kill)
    }

    /// The pipe ends here: a stop in its last line, and the untick when the face misbehaved. Either
    /// raises its mark at once.
    fn end(&mut self, stop: Option<FromFace>, untick: bool, kill: &KillSwitch) -> FaceLine {
        self.done = true;
        if let Some(said) = &stop {
            raise_if_stop(kill, self.face, said);
        }
        if untick {
            kill.raise();
        }
        FaceLine::End { stop, untick }
    }
}

// ---- The face's life in the core: step 1's points 2.3, 2.4 and 2.9 ------------------------------
//
// The core asks the face for a sign of life each second, and a face silent for 2 s has ended: the
// core ends it and counts that once. Each view the core sends has a number; the face's `shown`
// gives it back, and only the answer to the newest view counts. A face that ends is started
// again, but after six ends inside ten minutes none is started until the owner acts: `wake now`,
// or a new sign-in, which starts a new core. No stop depends on any of this: the stop key is
// heard by its own thread in the core.

/// How often the core asks the face for a sign of life.
#[cfg(any(feature = "dev", feature = "inject"))]
pub const ALIVE_EVERY: Duration = Duration::from_secs(1);
/// A face with no sign of life for this long has ended.
#[cfg(any(feature = "dev", feature = "inject"))]
pub const ALIVE_MOST: Duration = Duration::from_secs(2);
/// The ends inside `FACE_HOLD_WINDOW` after which no face is started until the owner acts.
#[cfg(any(feature = "dev", feature = "inject"))]
pub const FACE_HOLD_ENDS: usize = 6;
#[cfg(any(feature = "dev", feature = "inject"))]
pub const FACE_HOLD_WINDOW: Duration = Duration::from_secs(600);

/// What the core does with a line a face said.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaceHeard {
    /// The session hears it.
    Take(FromFace),
    /// The face that runs now answered an older view: for the log only.
    Old,
    /// Nothing: a sign of life, or what an ended face said that stops nothing.
    Drop,
}

/// The face that runs now, as the core counts it.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug)]
struct Running {
    face: u64,
    /// When the oldest ask for a sign of life that has no answer yet was sent. Counted from the
    /// asks the core sent, so a core that was busy and sent none never counts its face silent.
    asked: Option<Instant>,
    /// When it is next asked for one.
    ask_at: Instant,
    /// The newest view sent to it.
    view: Option<u64>,
}

/// The core's faces, as it counts them: which one runs, its sign of life and its newest view, its
/// ends, and when the next one starts. Pure: the caller starts and ends the programs.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug)]
pub struct FaceLife {
    running: Option<Running>,
    /// The newest face's number.
    newest: u64,
    /// The view numbers given so far.
    views: u64,
    /// The ends of the last minute, for step 1's rule.
    ends: FaceEnds,
    /// The ends of the last ten minutes, for the hold.
    long: VecDeque<Instant>,
    /// When the next face starts. None while one runs, asleep or held.
    start_at: Option<Instant>,
    /// After Stop RigWake Screen, until `wake now`.
    asleep: bool,
    /// After six ends inside ten minutes, until `wake now`.
    held: bool,
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl FaceLife {
    /// A new core: the first face is due at `now`.
    pub fn new(now: Instant) -> FaceLife {
        FaceLife {
            running: None,
            newest: 0,
            views: 0,
            ends: FaceEnds::default(),
            long: VecDeque::new(),
            start_at: Some(now),
            asleep: false,
            held: false,
        }
    }

    /// The face that runs now.
    pub fn running(&self) -> Option<u64> {
        self.running.as_ref().map(|running| running.face)
    }

    pub fn asleep(&self) -> bool {
        self.asleep
    }

    pub fn held(&self) -> bool {
        self.held
    }

    /// A face is due at `now`: its number, and from here it runs. A start that fails is its end.
    pub fn start_due(&mut self, now: Instant) -> Option<u64> {
        if self.running.is_some() || self.asleep || self.held || !self.start_at.is_some_and(|at| at <= now) {
            return None;
        }
        self.start_at = None;
        self.newest += 1;
        self.running = Some(Running { face: self.newest, asked: None, ask_at: now, view: None });
        Some(self.newest)
    }

    /// The face to ask for a sign of life at `now`, if it is time: at its start, then each second.
    pub fn alive_due(&mut self, now: Instant) -> Option<u64> {
        let running = self.running.as_mut().filter(|running| running.ask_at <= now)?;
        running.ask_at = now + ALIVE_EVERY;
        running.asked = running.asked.or(Some(now));
        Some(running.face)
    }

    /// The face that runs now, if an ask of `ALIVE_MOST` ago still has no answer at `now`.
    pub fn silent(&self, now: Instant) -> Option<u64> {
        self.running
            .as_ref()
            .filter(|running| running.asked.is_some_and(|asked| now >= asked + ALIVE_MOST))
            .map(|running| running.face)
    }

    /// The next view's number. It is the newest sent to the face that runs now.
    pub fn view(&mut self) -> u64 {
        self.views += 1;
        if let Some(running) = self.running.as_mut() {
            running.view = Some(self.views);
        }
        self.views
    }

    /// What the core does with `said`, from face `face`, read at `at`. A sign of life from the face
    /// that runs now answers every ask sent before it; its `shown` counts only for the newest view;
    /// one ended or closed is heard only when it stops something for the core.
    pub fn heard(&mut self, face: u64, said: FromFace, at: Instant) -> FaceHeard {
        let running = self.running.as_mut().filter(|running| running.face == face);
        match (said, running) {
            (FromFace::Alive, Some(running)) => {
                if running.asked.is_some_and(|asked| at >= asked) {
                    running.asked = None;
                }
                FaceHeard::Drop
            }
            (FromFace::Alive, None) => FaceHeard::Drop,
            (FromFace::Shown(_, n), Some(running)) if running.view == Some(n) => FaceHeard::Take(said),
            (FromFace::Shown(..), Some(_)) => FaceHeard::Old,
            (_, Some(_)) => FaceHeard::Take(said),
            // It ends that face only, and that one is over already.
            (said, None) if ends_its_face(&said) => FaceHeard::Drop,
            (_, None) if raises_stop(&said) => FaceHeard::Take(said),
            (_, None) => FaceHeard::Drop,
        }
    }

    /// Face `face` ended at `now`: counted, if it is the one that runs now. The next starts as
    /// step 1's rule says, or none until the owner acts after six ends inside ten minutes.
    pub fn ended(&mut self, face: u64, now: Instant) -> Option<FaceEnd> {
        if self.running() != Some(face) {
            return None;
        }
        self.running = None;
        let end = self.ends.ended(now);
        while self.long.front().is_some_and(|at| now.saturating_duration_since(*at) >= FACE_HOLD_WINDOW) {
            self.long.pop_front();
        }
        self.long.push_back(now);
        self.held = self.long.len() >= FACE_HOLD_ENDS;
        self.start_at = (!self.held).then_some(end.start_at);
        Some(end)
    }

    /// Stop RigWake Screen: the face that runs now goes, not counted, and none starts until the
    /// wake. Its number, or None with no face.
    pub fn closed(&mut self) -> Option<u64> {
        self.asleep = true;
        self.start_at = None;
        self.running.take().map(|running| running.face)
    }

    /// `wake now`: the sleep and the hold are over, and a face starts at `now` if none runs.
    pub fn wake(&mut self, now: Instant) {
        self.asleep = false;
        if self.held {
            self.held = false;
            self.long.clear();
        }
        if self.running.is_none() {
            self.start_at = Some(now);
        }
    }

    /// The soonest time something is due: a sign of life asked or missed, or a start.
    pub fn deadline(&self) -> Option<Instant> {
        match &self.running {
            Some(running) => Some(running.asked.map_or(running.ask_at, |asked| running.ask_at.min(asked + ALIVE_MOST))),
            None => self.start_at,
        }
    }
}

// ---- The ask's rules: the split build's -----------------------------------------------------------
//
// Design: "The ask window". Two sides keep them. The ask (`AskSide`, the development build's
// stand-in) keeps the owner's click: its buttons are dead for the first second, and it ends after
// one answer or its time. The core
// (`Asks`) is the judge of everything that gives access, since a part that lies must gain nothing:
// one question at a time, the Allow control question at most once in 10 s, none while a grant is
// live or being set up, one due off the normal desktop waits, and only the pipe made for the very
// question counts, with an answer that a click could have given. The code question keeps stage 2's
// times: its 2 minutes, and Matches greyed 2 s (5 s in a second window).

/// How long the Allow control question stays up with no answer.
#[cfg(any(feature = "dev", feature = "inject"))]
pub const ALLOW_WAIT: Duration = Duration::from_secs(60);
/// The Allow control question's buttons are dead for this long after it came up.
#[cfg(any(feature = "dev", feature = "inject"))]
pub const DEAD_TIME: Duration = Duration::from_secs(1);
/// At most one Allow control question in this time, counted from the later of the last one's start
/// and its end. A try that is refused never moves it on, so a flood of tries can't keep the owner
/// from asking.
#[cfg(any(feature = "dev", feature = "inject"))]
pub const ALLOW_AGAIN: Duration = Duration::from_secs(10);

/// Stage 3: how long the away code's window stays up with no click on Done (reading 7).
#[cfg(any(feature = "dev", feature = "inject"))]
pub const AWAY_CODE_WAIT: Duration = Duration::from_secs(120);

/// How long after `question` came up a click on `button` can't count yet. The away question's
/// buttons are dead as Allow control's are; so is Done, which gives nothing. A button that is not
/// on the question is never live (`buttons`): its time is the question's dead time, and it counts
/// for nothing in any case.
#[cfg(any(feature = "dev", feature = "inject"))]
pub fn dead_for(question: Question, button: Button) -> Duration {
    match (question, button) {
        (Question::Allow | Question::Away | Question::AwayCode { .. } | Question::EndLock, _) => DEAD_TIME,
        (Question::Code { again: false, .. }, Button::Yes) => bond::MATCHES_GREY,
        (Question::Code { again: true, .. }, Button::Yes) => bond::MATCHES_GREY_AGAIN,
        // Stage 2's Doesn't match is never greyed: it only takes access away.
        (Question::Code { .. }, Button::No) => Duration::ZERO,
        (Question::Code { .. }, Button::Day | Button::Week | Button::Open) => DEAD_TIME,
    }
}

/// How long `question` stays up with no answer.
#[cfg(any(feature = "dev", feature = "inject"))]
pub fn ask_time(question: Question) -> Duration {
    match question {
        Question::Allow | Question::Away | Question::EndLock => ALLOW_WAIT,
        Question::Code { .. } => bond::CODE_WAIT,
        Question::AwayCode { .. } => AWAY_CODE_WAIT,
    }
}

/// Whether `button` is on `question`'s window.
#[cfg(any(feature = "dev", feature = "inject"))]
pub fn has(question: Question, button: Button) -> bool {
    buttons(question).contains(&button)
}

/// What the ask does after something happened.
#[cfg(feature = "dev")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskDoes {
    /// Says this, and goes on.
    Say(FromAsk),
    /// Says this, its last word, and ends.
    Last(FromAsk),
    /// Ends, saying nothing.
    End,
    /// Nothing.
    Nothing,
}

/// The ask's own side: one question, the dead time of its buttons, and its time.
#[cfg(feature = "dev")]
#[derive(Debug, Default)]
pub struct AskSide {
    /// The question, and when it came up.
    up: Option<(Question, Instant)>,
    over: bool,
}

#[cfg(feature = "dev")]
impl AskSide {
    /// The core said `said` at `now`.
    pub fn heard(&mut self, said: ToAsk, now: Instant) -> AskDoes {
        if self.over {
            return AskDoes::End;
        }
        match (said, self.up) {
            (ToAsk::Ask(question), None) => {
                self.up = Some((question, now));
                AskDoes::Say(STAND_IN_SHOWN)
            }
            // One question to an ask: a second one is not asked, and the ask ends.
            (ToAsk::Ask(_), Some(_)) => self.last(FromAsk::Closed),
            // The core's first line was no question.
            (ToAsk::DevClick(_), None) => {
                self.over = true;
                AskDoes::End
            }
            (ToAsk::DevClick(button), Some((question, shown))) => {
                if now >= shown + ask_time(question) {
                    self.last(FromAsk::Closed)
                } else if !has(question, button) || now.saturating_duration_since(shown) < dead_for(question, button) {
                    // A button the window doesn't have is clicked nowhere.
                    AskDoes::Nothing
                } else {
                    self.last(button.answer())
                }
            }
        }
    }

    /// When the question's time is up. None before a question, and after the answer.
    pub fn deadline(&self) -> Option<Instant> {
        if self.over {
            return None;
        }
        self.up.map(|(question, shown)| shown + ask_time(question))
    }

    /// The clock: at its time the question closes with no answer.
    pub fn tick(&mut self, now: Instant) -> AskDoes {
        match self.deadline() {
            Some(at) if now >= at => self.last(FromAsk::Closed),
            _ => AskDoes::Nothing,
        }
    }

    fn last(&mut self, said: FromAsk) -> AskDoes {
        self.over = true;
        AskDoes::Last(said)
    }
}

/// What the core knows of the PC when it judges a question, read at that moment.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    /// A grant is live or being set up (`Control::granting`).
    pub granting: bool,
    /// Allow control is ticked.
    pub allow: bool,
    /// A bond is kept, so Allow control can be ticked.
    pub bonded: bool,
    /// The normal desktop shows: not locked, and no permission prompt.
    pub desktop: bool,
    /// Stage 3: Allow away from home is ticked.
    pub away: bool,
    /// Lock the PC after away control is ticked.
    pub end_lock: bool,
}

/// What the core is to do for its asks.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone, PartialEq)]
pub enum AskOut {
    /// Start ask `ask` and put this question to it, as its first line.
    Start { ask: u64, question: Question },
    /// Tell ask `ask`, the one that is up, this.
    Send { ask: u64, said: ToAsk },
    /// Ask `ask` is done: its pipe closes, and it ends.
    Close { ask: u64 },
    /// Hand the session this: Allow control's tick, the untick of the lock at the end, or the code
    /// question's news for the bond.
    Event(crate::session::Event),
    /// A line for the log: what happened, to which question, and why. Never the digits.
    Log { what: &'static str, q: &'static str, why: &'static str },
    /// The `ask` `shown` line: the question up, how its window is hidden, and whether it is at high.
    Shown { q: &'static str, hidden: bond::Hidden, high: bool },
    /// Stage 3: the owner answered the away question for this long. The core makes the code,
    /// writes both files with the switch still off, and puts the code question (`away_code`).
    /// Nothing is ticked yet.
    AwayGiven { until: crate::away::Until },
    /// Stage 3: the away code's window said it is up, hidden: the tick stands now, for this long.
    AwayShown { until: crate::away::Until },
    /// Stage 3: the away code's window was never up, or Windows wouldn't hide it: the code file
    /// goes, and the switch stays off.
    AwayNotShown,
}

/// A question as the core holds it: which, and for the code question its window and digits.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    Allow,
    Code { window: u64, digits: Digits, again: bool },
    Away,
    AwayCode { digits: Digits, until: crate::away::Until },
    EndLock,
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl Due {
    fn question(self) -> Question {
        match self {
            Due::Allow => Question::Allow,
            Due::Code { digits, again, .. } => Question::Code { digits, again },
            Due::Away => Question::Away,
            Due::AwayCode { digits, .. } => Question::AwayCode { digits },
            Due::EndLock => Question::EndLock,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Due::Allow => "allow",
            Due::Code { .. } => "code",
            Due::Away => "away",
            Due::AwayCode { .. } => "away_code",
            Due::EndLock => "end_lock",
        }
    }
}

/// How a question ended.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// The ask's yes, a click it could have been.
    Yes,
    /// Stage 3: one of the away question's three answers, a click it could have been.
    For(crate::away::Until),
    /// The ask's no.
    No,
    /// No answer: the ask's close, its end, its time, a stop at the PC, a grant, or an answer that
    /// could be no click. The word says which.
    Over(&'static str),
}

/// The question that is up.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug)]
struct Open {
    ask: u64,
    due: Due,
    /// When its `ask` went out.
    sent: Instant,
    /// The ask said it is up.
    shown: bool,
}

/// The core's judge of the asks.
#[cfg(any(feature = "dev", feature = "inject"))]
#[derive(Debug)]
pub struct Asks {
    /// The newest ask's number: each question gets an ask, and a pipe, of its own.
    newest: u64,
    open: Option<Open>,
    /// A question that waits for the normal desktop or for the one up, and when it came.
    waiting: Option<(Due, Instant)>,
    /// The later of the last Allow control question's start and end.
    allow_last: Option<Instant>,
    /// Stage 3: the same for the away question, which keeps the same 10 s.
    away_last: Option<Instant>,
    /// The same for the untick of the lock at the end.
    end_lock_last: Option<Instant>,
    /// Which asks' `shown` it takes.
    rule: ShownRule,
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl Default for Asks {
    /// The judge with this build's rule for `shown`.
    fn default() -> Asks {
        Asks::with_rule(SHOWN_RULE)
    }
}

#[cfg(any(feature = "dev", feature = "inject"))]
impl Asks {
    /// The judge with `rule` for `shown`: the tests judge the installed core's rule here too.
    pub fn with_rule(rule: ShownRule) -> Asks {
        Asks { newest: 0, open: None, waiting: None, allow_last: None, away_last: None, end_lock_last: None, rule }
    }

    /// Stage 3: the face's `away_ask` (the owner's click on the unticked Allow away from home, or a
    /// program driving the face). It only asks. Refused as Allow control's is: ticked already, no
    /// bond, a grant live or being set up, a question up or waiting, or one in the last 10 s.
    pub fn away(&mut self, now: Instant, facts: Facts) -> Vec<AskOut> {
        let refused = if facts.away {
            Some("ticked")
        } else if !facts.bonded {
            Some("no_bond")
        } else if facts.granting {
            Some("granting")
        } else if self.open.is_some() || self.waiting.is_some() {
            Some("busy")
        } else if self.away_last.is_some_and(|last| now < last + ALLOW_AGAIN) {
            Some("again")
        } else {
            None
        };
        if let Some(why) = refused {
            return vec![log("refused", Due::Away, why)];
        }
        self.away_last = Some(now);
        self.put(Due::Away, now, facts)
    }

    /// Stage 3: the away code's window, after the owner's answer for `until` and once the core has
    /// written both files. Never while a grant is live or being set up: then nothing is shown, and
    /// the files go.
    pub fn away_code(&mut self, digits: Digits, until: crate::away::Until, now: Instant, facts: Facts) -> Vec<AskOut> {
        let due = Due::AwayCode { digits, until };
        if facts.granting {
            return vec![log("refused", due, "granting"), AskOut::AwayNotShown];
        }
        self.put(due, now, facts)
    }

    /// The face's `allow_ask` (the owner's click on the unticked item, or a program driving the
    /// face). It only asks.
    pub fn allow(&mut self, now: Instant, facts: Facts) -> Vec<AskOut> {
        let refused = if facts.allow {
            Some("ticked")
        } else if !facts.bonded {
            Some("no_bond")
        } else if facts.granting {
            Some("granting")
        } else if self.open.is_some() || self.waiting.is_some() {
            Some("busy")
        } else if self.allow_last.is_some_and(|last| now < last + ALLOW_AGAIN) {
            Some("again")
        } else {
            None
        };
        if let Some(why) = refused {
            return vec![log("refused", Due::Allow, why)];
        }
        self.allow_last = Some(now);
        self.put(Due::Allow, now, facts)
    }

    /// The face's `end_lock_ask` (the owner's click on the ticked Lock the PC after away control, or
    /// a program driving the face). It only asks. Refused as Allow control's is, its tick the other
    /// way round: unticked already, no bond, a grant live or being set up, a question up or waiting,
    /// or one in the last 10 s.
    pub fn end_lock(&mut self, now: Instant, facts: Facts) -> Vec<AskOut> {
        let refused = if !facts.end_lock {
            Some("unticked")
        } else if !facts.bonded {
            Some("no_bond")
        } else if facts.granting {
            Some("granting")
        } else if self.open.is_some() || self.waiting.is_some() {
            Some("busy")
        } else if self.end_lock_last.is_some_and(|last| now < last + ALLOW_AGAIN) {
            Some("again")
        } else {
            None
        };
        if let Some(why) = refused {
            return vec![log("refused", Due::EndLock, why)];
        }
        self.end_lock_last = Some(now);
        self.put(Due::EndLock, now, facts)
    }

    /// The bond's code question for code window `window`. Never while a grant is live or being set
    /// up: then nothing is shown, and the bond gives its try back.
    pub fn code(&mut self, window: u64, digits: Digits, again: bool, now: Instant, facts: Facts) -> Vec<AskOut> {
        let due = Due::Code { window, digits, again };
        if facts.granting {
            return vec![log("refused", due, "granting"), not_shown(window)];
        }
        let mut out = Vec::new();
        // An Allow control, away or end lock question that waits gives way to it, and is let go; so
        // does the away code's window, whose files then go.
        match self.waiting {
            Some((Due::Allow, _)) => {
                self.waiting = None;
                self.allow_ended(now);
                out.push(log("dropped", Due::Allow, "code"));
            }
            Some((Due::Away, _)) => {
                self.waiting = None;
                self.away_ended(now);
                out.push(log("dropped", Due::Away, "code"));
            }
            Some((Due::EndLock, _)) => {
                self.waiting = None;
                self.end_lock_ended(now);
                out.push(log("dropped", Due::EndLock, "code"));
            }
            Some((waiting @ Due::AwayCode { .. }, _)) => {
                self.waiting = None;
                out.extend([log("dropped", waiting, "code"), AskOut::AwayNotShown]);
            }
            Some((Due::Code { .. }, _)) | None => {}
        }
        out.extend(self.put(due, now, facts));
        out
    }

    /// The bond closed its code question: its ask goes, and one that waits is let go. The bond
    /// knows already, so it hears nothing back.
    pub fn close_code(&mut self) -> Vec<AskOut> {
        if let Some((Due::Code { .. }, _)) = self.waiting {
            self.waiting = None;
        }
        if !self.open.as_ref().is_some_and(|open| matches!(open.due, Due::Code { .. })) {
            return Vec::new();
        }
        let Some(open) = self.open.take() else { return Vec::new() };
        vec![AskOut::Close { ask: open.ask }, log("over", open.due, "bond")]
    }

    /// The clock and the PC as they are now: the question up ends at its time, or when a grant
    /// comes; one that waits is put once the normal desktop shows and none is up, or let go.
    pub fn due(&mut self, now: Instant, facts: Facts) -> Vec<AskOut> {
        let mut out = Vec::new();
        if let Some(open) = &self.open {
            if now >= open.sent + ask_time(open.due.question()) {
                out.extend(self.end(Ending::Over("time"), now));
            } else if facts.granting {
                out.extend(self.end(Ending::Over("granting"), now));
            }
        }
        if let Some((due, came)) = self.waiting {
            // The Allow control, away and end lock questions: whether each one's tick stands already
            // as its yes would set it, and the word for that.
            let done = match due {
                Due::Allow => Some((facts.allow, "ticked")),
                Due::Away => Some((facts.away, "ticked")),
                Due::EndLock => Some((!facts.end_lock, "unticked")),
                Due::Code { .. } | Due::AwayCode { .. } => None,
            };
            let asked_gone = match done {
                None => None,
                Some(_) if facts.granting => Some("granting"),
                Some((true, why)) => Some(why),
                Some((false, _)) if now >= came + ALLOW_WAIT => Some("time"),
                Some((false, _)) => None,
            };
            if let Some(why) = asked_gone {
                self.waiting = None;
                match due {
                    Due::Away => self.away_ended(now),
                    Due::EndLock => self.end_lock_ended(now),
                    _ => self.allow_ended(now),
                }
                out.push(log("dropped", due, why));
            } else if let Due::Code { window, .. } = due
                && facts.granting
            {
                self.waiting = None;
                out.extend([log("refused", due, "granting"), not_shown(window)]);
            } else if let Due::AwayCode { .. } = due
                && (facts.granting || now >= came + AWAY_CODE_WAIT)
            {
                // Never shown: the files go, and the switch stays off.
                self.waiting = None;
                out.extend([log("dropped", due, if facts.granting { "granting" } else { "time" }), AskOut::AwayNotShown]);
            } else if self.open.is_none() && facts.desktop {
                self.waiting = None;
                out.extend(self.open_now(due, now));
            }
        }
        out
    }

    /// When `due` next has something to do: the time of the question up, or of an Allow control,
    /// away, away code or end lock question that waits.
    pub fn deadline(&self) -> Option<Instant> {
        let open = self.open.as_ref().map(|open| open.sent + ask_time(open.due.question()));
        let waiting = match self.waiting {
            Some((Due::Allow | Due::Away | Due::EndLock, came)) => Some(came + ALLOW_WAIT),
            Some((Due::AwayCode { .. }, came)) => Some(came + AWAY_CODE_WAIT),
            Some((Due::Code { .. }, _)) | None => None,
        };
        open.into_iter().chain(waiting).min()
    }

    /// Ask `ask` said `said` at `now`. Only the ask made for the question up is heard, and only its
    /// first answer; a yes counts only if a click could have given it: after the ask said it was up,
    /// after the button's dead time from the `ask`, inside the question's time, with the normal
    /// desktop showing and no grant live or being set up. Any other answer ends the question with
    /// nothing given. A `shown` the build's rule doesn't take (not hidden from capture, or not at
    /// high) ends it too, as never up: the code question's bond hears that nothing was shown, and the
    /// away code's files go. A click on a button the question's window doesn't have, as the away
    /// question's Yes, is no click: it gives nothing either. The away question's three answers are
    /// judged as a yes is; the away code's window ticks the switch at its `shown`, not at Done. The
    /// end lock question's yes needs the bond too: a new pairing starts ticked, and an old question
    /// must not untick it.
    pub fn said(&mut self, ask: u64, said: FromAsk, now: Instant, facts: Facts) -> Vec<AskOut> {
        use crate::away::Until;
        let rule = self.rule;
        let Some(open) = self.open.as_mut().filter(|open| open.ask == ask) else { return Vec::new() };
        let question = open.due.question();
        let late = now >= open.sent + ask_time(question);
        let clicked = match said {
            FromAsk::Yes => Some(Button::Yes),
            FromAsk::No => Some(Button::No),
            FromAsk::Day => Some(Button::Day),
            FromAsk::Week => Some(Button::Week),
            FromAsk::Open => Some(Button::Open),
            FromAsk::Closed | FromAsk::Shown { .. } => None,
        };
        let ending = match said {
            FromAsk::Shown { .. } if open.shown => return Vec::new(),
            FromAsk::Shown { hidden, high } if !rule.takes(hidden, high) => {
                Ending::Over(if high || rule == ShownRule::StandIn { "not_hidden" } else { "not_high" })
            }
            FromAsk::Shown { hidden, high } => {
                open.shown = true;
                let mut out = vec![AskOut::Shown { q: open.due.word(), hidden, high }];
                match open.due {
                    Due::Code { window, .. } => out.push(AskOut::Event(crate::session::Event::CodeShown { window, hidden: Some(hidden) })),
                    Due::AwayCode { until, .. } => out.push(AskOut::AwayShown { until }),
                    Due::Allow | Due::Away | Due::EndLock => {}
                }
                return out;
            }
            _ if clicked.is_some_and(|button| !has(question, button)) => Ending::Over("no_button"),
            FromAsk::Yes | FromAsk::Day | FromAsk::Week | FromAsk::Open => {
                let button = clicked.unwrap_or(Button::Yes);
                if !open.shown {
                    Ending::Over("unshown")
                } else if now < open.sent + dead_for(question, button) {
                    Ending::Over("too_soon")
                } else if late {
                    Ending::Over("late")
                } else if facts.granting {
                    Ending::Over("granting")
                } else if !facts.desktop {
                    Ending::Over("desktop")
                } else if open.due == Due::EndLock && !facts.bonded {
                    Ending::Over("no_bond")
                } else {
                    match said {
                        FromAsk::Day => Ending::For(Until::Day),
                        FromAsk::Week => Ending::For(Until::Week),
                        FromAsk::Open => Ending::For(Until::Open),
                        _ => Ending::Yes,
                    }
                }
            }
            FromAsk::No if !open.shown => Ending::Over("unshown"),
            FromAsk::No if late => Ending::Over("late"),
            FromAsk::No => Ending::No,
            FromAsk::Closed => Ending::Over("closed"),
        };
        self.end(ending, now)
    }

    /// Ask `ask`'s pipe ended, brought a bad line, or the ask couldn't start: as its close.
    pub fn ended(&mut self, ask: u64, now: Instant) -> Vec<AskOut> {
        if !self.open.as_ref().is_some_and(|open| open.ask == ask) {
            return Vec::new();
        }
        self.end(Ending::Over("gone"), now)
    }

    /// A stop at the PC: the question up ends, and one that waits is let go.
    pub fn stop(&mut self, now: Instant) -> Vec<AskOut> {
        let mut out = self.end(Ending::Over("stop"), now);
        if let Some((due, _)) = self.waiting.take() {
            out.push(log("dropped", due, "stop"));
            match due {
                Due::Allow => self.allow_ended(now),
                Due::Code { window, .. } => out.push(AskOut::Event(crate::session::Event::CodeAnswer { window, answer: crate::session::CodeAnswer::Closed })),
                Due::Away => self.away_ended(now),
                Due::EndLock => self.end_lock_ended(now),
                Due::AwayCode { .. } => out.push(AskOut::AwayNotShown),
            }
        }
        out
    }

    /// Development: a pretend click on `button`, for the ask that is up; with `code`, only at the
    /// code question (`bond matches` and `bond no`). The ask judges it as it would a real click.
    #[cfg(feature = "dev")]
    pub fn click(&self, button: Button, code: bool) -> Vec<AskOut> {
        match &self.open {
            Some(open) if !code || matches!(open.due, Due::Code { .. }) => vec![AskOut::Send { ask: open.ask, said: ToAsk::DevClick(button) }],
            Some(open) => vec![log("no_click", open.due, "other")],
            None => vec![AskOut::Log { what: "no_click", q: "none", why: "none" }],
        }
    }

    /// Puts `due` now, or keeps it waiting for the normal desktop or the question up.
    fn put(&mut self, due: Due, now: Instant, facts: Facts) -> Vec<AskOut> {
        if self.open.is_some() || !facts.desktop {
            self.waiting = Some((due, now));
            return vec![log("waits", due, if facts.desktop { "busy" } else { "desktop" })];
        }
        self.open_now(due, now)
    }

    fn open_now(&mut self, due: Due, now: Instant) -> Vec<AskOut> {
        self.newest += 1;
        let ask = self.newest;
        self.open = Some(Open { ask, due, sent: now, shown: false });
        vec![AskOut::Start { ask, question: due.question() }, log("put", due, "asked")]
    }

    /// The question up ends this way: its ask is closed, and the session hears what it gave.
    fn end(&mut self, ending: Ending, now: Instant) -> Vec<AskOut> {
        use crate::session::{CodeAnswer, Event};
        let Some(open) = self.open.take() else { return Vec::new() };
        let mut out = vec![AskOut::Close { ask: open.ask }];
        let why = match ending {
            Ending::Yes => "yes",
            Ending::For(until) => until.word(),
            Ending::No => "no",
            Ending::Over(why) => why,
        };
        out.push(log("over", open.due, why));
        match open.due {
            Due::Allow => {
                self.allow_ended(now);
                if ending == Ending::Yes {
                    out.push(AskOut::Event(Event::AllowControl { on: true }));
                }
            }
            Due::EndLock => {
                self.end_lock_ended(now);
                if ending == Ending::Yes {
                    out.push(AskOut::Event(Event::EndLock { on: false, by: "ask" }));
                }
            }
            // Only one of the three answers gives, and only the code: the tick waits for its window.
            Due::Away => {
                self.away_ended(now);
                if let Ending::For(until) = ending {
                    out.push(AskOut::AwayGiven { until });
                }
            }
            // Shown, the tick stands already: Done, the close box or the time give and take nothing.
            // Never shown: the files go.
            Due::AwayCode { .. } => {
                if !open.shown {
                    out.push(AskOut::AwayNotShown);
                }
            }
            Due::Code { window, .. } => out.push(match ending {
                Ending::Yes => AskOut::Event(Event::CodeAnswer { window, answer: CodeAnswer::Matches }),
                Ending::No => AskOut::Event(Event::CodeAnswer { window, answer: CodeAnswer::Mismatch }),
                // Never up: nothing was shown, and the bond gives its try back. A stop at the PC or
                // the time count as the close box.
                Ending::Over(why) if !open.shown && why != "stop" && why != "time" => not_shown(window),
                Ending::Over(_) | Ending::For(_) => AskOut::Event(Event::CodeAnswer { window, answer: CodeAnswer::Closed }),
            }),
        }
        out
    }

    /// An Allow control question ended at `now`: the next waits 10 s from here.
    fn allow_ended(&mut self, now: Instant) {
        self.allow_last = Some(self.allow_last.map_or(now, |last| last.max(now)));
    }

    /// An away question ended at `now`: the next waits 10 s from here.
    fn away_ended(&mut self, now: Instant) {
        self.away_last = Some(self.away_last.map_or(now, |last| last.max(now)));
    }

    /// An end lock question ended at `now`: the next waits 10 s from here.
    fn end_lock_ended(&mut self, now: Instant) {
        self.end_lock_last = Some(self.end_lock_last.map_or(now, |last| last.max(now)));
    }
}

/// The code window's news when nothing was shown.
#[cfg(any(feature = "dev", feature = "inject"))]
fn not_shown(window: u64) -> AskOut {
    AskOut::Event(crate::session::Event::CodeShown { window, hidden: None })
}

#[cfg(any(feature = "dev", feature = "inject"))]
fn log(what: &'static str, due: Due, why: &'static str) -> AskOut {
    AskOut::Log { what, q: due.word(), why }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Debug;

    use crate::bond::Code;

    const ICONS: [Icon; 6] = [Icon::NotPaired, Icon::Idle, Icon::Watching, Icon::Paused, Icon::Error, Icon::Controlled];
    const ALLOWS: [AllowItem; 4] = [AllowItem::Absent, AllowItem::NoBond, AllowItem::Off, AllowItem::On];
    const WAYS: [Way; 4] = [Way::CoreToFace, Way::FaceToCore, Way::CoreToAsk, Way::AskToCore];

    /// A made-up code: "048221".
    fn digits() -> Digits {
        let mut t = [0u8; 32];
        t[2] = 0xbc;
        t[3] = 0x5d;
        Digits::of(Code::of(&t))
    }

    /// A made-up away code: "482913".
    fn away_digits() -> Digits {
        Digits::of_away(&crate::away::AwayCode::read(b"482913").expect("a code"))
    }

    /// One of every message the core says to the face.
    fn to_face() -> Vec<ToFace> {
        let mut all = Vec::new();
        for icon in ICONS {
            for allow in ALLOWS {
                all.push(ToFace::View(View::new(icon, "Phone in control since 14:02", allow)));
            }
        }
        // Stage 3: Allow away from home in its four ways, and the second line in each of its kinds.
        for away in ALLOWS {
            for line in [AwayLine::None, AwayLine::PortTaken, AwayLine::Until(0), AwayLine::Until(u64::MAX)] {
                all.push(ToFace::View(View { away, line, ..View::new(Icon::Idle, "Ready", AllowItem::Off) }));
            }
        }
        // Lock the PC after away control, as it shows.
        for end_lock in ALLOWS {
            all.push(ToFace::View(View { end_lock, ..View::new(Icon::Idle, "Ready", AllowItem::Off) }));
        }
        // Part G: the last away session, with control and without.
        for ctl in [false, true] {
            let last = crate::away::Last { at: 1_800_000_000, s: 754, ctl };
            all.push(ToFace::View(View { last, ..View::new(Icon::Idle, "Ready", AllowItem::Off) }));
        }
        #[cfg(feature = "dev")]
        {
            let mut view = View::new(Icon::Watching, "Someone is watching", AllowItem::On);
            view.locked = true;
            all.push(ToFace::View(view));
        }
        for kind in KINDS {
            all.push(ToFace::Notice(kind));
        }
        all.push(ToFace::Lock);
        all.push(ToFace::Alive);
        // The Timer: the PC put to sleep, and what is ahead.
        all.push(ToFace::Suspend);
        all.push(ToFace::View(View { next_sleep: 1_800_000_000, next_wake: 1_800_030_000, ..View::new(Icon::Idle, "Ready", AllowItem::Off) }));
        let mut numbered = View::new(Icon::Controlled, "Phone in control", AllowItem::On);
        numbered.n = u64::MAX;
        all.push(ToFace::View(numbered));
        #[cfg(feature = "dev")]
        for item in ITEMS {
            all.push(ToFace::DevPress(item));
        }
        #[cfg(feature = "dev")]
        all.extend([ToFace::DevFreeze, ToFace::DevFlood, ToFace::DevLate, ToFace::DevClose]);
        all
    }

    /// One of every message the face says to the core.
    fn from_face() -> Vec<FromFace> {
        let mut all = vec![
            FromFace::StopControl,
            FromFace::StopWatching,
            FromFace::AllowOff,
            FromFace::Sleep,
            FromFace::Close,
            FromFace::AllowAsk,
            FromFace::AwayAsk,
            FromFace::AwayOff,
            FromFace::EndLockAsk,
            FromFace::EndLockOn,
            FromFace::TimerClear,
            FromFace::Suspended(0),
            FromFace::Suspended(u32::MAX),
        ];
        all.extend(ICONS.map(|icon| FromFace::Shown(icon, 4)));
        for news in [SessionNews::Locked, SessionNews::Unlocked, SessionNews::Resumed, SessionNews::End, SessionNews::Away] {
            all.push(FromFace::Session(news));
        }
        all.push(FromFace::Alive);
        #[cfg(feature = "dev")]
        all.extend([FromFace::DevDrop(5), FromFace::DevDrop(25), FromFace::DevLocked(true), FromFace::DevLocked(false)]);
        all
    }

    /// One of every message the core says to the ask.
    fn to_ask() -> Vec<ToAsk> {
        let mut all = vec![
            ToAsk::Ask(Question::Allow),
            ToAsk::Ask(Question::Code { digits: digits(), again: false }),
            ToAsk::Ask(Question::Code { digits: digits(), again: true }),
            ToAsk::Ask(Question::Away),
            ToAsk::Ask(Question::AwayCode { digits: away_digits() }),
            ToAsk::Ask(Question::EndLock),
        ];
        #[cfg(feature = "dev")]
        all.extend(BUTTONS.map(ToAsk::DevClick));
        all
    }

    /// One of every message the ask says to the core.
    fn from_ask() -> Vec<FromAsk> {
        let mut all = vec![FromAsk::Yes, FromAsk::No, FromAsk::Closed, FromAsk::Day, FromAsk::Week, FromAsk::Open];
        for hidden in HIDDEN {
            all.extend([FromAsk::Shown { hidden, high: true }, FromAsk::Shown { hidden, high: false }]);
        }
        all
    }

    /// Each message's line, read back on its own way by a new reader. The lines, in order.
    fn reads_back<M: Message + Clone + PartialEq + Debug>(all: &[M]) -> Vec<String> {
        let mut lines = Vec::new();
        for message in all {
            let text = line(message);
            assert!(text.len() <= MOST, "{text}");
            assert!(!text.contains('\n'), "{text}");
            assert_eq!(Reader::<M>::new().read(&text), Ok(message.clone()), "{text}");
            lines.push(text);
        }
        lines
    }

    /// The word in `y` of a line this module wrote.
    fn word_of(text: &str) -> String {
        let value: serde_json::Value = serde_json::from_str(text).expect("JSON");
        value["y"].as_str().expect("a word").to_string()
    }

    /// A line read on `way` by a new reader, the message itself let go.
    fn read_on(way: Way, text: &str) -> Result<(), Bad> {
        match way {
            Way::CoreToFace => Reader::<ToFace>::new().read(text).map(drop),
            Way::FaceToCore => Reader::<FromFace>::new().read(text).map(drop),
            Way::CoreToAsk => Reader::<ToAsk>::new().read(text).map(drop),
            Way::AskToCore => Reader::<FromAsk>::new().read(text).map(drop),
        }
    }

    /// Every message of each way, as lines.
    fn all_lines() -> [(Way, Vec<String>); 4] {
        [
            (Way::CoreToFace, to_face().iter().map(line).collect()),
            (Way::FaceToCore, from_face().iter().map(line).collect()),
            (Way::CoreToAsk, to_ask().iter().map(line).collect()),
            (Way::AskToCore, from_ask().iter().map(line).collect()),
        ]
    }

    #[test]
    fn every_message_reads_back_from_its_line() {
        let lines = [reads_back(&to_face()), reads_back(&from_face()), reads_back(&to_ask()), reads_back(&from_ask())];
        // A few lines as they are written: `y` first, then the fields.
        assert_eq!(line(&FromFace::StopControl), r#"{"y":"stop_control"}"#);
        assert_eq!(line(&FromFace::AllowAsk), r#"{"y":"allow_ask"}"#);
        // Stop RigWake Screen from the menu, and a close asked of the face's window from outside.
        assert_eq!(line(&FromFace::Sleep), r#"{"y":"sleep"}"#);
        assert_eq!(line(&FromFace::Close), r#"{"y":"close"}"#);
        assert_eq!(line(&FromFace::Session(SessionNews::Locked)), r#"{"y":"session","what":"lock"}"#);
        assert_eq!(line(&FromFace::Shown(Icon::Controlled, 7)), r#"{"y":"shown","icon":"controlled","n":7}"#);
        assert_eq!(line(&ToFace::Notice(NoticeKind::Control)), r#"{"y":"notice","k":"control"}"#);
        // Reading 15's two, why no ask is started.
        assert_eq!(line(&ToFace::Notice(NoticeKind::NoAdmin)), r#"{"y":"notice","k":"no_admin"}"#);
        assert_eq!(line(&ToFace::Notice(NoticeKind::NoPrompt)), r#"{"y":"notice","k":"no_prompt"}"#);
        assert_eq!(line(&ToFace::Lock), r#"{"y":"lock"}"#);
        assert_eq!(line(&ToFace::Alive), r#"{"y":"alive"}"#);
        assert_eq!(line(&FromFace::Alive), r#"{"y":"alive"}"#);
        // The Timer: the PC put to sleep, Windows' answer, and "Clear the timer".
        assert_eq!(line(&ToFace::Suspend), r#"{"y":"suspend"}"#);
        assert_eq!(line(&FromFace::Suspended(5)), r#"{"y":"suspended","err":5}"#);
        assert_eq!(line(&FromFace::TimerClear), r#"{"y":"timer_clear"}"#);
        for bad in ["-1", "4294967296", "null", r#""5""#] {
            assert_eq!(Reader::<FromFace>::new().read(&format!(r#"{{"y":"suspended","err":{bad}}}"#)), Err(Bad::Fields), "{bad}");
        }
        assert_eq!(line(&ToAsk::Ask(Question::Allow)), r#"{"y":"ask","q":"allow"}"#);
        assert_eq!(
            line(&ToAsk::Ask(Question::Code { digits: digits(), again: false })),
            r#"{"y":"ask","q":"code","digits":"048221","again":false}"#
        );
        assert_eq!(line(&FromAsk::Yes), r#"{"y":"yes"}"#);
        assert_eq!(line(&FromAsk::Shown { hidden: bond::Hidden::Exclude, high: true }), r#"{"y":"shown","hidden":"exclude","high":true}"#);
        let view = ToFace::View(View::new(Icon::Watching, "Someone is watching", AllowItem::Off));
        let written = r#"{"y":"view","icon":"watching","status":"Someone is watching","allow":"off","away":"absent","line":"none","until":0,"last_at":0,"last_s":0,"last_ctl":false,"end_lock":"absent","n":0"#;
        assert_eq!(line(&view), format!("{written}{}}}", last_fields()));
        // Stage 3: the item, and the second line by its kind, with its end time or 0.
        let away = ToFace::View(View { away: AllowItem::On, line: AwayLine::Until(1_800_000_000), ..View::new(Icon::Idle, "Ready", AllowItem::On) });
        let written = r#"{"y":"view","icon":"idle","status":"Ready","allow":"on","away":"on","line":"until","until":1800000000,"last_at":0,"last_s":0,"last_ctl":false,"end_lock":"absent","n":0"#;
        assert_eq!(line(&away), format!("{written}{}}}", last_fields()));
        const NO_LAST: &str = r#","last_at":0,"last_s":0,"last_ctl":false,"end_lock":"absent""#;
        for (kind, until) in [("none", 1), ("port_taken", 5), ("away", 0), ("until", -1)] {
            let text = format!(r#"{{"y":"view","icon":"idle","status":"Ready","allow":"on","away":"on","line":"{kind}","until":{until}{NO_LAST},"n":0{}}}"#, last_fields());
            assert_eq!(Reader::<ToFace>::new().read(&text), Err(Bad::Fields), "{text}");
        }
        // Part G: the last away session in three values, each a whole number or a yes or no.
        let last = ToFace::View(View {
            last: crate::away::Last { at: 1_800_000_000, s: 754, ctl: true },
            ..View::new(Icon::Idle, "Ready", AllowItem::On)
        });
        let written = r#"{"y":"view","icon":"idle","status":"Ready","allow":"on","away":"absent","line":"none","until":0,"last_at":1800000000,"last_s":754,"last_ctl":true,"end_lock":"absent","n":0"#;
        assert_eq!(line(&last), format!("{written}{}}}", last_fields()));
        // Lock the PC after away control, ticked: a word of the four, and always there.
        let ticked = ToFace::View(View { end_lock: AllowItem::On, ..View::new(Icon::Idle, "Ready", AllowItem::On) });
        const NO_AWAY: &str = r#""away":"absent","line":"none","until":0,"last_at":0,"last_s":0,"last_ctl":false"#;
        let written = format!(r#"{{"y":"view","icon":"idle","status":"Ready","allow":"on",{NO_AWAY},"end_lock":"on","n":0"#);
        assert_eq!(line(&ticked), format!("{written}{}}}", last_fields()));
        for bad in [r#","end_lock":true"#, r#","end_lock":"yes""#, ""] {
            let text = format!(r#"{{"y":"view","icon":"idle","status":"Ready","allow":"on",{NO_AWAY}{bad},"n":0{}}}"#, last_fields());
            assert_eq!(Reader::<ToFace>::new().read(&text), Err(Bad::Fields), "{text}");
        }
        for bad in [r#""last_at":-1,"last_s":0,"last_ctl":false"#, r#""last_at":0,"last_s":1.5,"last_ctl":false"#, r#""last_at":0,"last_s":0,"last_ctl":1"#, r#""last_at":0,"last_s":0"#] {
            let text = format!(r#"{{"y":"view","icon":"idle","status":"Ready","allow":"on","away":"on","line":"none","until":0,{bad},"end_lock":"on","n":0{}}}"#, last_fields());
            assert_eq!(Reader::<ToFace>::new().read(&text), Err(Bad::Fields), "{text}");
        }
        // The longest view still fits a line: its status all in escapes, each number at its most.
        let mut longest = View::new(Icon::Controlled, &"\u{1}".repeat(500), AllowItem::NoBond);
        longest.away = AllowItem::NoBond;
        longest.end_lock = AllowItem::NoBond;
        longest.line = AwayLine::Until(u64::MAX);
        longest.last = crate::away::Last { at: u64::MAX, s: u64::MAX, ctl: false };
        (longest.next_sleep, longest.next_wake) = (u64::MAX, u64::MAX);
        longest.n = u64::MAX;
        reads_back(&[ToFace::View(longest)]);
        assert_eq!(line(&FromFace::AwayAsk), r#"{"y":"away_ask"}"#);
        assert_eq!(line(&FromFace::AwayOff), r#"{"y":"away_off"}"#);
        assert_eq!(line(&FromFace::EndLockAsk), r#"{"y":"end_lock_ask"}"#);
        assert_eq!(line(&FromFace::EndLockOn), r#"{"y":"end_lock_on"}"#);
        assert_eq!(line(&ToAsk::Ask(Question::EndLock)), r#"{"y":"ask","q":"end_lock"}"#);
        assert_eq!(line(&FromAsk::Day), r#"{"y":"day"}"#);
        assert_eq!(line(&FromAsk::Week), r#"{"y":"week"}"#);
        assert_eq!(line(&FromAsk::Open), r#"{"y":"open"}"#);
        assert_eq!(line(&ToAsk::Ask(Question::Away)), r#"{"y":"ask","q":"away"}"#);
        assert_eq!(line(&ToAsk::Ask(Question::AwayCode { digits: away_digits() })), r#"{"y":"ask","q":"away_code","digits":"482913"}"#);
        assert_eq!(line(&ToFace::Notice(NoticeKind::AwayWatching)), r#"{"y":"notice","k":"away_watching"}"#);
        assert_eq!(line(&ToFace::Notice(NoticeKind::AwayWrong)), r#"{"y":"notice","k":"away_wrong"}"#);
        assert_eq!(line(&ToFace::Notice(NoticeKind::AwayLimit)), r#"{"y":"notice","k":"away_limit"}"#);
        #[cfg(feature = "dev")]
        {
            assert_eq!(line(&ToFace::DevFreeze), r#"{"y":"dev_freeze"}"#);
            assert_eq!(line(&ToFace::DevFlood), r#"{"y":"dev_flood"}"#);
            assert_eq!(line(&ToFace::DevLate), r#"{"y":"dev_late"}"#);
            assert_eq!(line(&ToFace::DevClose), r#"{"y":"dev_close"}"#);
            assert_eq!(line(&FromFace::DevDrop(25)), r#"{"y":"dev_drop","s":25}"#);
            assert_eq!(line(&FromFace::DevLocked(true)), r#"{"y":"dev_locked","on":true}"#);
            assert_eq!(line(&ToFace::DevPress(Item::Sleep)), r#"{"y":"dev_press","m":"sleep"}"#);
            assert_eq!(line(&ToAsk::DevClick(Button::No)), r#"{"y":"dev_click","b":"no"}"#);
            // A pretend press gives what the item itself says.
            assert_eq!(Item::Sleep.said(), FromFace::Sleep);
            assert_eq!(Item::AllowAsk.said(), FromFace::AllowAsk);
            assert_eq!(Item::AllowOff.said(), FromFace::AllowOff);
        }
        // Every word a way carries has a message here, and every message's word is in the table.
        for ((way, _), texts) in all_lines().iter().zip(&lines) {
            let mut said: Vec<String> = texts.iter().map(|text| word_of(text)).collect();
            said.sort();
            said.dedup();
            let mut listed: Vec<String> = words(*way).iter().map(|word| word.to_string()).collect();
            listed.sort();
            assert_eq!(said, listed, "{way:?}");
        }
        // The bond's 6 digits are only in `ask`, from the core to the ask, and never in Debug.
        for (way, texts) in all_lines() {
            for text in texts {
                if text.contains("048221") {
                    assert!(way == Way::CoreToAsk && text.starts_with(r#"{"y":"ask","q":"code","#), "{text}");
                }
            }
        }
        assert!(!format!("{:?}", digits()).contains("048221"));
        assert!(!format!("{:?}", ToAsk::Ask(Question::Code { digits: digits(), again: false })).contains("048221"));
        assert_eq!(digits().text(), "048221");
        // The same for the away code's: only in its question, on the core's way to the ask.
        for (way, texts) in all_lines() {
            for text in texts {
                if text.contains("482913") {
                    assert!(way == Way::CoreToAsk && text.starts_with(r#"{"y":"ask","q":"away_code","#), "{text}");
                }
            }
        }
        assert!(!format!("{:?}", ToAsk::Ask(Question::AwayCode { digits: away_digits() })).contains("482913"));
        // A status is cut to its most, so even the longest, written all in escapes, fits a line.
        for long in ["\u{1}".repeat(500), "\u{e9}".repeat(500), "\u{1F600}".repeat(500), "\"".repeat(500)] {
            let view = View::new(Icon::Error, &long, AllowItem::NoBond);
            assert_eq!(view.status.chars().count(), STATUS_MOST);
            reads_back(&[ToFace::View(view)]);
        }
        assert_eq!(View::new(Icon::Idle, "Ready", AllowItem::On).status, "Ready");
        // From the other side, a longer status is refused.
        const AWAY: &str = r#","away":"off","line":"none","until":0,"last_at":0,"last_s":0,"last_ctl":false,"end_lock":"on""#;
        let long = format!(r#"{{"y":"view","icon":"idle","status":"{}","allow":"on"{AWAY},"n":1{}}}"#, "a".repeat(STATUS_MOST + 1), last_fields());
        assert_eq!(Reader::<ToFace>::new().read(&long), Err(Bad::Fields));
        let most = format!(r#"{{"y":"view","icon":"idle","status":"{}","allow":"on"{AWAY},"n":1{}}}"#, "a".repeat(STATUS_MOST), last_fields());
        assert!(Reader::<ToFace>::new().read(&most).is_ok());
        // A view's number, and a shown's, is a whole number from 0 up, and both have one.
        for bad in ["-1", "1.5", r#""1""#, "null"] {
            let view = format!(r#"{{"y":"view","icon":"idle","status":"Ready","allow":"on"{AWAY},"n":{bad}{}}}"#, last_fields());
            assert_eq!(Reader::<ToFace>::new().read(&view), Err(Bad::Fields), "{view}");
            let shown = format!(r#"{{"y":"shown","icon":"idle","n":{bad}}}"#);
            assert_eq!(Reader::<FromFace>::new().read(&shown), Err(Bad::Fields), "{shown}");
        }
        let unnumbered = format!(r#"{{"y":"view","icon":"idle","status":"Ready","allow":"on"{AWAY}{}}}"#, last_fields());
        assert_eq!(Reader::<ToFace>::new().read(&unnumbered), Err(Bad::Fields));
        assert_eq!(Reader::<FromFace>::new().read(r#"{"y":"shown","icon":"idle"}"#), Err(Bad::Fields));
        assert_eq!(Reader::<FromFace>::new().read(r#"{"y":"alive","n":1}"#), Err(Bad::Fields));
        // The digits are six ASCII digits in a string, and nothing else.
        for bad in [r#""04822""#, r#""0482211""#, r#""04822a""#, r#""٠٤٨٢٢١""#, "48221", "null"] {
            let text = format!(r#"{{"y":"ask","q":"code","digits":{bad},"again":false}}"#);
            assert_eq!(Reader::<ToAsk>::new().read(&text), Err(Bad::Fields), "{text}");
        }
        // A drop is 1 to 60 s, as the test command's.
        for bad in ["0", "61", "-5", "5.5", r#""5""#] {
            let text = format!(r#"{{"y":"dev_drop","s":{bad}}}"#);
            assert!(Reader::<FromFace>::new().read(&text).is_err(), "{text}");
        }
    }

    /// A view's fields after its number: what the Timer has ahead, nothing here, and in the
    /// development build the pretend lock's tick.
    fn last_fields() -> &'static str {
        if cfg!(feature = "dev") { r#","next_sleep":0,"next_wake":0,"locked":false"# } else { r#","next_sleep":0,"next_wake":0"# }
    }

    /// `bad` on a new reader of each way gives `why`, and ends that pipe: its good line after it
    /// is refused too.
    fn ends_every_pipe(bad: &str, why: Bad) {
        fn ends<M: Message + Debug + PartialEq>(bad: &str, good: &M, why: Bad) {
            let mut reader = Reader::<M>::new();
            assert!(!reader.ended());
            assert_eq!(reader.read(bad), Err(why), "{bad:?}");
            assert!(reader.ended(), "{bad:?}");
            assert_eq!(reader.read(&line(good)), Err(Bad::Ended), "{bad:?}");
            assert_eq!(reader.read(bad), Err(Bad::Ended), "{bad:?}");
        }
        ends(bad, &ToFace::Lock, why);
        ends(bad, &FromFace::StopControl, why);
        ends(bad, &ToAsk::Ask(Question::Allow), why);
        ends(bad, &FromAsk::Yes, why);
    }

    #[test]
    fn a_line_over_1_kb_or_not_json_ends_the_pipe() {
        // At most 1 KB: JSON's own spaces make a good line exactly that long, and one more byte is
        // too long, whatever it holds.
        for message in [line(&FromFace::StopControl), line(&FromAsk::Yes), line(&ToFace::Lock), line(&ToAsk::Ask(Question::Allow))] {
            let full = format!("{message}{}", " ".repeat(MOST - message.len()));
            assert_eq!(full.len(), MOST);
            for (way, texts) in all_lines() {
                if texts.contains(&message) {
                    assert_eq!(read_on(way, &full), Ok(()), "{message}");
                }
            }
            ends_every_pipe(&format!("{full} "), Bad::Long);
        }
        ends_every_pipe(&"x".repeat(MOST + 1), Bad::Long);
        // Counted in bytes, not characters.
        ends_every_pipe(&format!(r#"{{"y":"stop_control","{}":1}}"#, "\u{e9}".repeat(510)), Bad::Long);
        // Not JSON, or not an object with its word in `y`.
        for bad in [
            "",
            " ",
            "stop_control",
            "{",
            "{}",
            "[]",
            "[1]",
            "null",
            "5",
            r#""stop_control""#,
            r#"{"y":1}"#,
            r#"{"y":null}"#,
            r#"{"y":["yes"]}"#,
            r#"{"what":"lock"}"#,
            r#"{"y":"stop_control"} {"y":"sleep"}"#,
            r#"{"y":"stop_control"}{"y":"sleep"}"#,
            r#"{y:"stop_control"}"#,
            r#"{"y":"stop_control""#,
            "\u{feff}{\"y\":\"stop_control\"}",
        ] {
            ends_every_pipe(bad, Bad::NotJson);
        }
        // A word no way carries, and a known word with fields it doesn't have, end it too.
        ends_every_pipe(r#"{"y":"grant"}"#, Bad::NotTheirs);
        ends_every_pipe(r#"{"y":"quit"}"#, Bad::NotTheirs);
        let mut reader = Reader::<FromFace>::new();
        assert_eq!(reader.read(r#"{"y":"stop_control","g":1}"#), Err(Bad::Fields));
        assert_eq!(reader.read(r#"{"y":"stop_control"}"#), Err(Bad::Ended));
        let mut reader = Reader::<FromFace>::new();
        assert_eq!(reader.read(r#"{"y":"session","what":"unlocked"}"#), Err(Bad::Fields));
        assert!(reader.ended());
        // A good line leaves the pipe open for the next.
        let mut reader = Reader::<FromFace>::new();
        for said in from_face() {
            assert_eq!(reader.read(&line(&said)), Ok(said));
        }
        assert!(!reader.ended());
    }

    #[test]
    fn each_part_may_say_only_its_own_messages() {
        // The table, as data: what each way carries.
        let mut face =
            vec!["stop_control", "stop_watching", "allow_off", "sleep", "close", "allow_ask", "shown", "session", "alive", "away_ask", "away_off"];
        face.extend(["end_lock_ask", "end_lock_on", "timer_clear", "suspended"]);
        let mut core_to_face = vec!["view", "notice", "lock", "alive", "suspend"];
        let mut core_to_ask = vec!["ask"];
        let ask = vec!["yes", "no", "closed", "shown", "day", "week", "open"];
        #[cfg(feature = "dev")]
        {
            face.extend(["dev_drop", "dev_locked"]);
            core_to_face.extend(["dev_press", "dev_freeze", "dev_flood", "dev_late", "dev_close"]);
            core_to_ask.push("dev_click");
        }
        assert_eq!(words(Way::FaceToCore), face);
        assert_eq!(words(Way::CoreToFace), core_to_face);
        assert_eq!(words(Way::CoreToAsk), core_to_ask);
        assert_eq!(words(Way::AskToCore), ask);
        for way in WAYS {
            for word in words(way) {
                assert!(may_say(way, word), "{way:?} {word}");
            }
        }
        // Every line read on every way: only its own way reads it. `alive` is the one line both of a
        // face's ways carry, the core's ask and the face's answer, and no ask's way.
        let lines = all_lines();
        let alive = line(&FromFace::Alive);
        assert_eq!(alive, line(&ToFace::Alive));
        for (way, texts) in &lines {
            for text in texts {
                for other in WAYS {
                    let face_ways = matches!(other, Way::CoreToFace | Way::FaceToCore);
                    let reads = other == *way || (*text == alive && face_ways);
                    assert_eq!(read_on(other, text).is_ok(), reads, "{text} on {other:?}");
                }
            }
        }
        let texts = |way: Way| lines.iter().find(|(said, _)| *said == way).map(|(_, texts)| texts.clone()).unwrap_or_default();
        // A face that says yes, no or closed.
        for text in texts(Way::AskToCore).iter().filter(|text| word_of(text) != "shown") {
            assert_eq!(read_on(Way::FaceToCore, text), Err(Bad::NotTheirs), "{text}");
        }
        // An ask that says stop_control, or any other of the face's.
        for text in texts(Way::FaceToCore).iter().filter(|text| word_of(text) != "shown") {
            assert_eq!(read_on(Way::AskToCore, text), Err(Bad::NotTheirs), "{text}");
        }
        // Either saying a core message (the face's own `alive` aside).
        for text in texts(Way::CoreToFace).iter().chain(&texts(Way::CoreToAsk)).filter(|text| **text != alive) {
            assert_eq!(read_on(Way::FaceToCore, text), Err(Bad::NotTheirs), "{text}");
            assert_eq!(read_on(Way::AskToCore, text), Err(Bad::NotTheirs), "{text}");
        }
        assert_eq!(read_on(Way::AskToCore, &alive), Err(Bad::NotTheirs));
        assert_eq!(read_on(Way::CoreToAsk, &alive), Err(Bad::NotTheirs));
        // The face never hears a question with the bond's digits, nor the ask a view.
        for text in texts(Way::CoreToAsk) {
            assert_eq!(read_on(Way::CoreToFace, &text), Err(Bad::NotTheirs), "{text}");
        }
        for text in texts(Way::CoreToFace) {
            assert_eq!(read_on(Way::CoreToAsk, &text), Err(Bad::NotTheirs), "{text}");
        }
        // Both say `shown`, each with its own fields.
        assert_eq!(read_on(Way::AskToCore, r#"{"y":"shown","icon":"controlled","n":1}"#), Err(Bad::Fields));
        assert_eq!(read_on(Way::FaceToCore, r#"{"y":"shown"}"#), Err(Bad::Fields));
        // The part is named by the reader's own side, never by anything in the line.
        for from in ["ask", "core", "face"] {
            let text = format!(r#"{{"y":"yes","from":"{from}"}}"#);
            assert_eq!(read_on(Way::FaceToCore, &text), Err(Bad::NotTheirs), "{text}");
            assert_eq!(read_on(Way::AskToCore, &text), Err(Bad::Fields), "{text}");
            let text = format!(r#"{{"y":"view","from":"{from}"}}"#);
            assert_eq!(read_on(Way::FaceToCore, &text), Err(Bad::NotTheirs), "{text}");
        }
    }

    #[test]
    fn the_four_that_take_away_raise_the_stopped_mark_before_the_session_hears() {
        // The five clicks: the four of stage 2, and stage 3's untick of Allow away from home (rule 9).
        let four = [FromFace::StopControl, FromFace::StopWatching, FromFace::AllowOff, FromFace::Sleep, FromFace::AwayOff];
        // Windows' lock, and the session going away, raise it too, as the tray's thread does for
        // them today.
        let news = [FromFace::Session(SessionNews::Locked), FromFace::Session(SessionNews::Away)];
        let mut others = vec![
            FromFace::AllowAsk,
            FromFace::AwayAsk,
            // The untick of the lock at the end only asks; its tick gives the phone nothing.
            FromFace::EndLockAsk,
            FromFace::EndLockOn,
            // Neither touches what the phone may do now.
            FromFace::TimerClear,
            FromFace::Suspended(0),
            FromFace::Suspended(5),
            FromFace::Session(SessionNews::Unlocked),
            FromFace::Session(SessionNews::Resumed),
        ];
        others.extend(ICONS.map(|icon| FromFace::Shown(icon, 4)));
        // A sign of life stops nothing.
        others.push(FromFace::Alive);
        // The development build's stand-ins reach the session's thread, which raises the mark for
        // the pretend lock there.
        #[cfg(feature = "dev")]
        others.extend([FromFace::DevDrop(5), FromFace::DevLocked(true), FromFace::DevLocked(false)]);
        // Every message is sorted, one way or the other: the two below are the ones besides.
        assert_eq!(four.len() + news.len() + 2 + others.len(), from_face().len() - if cfg!(feature = "dev") { 1 } else { 0 });
        for said in four.iter().chain(&news).copied() {
            assert!(raises_stop(&said), "{said:?}");
            // Raised on the thread that heard it: the mark is up to grant 3 before it is passed on.
            let kill = KillSwitch::default();
            kill.publish(3);
            assert!(raise_if_stop(&kill, 2, &said));
            assert_eq!((kill.stopped(), kill.closed_face()), (3, 0), "{said:?}");
        }
        // A close asked of the face's window from outside, and Windows' session end told to it, stop
        // input as early, by a mark of their own: that face's number. The grant's mark stays, so
        // control can come back at the next face.
        for said in [FromFace::Close, FromFace::Session(SessionNews::End)] {
            let kill = KillSwitch::default();
            kill.publish(3);
            assert!(raises_stop(&said) && raise_if_stop(&kill, 2, &said), "{said:?}");
            assert_eq!((kill.stopped(), kill.closed_face()), (0, 2), "{said:?}");
        }
        // Nothing else raises it.
        for said in others {
            assert!(!raises_stop(&said), "{said:?}");
            let kill = KillSwitch::default();
            kill.publish(3);
            assert!(!raise_if_stop(&kill, 2, &said));
            assert_eq!((kill.stopped(), kill.closed_face()), (0, 0), "{said:?}");
        }
    }

    /// The ask's rules, on both sides: the ask's own (`AskSide`) and the core's (`Asks`).
    #[cfg(feature = "dev")]
    mod asks {
        use super::*;
        use crate::bond::{CODE_WAIT, Hidden, MATCHES_GREY, MATCHES_GREY_AGAIN};
        use crate::session::{CodeAnswer, Event};

        fn at(t0: Instant, ms: u64) -> Instant {
            t0 + Duration::from_millis(ms)
        }

        const MS: Duration = Duration::from_millis(1);

        /// The PC as a question may be put: bonded, Allow control unticked, no grant, the normal
        /// desktop.
        fn normal() -> Facts {
            Facts { granting: false, allow: false, away: false, bonded: true, desktop: true, end_lock: true }
        }

        fn away() -> Facts {
            Facts { desktop: false, ..normal() }
        }

        fn granting() -> Facts {
            Facts { granting: true, ..normal() }
        }

        fn code(again: bool) -> Question {
            Question::Code { digits: digits(), again }
        }

        fn tick() -> Event {
            Event::AllowControl { on: true }
        }

        /// The ask started by `out`, and its question.
        fn started(out: &[AskOut]) -> Option<(u64, Question)> {
            out.iter().find_map(|said| match said {
                AskOut::Start { ask, question } => Some((*ask, *question)),
                _ => None,
            })
        }

        /// The events `out` hands the session.
        fn events(out: &[AskOut]) -> Vec<Event> {
            out.iter()
                .filter_map(|said| match said {
                    AskOut::Event(event) => Some(event.clone()),
                    _ => None,
                })
                .collect()
        }

        fn closes(out: &[AskOut], ask: u64) -> bool {
            out.contains(&AskOut::Close { ask })
        }

        /// An Allow control question put at `t`, and its ask up at once: the ask's number.
        fn allow_up(asks: &mut Asks, t: Instant) -> u64 {
            let (ask, question) = started(&asks.allow(t, normal())).expect("the question is put");
            assert_eq!(question, Question::Allow);
            assert!(events(&asks.said(ask, STAND_IN_SHOWN, t, normal())).is_empty());
            ask
        }

        /// The code question for window `window`, put at `t` and up: the ask's number.
        fn code_up(asks: &mut Asks, window: u64, again: bool, t: Instant) -> u64 {
            let (ask, question) = started(&asks.code(window, digits(), again, t, normal())).expect("the question is put");
            assert_eq!(question, code(again));
            assert_eq!(events(&asks.said(ask, STAND_IN_SHOWN, t, normal())), [Event::CodeShown { window, hidden: Some(Hidden::NoWindow) }]);
            ask
        }

        #[test]
        fn the_buttons_are_dead_for_the_first_second() {
            let t0 = Instant::now();
            // The ask's side: a click in the first second gives nothing, on either button. After it,
            // the click is the answer.
            for (button, answer) in [(Button::Yes, FromAsk::Yes), (Button::No, FromAsk::No)] {
                let mut side = AskSide::default();
                assert_eq!(side.heard(ToAsk::Ask(Question::Allow), t0), AskDoes::Say(STAND_IN_SHOWN));
                for ms in [0, 1, 500, 999] {
                    assert_eq!(side.heard(ToAsk::DevClick(button), at(t0, ms)), AskDoes::Nothing, "{button:?} at {ms}");
                }
                assert_eq!(side.heard(ToAsk::DevClick(button), at(t0, 1_000)), AskDoes::Last(answer));
            }
            assert_eq!(DEAD_TIME, Duration::from_secs(1));
            // The code question keeps stage 2's: Matches greyed 2 s, 5 s in a second window, and
            // Doesn't match never, as it only takes access away.
            for (again, grey) in [(false, MATCHES_GREY), (true, MATCHES_GREY_AGAIN)] {
                let mut side = AskSide::default();
                side.heard(ToAsk::Ask(code(again)), t0);
                assert_eq!(side.heard(ToAsk::DevClick(Button::Yes), t0 + grey - MS), AskDoes::Nothing);
                assert_eq!(side.heard(ToAsk::DevClick(Button::Yes), t0 + grey), AskDoes::Last(FromAsk::Yes));
                let mut side = AskSide::default();
                side.heard(ToAsk::Ask(code(again)), t0);
                assert_eq!(side.heard(ToAsk::DevClick(Button::No), t0), AskDoes::Last(FromAsk::No));
            }
            // The core's side: a yes sooner after its `ask` went out than a click can come is no
            // click. Nothing is ticked, the question is over, and a yes after it counts for nothing.
            let mut asks = Asks::default();
            let ask = allow_up(&mut asks, t0);
            let out = asks.said(ask, FromAsk::Yes, at(t0, 999), normal());
            assert!(events(&out).is_empty(), "{out:?}");
            assert!(closes(&out, ask));
            assert!(events(&asks.said(ask, FromAsk::Yes, at(t0, 1_500), normal())).is_empty());
            // At the second, it counts.
            let mut asks = Asks::default();
            let ask = allow_up(&mut asks, t0);
            assert_eq!(events(&asks.said(ask, FromAsk::Yes, at(t0, 1_000), normal())), [tick()]);
            // Matches by the bond's grey time, counted from the `ask`.
            for (again, grey) in [(false, MATCHES_GREY), (true, MATCHES_GREY_AGAIN)] {
                let mut asks = Asks::default();
                let ask = code_up(&mut asks, 7, again, t0);
                assert_eq!(events(&asks.said(ask, FromAsk::Yes, t0 + grey - MS, normal())), [Event::CodeAnswer { window: 7, answer: CodeAnswer::Closed }]);
                let mut asks = Asks::default();
                let ask = code_up(&mut asks, 7, again, t0);
                assert_eq!(events(&asks.said(ask, FromAsk::Yes, t0 + grey, normal())), [Event::CodeAnswer { window: 7, answer: CodeAnswer::Matches }]);
            }
        }

        /// Full access, build step 1, the pane check: the log says when the ask reports its window
        /// up, once, with which question it is, as a fixed word.
        #[test]
        fn the_asks_shown_is_logged_once_with_its_question() {
            let t0 = Instant::now();
            let mut asks = Asks::default();
            let (ask, _) = started(&asks.allow(t0, normal())).expect("the question is put");
            assert_eq!(asks.said(ask, STAND_IN_SHOWN, t0, normal()), [AskOut::Shown { q: "allow", hidden: Hidden::NoWindow, high: false }]);
            assert_eq!(asks.said(ask, STAND_IN_SHOWN, at(t0, 100), normal()), []);
            let mut asks = Asks::default();
            let (ask, _) = started(&asks.code(7, digits(), false, t0, normal())).expect("the question is put");
            let out = asks.said(ask, STAND_IN_SHOWN, t0, normal());
            assert_eq!(out[0], AskOut::Shown { q: "code", hidden: Hidden::NoWindow, high: false });
            assert_eq!(events(&out), [Event::CodeShown { window: 7, hidden: Some(Hidden::NoWindow) }]);
        }

        /// Step 2, Part J: `shown` says how the window is hidden from capture and whether the ask
        /// runs at high, and the core passes the ask's own value on to the bond, not a fixed one.
        #[test]
        fn shown_says_whether_it_is_hidden_and_at_high() {
            for (hidden, word) in [(Hidden::Exclude, "exclude"), (Hidden::Monitor, "monitor"), (Hidden::NoWindow, "none")] {
                for high in [true, false] {
                    let said = FromAsk::Shown { hidden, high };
                    assert_eq!(line(&said), format!(r#"{{"y":"shown","hidden":"{word}","high":{high}}}"#));
                    assert_eq!(Reader::<FromAsk>::new().read(&line(&said)), Ok(said));
                }
            }
            // Both fields, and nothing else: no `shown` without them, or with another word.
            for text in [r#"{"y":"shown"}"#, r#"{"y":"shown","hidden":"exclude"}"#, r#"{"y":"shown","high":true}"#,
                r#"{"y":"shown","hidden":"hidden","high":true}"#, r#"{"y":"shown","hidden":"exclude","high":1}"#,
                r#"{"y":"shown","hidden":"exclude","high":true,"x":1}"#]
            {
                assert!(Reader::<FromAsk>::new().read(text).is_err(), "{text}");
            }
            // The installed core takes a window left out of capture, or black in it, at high; the
            // development core its stand-in, which has no window.
            assert_eq!(SHOWN_RULE, ShownRule::StandIn);
            let t0 = Instant::now();
            for hidden in [Hidden::Exclude, Hidden::Monitor] {
                let mut asks = Asks::with_rule(ShownRule::Window);
                let (ask, _) = started(&asks.code(7, digits(), false, t0, normal())).expect("the question is put");
                let out = asks.said(ask, FromAsk::Shown { hidden, high: true }, t0, normal());
                assert_eq!(out, [AskOut::Shown { q: "code", hidden, high: true }, AskOut::Event(Event::CodeShown { window: 7, hidden: Some(hidden) })]);
            }
        }

        /// Step 2, Part J: the installed core closes an ask whose window is not hidden from capture
        /// or that is not at high, and nothing it says after counts. The code question's bond hears
        /// that nothing was shown, and gives its try back.
        #[test]
        fn the_core_closes_an_ask_that_is_not_hidden_or_not_at_high_and_counts_no_answer() {
            let t0 = Instant::now();
            let refused = [(Hidden::NoWindow, true, "not_hidden"), (Hidden::Exclude, false, "not_high"), (Hidden::Monitor, false, "not_high"), (Hidden::NoWindow, false, "not_high")];
            for (hidden, high, why) in refused {
                assert!(!ShownRule::Window.takes(hidden, high), "{hidden:?} {high}");
                // The Allow control question: closed, nothing ticked, and a yes after it is nothing.
                let mut asks = Asks::with_rule(ShownRule::Window);
                let (ask, _) = started(&asks.allow(t0, normal())).expect("the question is put");
                let out = asks.said(ask, FromAsk::Shown { hidden, high }, t0, normal());
                assert_eq!(out, [AskOut::Close { ask }, AskOut::Log { what: "over", q: "allow", why }], "{hidden:?} {high}");
                assert!(asks.said(ask, FromAsk::Yes, at(t0, 5_000), normal()).is_empty());
                // The code question: closed as never shown.
                let mut asks = Asks::with_rule(ShownRule::Window);
                let (ask, _) = started(&asks.code(7, digits(), false, t0, normal())).expect("the question is put");
                let out = asks.said(ask, FromAsk::Shown { hidden, high }, t0, normal());
                assert!(closes(&out, ask));
                assert_eq!(events(&out), [Event::CodeShown { window: 7, hidden: None }]);
                assert!(asks.said(ask, FromAsk::Yes, at(t0, 5_000), normal()).is_empty());
            }
            // The development core's stand-in has no window; a window there is not its stand-in.
            assert!(ShownRule::StandIn.takes(Hidden::NoWindow, false) && ShownRule::StandIn.takes(Hidden::NoWindow, true));
            assert!(!ShownRule::StandIn.takes(Hidden::Exclude, true));
            // The core's own step 1 checks stay as the second: a yes in the dead second after a
            // taken `shown` is still no click.
            let mut asks = Asks::with_rule(ShownRule::Window);
            let (ask, _) = started(&asks.allow(t0, normal())).expect("the question is put");
            asks.said(ask, FromAsk::Shown { hidden: Hidden::Exclude, high: true }, t0, normal());
            assert!(events(&asks.said(ask, FromAsk::Yes, at(t0, 999), normal())).is_empty());
        }

        #[test]
        fn one_question_at_a_time() {
            let t0 = Instant::now();
            let mut asks = Asks::default();
            let ask = allow_up(&mut asks, t0);
            // While it is up no other question is put: not Allow control again, even 20 s on, and the
            // code question waits.
            assert!(started(&asks.allow(at(t0, 20_000), normal())).is_none());
            let out = asks.code(3, digits(), false, at(t0, 20_000), normal());
            assert!(started(&out).is_none() && events(&out).is_empty(), "{out:?}");
            assert!(started(&asks.due(at(t0, 21_000), normal())).is_none());
            // The first ends: the code question is put to a new ask.
            assert!(closes(&asks.said(ask, FromAsk::No, at(t0, 22_000), normal()), ask));
            let (code_ask, question) = started(&asks.due(at(t0, 22_000), normal())).expect("put");
            assert_ne!(code_ask, ask);
            assert_eq!(question, code(false));
            // While it is up, Allow control isn't asked, and the try isn't kept for later.
            assert!(started(&asks.allow(at(t0, 40_000), normal())).is_none());
            asks.said(code_ask, FromAsk::No, at(t0, 41_000), normal());
            assert!(started(&asks.due(at(t0, 41_000), normal())).is_none());
            // A code question that waits is put before a waiting Allow control one, which is let go.
            let mut asks = Asks::default();
            asks.allow(t0, away());
            asks.code(4, digits(), false, t0, away());
            let (_, question) = started(&asks.due(at(t0, 100), normal())).expect("put");
            assert_eq!(question, code(false));
            asks.close_code();
            assert!(started(&asks.due(at(t0, 300), normal())).is_none());
        }

        /// A program that drives the face can ask as often as it likes. The 10 s run from the later
        /// of the last question's start and its end, and a refused try never moves them: so a flood
        /// gives one question, then nothing for 10 s, and the owner's own click after that is put.
        #[test]
        fn the_allow_control_question_at_most_once_in_10_s() {
            let t0 = Instant::now();
            let mut asks = Asks::default();
            let mut put = Vec::new();
            for ms in (0..3_000).step_by(10) {
                if let Some((ask, _)) = started(&asks.allow(at(t0, ms), normal())) {
                    put.push((ms, ask));
                }
            }
            assert_eq!(put.len(), 1);
            let (when, ask) = put[0];
            assert_eq!(when, 0);
            asks.said(ask, STAND_IN_SHOWN, t0, normal());
            // Cancel at 3 s. The flood goes on: nothing for 10 s after the end.
            asks.said(ask, FromAsk::No, at(t0, 3_000), normal());
            for ms in (3_000..13_000).step_by(10) {
                assert!(started(&asks.allow(at(t0, ms), normal())).is_none(), "{ms}");
            }
            // The tries all along didn't move it on: at 13 s the next is put.
            assert!(started(&asks.allow(at(t0, 13_000), normal())).is_some());
            // A question that ended at once: the next waits 10 s from its end.
            let mut asks = Asks::default();
            let ask = allow_up(&mut asks, t0);
            asks.ended(ask, at(t0, 10));
            assert!(started(&asks.allow(at(t0, 9_999), normal())).is_none());
            assert!(started(&asks.allow(at(t0, 10_010), normal())).is_some());
            assert_eq!(ALLOW_AGAIN, Duration::from_secs(10));
        }

        #[test]
        fn no_question_while_a_grant_is_live_or_being_set_up() {
            let t0 = Instant::now();
            let mut asks = Asks::default();
            assert!(started(&asks.allow(t0, granting())).is_none());
            // Nor with Allow control ticked already, or no bond to tick it for.
            assert!(started(&asks.allow(t0, Facts { allow: true, ..normal() })).is_none());
            assert!(started(&asks.allow(t0, Facts { bonded: false, ..normal() })).is_none());
            // A refused try is no question: one is put as soon as the grant is over.
            assert!(started(&asks.allow(at(t0, 100), normal())).is_some());
            // The code question isn't shown then: the bond gives its try back.
            let mut asks = Asks::default();
            let out = asks.code(5, digits(), false, t0, granting());
            assert!(started(&out).is_none());
            assert_eq!(events(&out), [Event::CodeShown { window: 5, hidden: None }]);
            // A grant set up while a question is up: its yes gives nothing, and the question ends.
            let mut asks = Asks::default();
            let ask = allow_up(&mut asks, t0);
            let out = asks.said(ask, FromAsk::Yes, at(t0, 2_000), granting());
            assert!(events(&out).is_empty() && closes(&out, ask), "{out:?}");
            // The clock ends such a question too.
            let mut asks = Asks::default();
            let ask = allow_up(&mut asks, t0);
            assert!(closes(&asks.due(at(t0, 500), granting()), ask));
            // While the code question is up, Allow control isn't asked.
            let mut asks = Asks::default();
            code_up(&mut asks, 6, false, t0);
            assert!(started(&asks.allow(at(t0, 100), normal())).is_none());
            // A waiting question is let go when a grant comes.
            let mut asks = Asks::default();
            asks.allow(t0, away());
            assert!(started(&asks.due(at(t0, 100), granting())).is_none());
            assert!(started(&asks.due(at(t0, 200), normal())).is_none());
        }

        #[test]
        fn a_question_due_off_the_normal_desktop_waits() {
            let t0 = Instant::now();
            let mut asks = Asks::default();
            assert!(started(&asks.allow(t0, away())).is_none());
            assert!(started(&asks.due(at(t0, 5_000), away())).is_none());
            // The normal desktop again: the question is put, with its own 60 s from then.
            let (ask, question) = started(&asks.due(at(t0, 6_000), normal())).expect("put");
            assert_eq!(question, Question::Allow);
            assert_eq!(asks.deadline(), Some(at(t0, 6_000) + ALLOW_WAIT));
            // A yes while the normal desktop doesn't show can't be a click.
            asks.said(ask, STAND_IN_SHOWN, at(t0, 6_000), normal());
            assert!(events(&asks.said(ask, FromAsk::Yes, at(t0, 8_000), away())).is_empty());
            // An Allow control question that waited its 60 s is let go.
            let mut asks = Asks::default();
            asks.allow(t0, away());
            assert!(started(&asks.due(t0 + ALLOW_WAIT, away())).is_none());
            assert!(started(&asks.due(t0 + ALLOW_WAIT + MS, normal())).is_none());
            // The code question waits too, until the bond closes it.
            let mut asks = Asks::default();
            let out = asks.code(2, digits(), false, t0, away());
            assert!(started(&out).is_none() && events(&out).is_empty());
            assert!(started(&asks.due(at(t0, 1_000), normal())).is_some());
            let mut asks = Asks::default();
            asks.code(2, digits(), false, t0, away());
            asks.close_code();
            assert!(started(&asks.due(at(t0, 1_000), normal())).is_none());
        }

        #[test]
        fn only_the_pipe_made_for_this_question_counts() {
            let t0 = Instant::now();
            let mut asks = Asks::default();
            let first = allow_up(&mut asks, t0);
            // A yes from an ask that was never made, or that isn't this question's.
            for other in [0, first + 1, u64::MAX] {
                assert!(events(&asks.said(other, FromAsk::Yes, at(t0, 2_000), normal())).is_empty());
            }
            // The ask ends without an answer: closed, never yes.
            let out = asks.ended(first, at(t0, 2_000));
            assert!(closes(&out, first) && events(&out).is_empty());
            assert!(events(&asks.said(first, FromAsk::Yes, at(t0, 2_100), normal())).is_empty());
            // A new question, a new ask: the old one's yes counts for nothing.
            let second = allow_up(&mut asks, at(t0, 12_000));
            assert_ne!(second, first);
            assert!(events(&asks.said(first, FromAsk::Yes, at(t0, 14_000), normal())).is_empty());
            // Its own yes, once: a second answer, yes or no, counts for nothing.
            assert_eq!(events(&asks.said(second, FromAsk::Yes, at(t0, 14_000), normal())), [tick()]);
            assert!(asks.said(second, FromAsk::Yes, at(t0, 14_100), normal()).is_empty());
            assert!(asks.said(second, FromAsk::No, at(t0, 14_100), normal()).is_empty());
            // No, then yes: the yes is nothing.
            let third = allow_up(&mut asks, at(t0, 30_000));
            asks.said(third, FromAsk::No, at(t0, 31_500), normal());
            assert!(asks.said(third, FromAsk::Yes, at(t0, 32_000), normal()).is_empty());
            // A yes before the ask said it is up is no click.
            let (fourth, _) = started(&asks.allow(at(t0, 50_000), normal())).expect("put");
            let out = asks.said(fourth, FromAsk::Yes, at(t0, 52_000), normal());
            assert!(events(&out).is_empty() && closes(&out, fourth));
            // A face can't say yes: the word isn't its way's, and the line ends its pipe.
            let mut face = Reader::<FromFace>::new();
            assert_eq!(face.read(r#"{"y":"yes"}"#), Err(Bad::NotTheirs));
            assert!(face.ended());
        }

        #[test]
        fn the_ask_ends_after_one_answer_or_its_time() {
            let t0 = Instant::now();
            // The ask's side: after its one answer it takes nothing more.
            let mut side = AskSide::default();
            side.heard(ToAsk::Ask(Question::Allow), t0);
            assert_eq!(side.heard(ToAsk::DevClick(Button::Yes), at(t0, 1_500)), AskDoes::Last(FromAsk::Yes));
            assert_eq!(side.heard(ToAsk::DevClick(Button::No), at(t0, 1_600)), AskDoes::End);
            assert_eq!(side.deadline(), None);
            // With no answer it ends at its time: 60 s for Allow control, the bond's 2 minutes for the
            // code.
            assert_eq!(ALLOW_WAIT, Duration::from_secs(60));
            for (question, time) in [(Question::Allow, ALLOW_WAIT), (code(false), CODE_WAIT)] {
                let mut side = AskSide::default();
                side.heard(ToAsk::Ask(question), t0);
                assert_eq!(side.deadline(), Some(t0 + time));
                assert_eq!(side.tick(t0 + time - MS), AskDoes::Nothing);
                assert_eq!(side.tick(t0 + time), AskDoes::Last(FromAsk::Closed));
                assert_eq!(side.heard(ToAsk::DevClick(Button::Yes), t0 + time), AskDoes::End);
            }
            // One question to an ask: a second ends it. A first line that is no question ends it at
            // once.
            let mut side = AskSide::default();
            side.heard(ToAsk::Ask(Question::Allow), t0);
            assert_eq!(side.heard(ToAsk::Ask(Question::Allow), t0), AskDoes::Last(FromAsk::Closed));
            let mut side = AskSide::default();
            assert_eq!(side.heard(ToAsk::DevClick(Button::Yes), t0), AskDoes::End);
            // The core's side: one answer closes the ask.
            let mut asks = Asks::default();
            let ask = allow_up(&mut asks, t0);
            assert!(closes(&asks.said(ask, FromAsk::No, at(t0, 1_500), normal()), ask));
            assert_eq!(asks.deadline(), None);
            // At its time the question ends and its ask is closed; a yes after counts for nothing.
            let mut asks = Asks::default();
            let ask = allow_up(&mut asks, t0);
            assert_eq!(asks.deadline(), Some(t0 + ALLOW_WAIT));
            assert!(asks.due(t0 + ALLOW_WAIT - MS, normal()).is_empty());
            let out = asks.due(t0 + ALLOW_WAIT, normal());
            assert!(closes(&out, ask) && events(&out).is_empty());
            assert!(asks.said(ask, FromAsk::Yes, t0 + ALLOW_WAIT, normal()).is_empty());
            // A yes that comes late, before the clock ran, is no click either.
            let mut asks = Asks::default();
            let ask = allow_up(&mut asks, t0);
            assert!(events(&asks.said(ask, FromAsk::Yes, t0 + ALLOW_WAIT, normal())).is_empty());
            // The code question at the bond's 2 minutes: as its close box.
            let mut asks = Asks::default();
            let ask = code_up(&mut asks, 8, false, t0);
            let out = asks.due(t0 + CODE_WAIT, normal());
            assert!(closes(&out, ask));
            assert_eq!(events(&out), [Event::CodeAnswer { window: 8, answer: CodeAnswer::Closed }]);
            // Closed by the bond itself: the ask goes, and the bond hears nothing back.
            let mut asks = Asks::default();
            let ask = code_up(&mut asks, 9, false, t0);
            let out = asks.close_code();
            assert!(closes(&out, ask) && events(&out).is_empty());
        }

        /// A stop at the PC while a question is up ends it, and no yes after counts. A question that
        /// waits is let go.
        #[test]
        fn a_stop_at_the_pc_ends_the_question() {
            let t0 = Instant::now();
            let mut asks = Asks::default();
            let ask = allow_up(&mut asks, t0);
            let out = asks.stop(at(t0, 500));
            assert!(closes(&out, ask) && events(&out).is_empty());
            assert!(events(&asks.said(ask, FromAsk::Yes, at(t0, 2_000), normal())).is_empty());
            let mut asks = Asks::default();
            asks.allow(t0, away());
            asks.stop(at(t0, 500));
            assert!(started(&asks.due(at(t0, 600), normal())).is_none());
            // The code question ends as by its close box: the try is over.
            let mut asks = Asks::default();
            let ask = code_up(&mut asks, 4, false, t0);
            let out = asks.stop(at(t0, 3_000));
            assert!(closes(&out, ask));
            assert_eq!(events(&out), [Event::CodeAnswer { window: 4, answer: CodeAnswer::Closed }]);
            assert!(events(&asks.said(ask, FromAsk::Yes, at(t0, 3_100), normal())).is_empty());
        }

        /// An ask that ends with no answer counts as closed, never as yes. Before it said it was up,
        /// nothing was shown: the bond's code question gives its try back.
        #[test]
        fn an_ask_that_ends_without_an_answer_is_closed() {
            let t0 = Instant::now();
            let mut asks = Asks::default();
            let ask = code_up(&mut asks, 2, false, t0);
            assert_eq!(events(&asks.ended(ask, at(t0, 3_000))), [Event::CodeAnswer { window: 2, answer: CodeAnswer::Closed }]);
            let mut asks = Asks::default();
            let (ask, _) = started(&asks.code(3, digits(), false, t0, normal())).expect("put");
            assert_eq!(events(&asks.ended(ask, at(t0, 10))), [Event::CodeShown { window: 3, hidden: None }]);
            // Its `closed` is the same.
            let mut asks = Asks::default();
            let ask = allow_up(&mut asks, t0);
            let out = asks.said(ask, FromAsk::Closed, at(t0, 3_000), normal());
            assert!(closes(&out, ask) && events(&out).is_empty());
            // A pretend click goes to the ask that is up, and to no other.
            let mut asks = Asks::default();
            assert!(!asks.click(Button::Yes, false).iter().any(|said| matches!(said, AskOut::Send { .. })));
            let ask = allow_up(&mut asks, t0);
            assert_eq!(asks.click(Button::Yes, false), [AskOut::Send { ask, said: ToAsk::DevClick(Button::Yes) }]);
            // Only a code question takes `bond matches` and `bond no`.
            assert!(!asks.click(Button::Yes, true).iter().any(|said| matches!(said, AskOut::Send { .. })));
        }
    }

    /// Step 2's Part B: what a part may say (2.1), the face's sign of life (2.3), the view's number
    /// (2.4) and the face's restarts (2.9).
    #[cfg(feature = "dev")]
    mod face_life {
        use super::*;

        fn at(t0: Instant, ms: u64) -> Instant {
            t0 + Duration::from_millis(ms)
        }

        #[test]
        fn the_cap_counts_the_lines_of_the_last_second() {
            let t0 = Instant::now();
            let mut cap = LineCap::default();
            for n in 0..LINES_A_SECOND as u64 {
                assert!(cap.take(at(t0, n)), "{n}");
            }
            // One more inside the second is refused, and not counted.
            assert!(!cap.take(at(t0, 999)));
            assert!(!cap.take(at(t0, 999)));
            // A second after the first line, one place is free again.
            assert!(cap.take(at(t0, 1_000)));
            assert!(!cap.take(at(t0, 1_000)));
            assert_eq!(LINES_A_SECOND, 20);
        }

        /// What a face's reader made of one line, without its place: `Pass` keeps only the message.
        #[derive(Debug, PartialEq)]
        enum Did {
            Alive,
            Skip,
            Pass(FromFace),
            End(Option<FromFace>, bool),
        }

        fn did(line: FaceLine) -> Did {
            match line {
                FaceLine::Alive => Did::Alive,
                FaceLine::Skip => Did::Skip,
                FaceLine::Pass(said, _place) => Did::Pass(said),
                FaceLine::End { stop, untick } => Did::End(stop, untick),
            }
        }

        /// Step 2's security review, finding 3: a stop from the face is never lost to the cap of 20
        /// lines a second, to a full queue or to the face's end. It is read, its mark raised, and
        /// handed on with no place; then nothing more is read. A face that misbehaves (the cap, a
        /// full queue, a bad line) also takes access away as Allow control's untick does. Everything
        /// else keeps 2.1: past the cap or with a full queue, the line is not handed on.
        #[test]
        fn a_stop_from_the_face_is_never_lost_to_the_cap_a_full_queue_or_its_end() {
            let t0 = Instant::now();
            let believed = |_: &FromFace| true;
            let stops = [
                FromFace::StopControl,
                FromFace::StopWatching,
                FromFace::AllowOff,
                FromFace::Sleep,
                FromFace::Close,
                FromFace::Session(SessionNews::Locked),
                FromFace::Session(SessionNews::End),
            ];
            let others = [line(&FromFace::AllowAsk), line(&FromFace::Shown(Icon::Controlled, 1)), line(&FromFace::Alive), "not a line".to_string()];
            // Past the cap: a stop is read and handed on with no place, the untick after it, and
            // the pipe ends.
            for stop in stops {
                let kill = KillSwitch::default();
                kill.publish(3);
                let mut reader = FaceReader::new(2, PartQueue::new(64));
                for n in 0..LINES_A_SECOND as u64 {
                    assert_eq!(did(reader.line(&line(&FromFace::Alive), at(t0, n), false, &kill, &believed)), Did::Alive);
                }
                assert_eq!(kill.stopped(), 0);
                assert_eq!(did(reader.line(&line(&stop), at(t0, 100), false, &kill, &believed)), Did::End(Some(stop), true), "{stop:?}");
                assert_eq!(kill.stopped(), 3, "{stop:?}");
                // Nothing after it is read.
                assert_eq!(did(reader.line(&line(&FromFace::StopControl), at(t0, 5_000), false, &kill, &believed)), Did::End(None, false));
            }
            // Past the cap, anything else is not handed on, as 2.1 says; the face misbehaved, so
            // the mark goes up and Allow control is unticked.
            for text in &others {
                let kill = KillSwitch::default();
                kill.publish(3);
                let mut reader = FaceReader::new(2, PartQueue::new(64));
                for n in 0..LINES_A_SECOND as u64 {
                    reader.line(&line(&FromFace::Alive), at(t0, n), false, &kill, &believed);
                }
                assert_eq!(did(reader.line(text, at(t0, 100), false, &kill, &believed)), Did::End(None, true), "{text}");
                assert_eq!(kill.stopped(), 3, "{text}");
            }
            // A full queue: a stop is handed on with no place, its mark raised, the untick after it.
            for stop in stops {
                let kill = KillSwitch::default();
                kill.publish(5);
                let queue = PartQueue::new(1);
                let _held = queue.take().expect("a place");
                let mut reader = FaceReader::new(2, queue.clone());
                assert_eq!(did(reader.line(&line(&stop), t0, false, &kill, &believed)), Did::End(Some(stop), true), "{stop:?}");
                assert_eq!((kill.stopped(), queue.held()), (5, 1), "{stop:?}");
            }
            // Anything else with a full queue is not handed on, and unticks; a sign of life takes
            // no place.
            let kill = KillSwitch::default();
            kill.publish(5);
            let queue = PartQueue::new(1);
            let held = queue.take().expect("a place");
            let mut reader = FaceReader::new(2, queue.clone());
            assert_eq!(did(reader.line(&line(&FromFace::Alive), t0, false, &kill, &believed)), Did::Alive);
            assert_eq!(kill.stopped(), 0);
            assert_eq!(did(reader.line(&line(&FromFace::AllowAsk), t0, false, &kill, &believed)), Did::End(None, true));
            assert_eq!(kill.stopped(), 5);
            // With room, a message takes a place; a stop raises its mark first, anything else not.
            drop(held);
            let kill = KillSwitch::default();
            kill.publish(5);
            let mut reader = FaceReader::new(2, queue.clone());
            assert_eq!(did(reader.line(&line(&FromFace::AllowAsk), t0, false, &kill, &believed)), Did::Pass(FromFace::AllowAsk));
            assert_eq!((kill.stopped(), queue.held()), (0, 0));
            assert_eq!(did(reader.line(&line(&FromFace::StopControl), t0, false, &kill, &believed)), Did::Pass(FromFace::StopControl));
            assert_eq!(kill.stopped(), 5);
            // The core ends the face: a line after it is read only for a stop, which still counts.
            // The core's own end is no misbehaving: nothing is unticked.
            for stop in stops {
                let kill = KillSwitch::default();
                kill.publish(7);
                let mut reader = FaceReader::new(2, PartQueue::new(64));
                assert_eq!(did(reader.line(&line(&stop), t0, true, &kill, &believed)), Did::End(Some(stop), false), "{stop:?}");
                // A close and a session end raise their own mark, and leave the grant's.
                let marks = if matches!(stop, FromFace::Close | FromFace::Session(SessionNews::End)) { (0, 2) } else { (7, 0) };
                assert_eq!((kill.stopped(), kill.closed_face()), marks, "{stop:?}");
            }
            for text in &others {
                let kill = KillSwitch::default();
                kill.publish(7);
                let mut reader = FaceReader::new(2, PartQueue::new(64));
                assert_eq!(did(reader.line(text, t0, true, &kill, &believed)), Did::End(None, false), "{text}");
                assert_eq!(kill.stopped(), 0);
            }
            // A bad line ends the pipe and unticks; nothing after it is read, a stop neither.
            let kill = KillSwitch::default();
            kill.publish(8);
            let mut reader = FaceReader::new(2, PartQueue::new(64));
            assert_eq!(did(reader.line("not a line", t0, false, &kill, &believed)), Did::End(None, true));
            assert_eq!(kill.stopped(), 8);
            assert_eq!(did(reader.line(&line(&FromFace::StopControl), t0, false, &kill, &believed)), Did::End(None, false));
            // A line the pipe itself refuses (over 1 KB, or not text) is a bad line too.
            let kill = KillSwitch::default();
            kill.publish(8);
            let mut reader = FaceReader::new(2, PartQueue::new(64));
            assert_eq!(did(reader.bad_line(&kill)), Did::End(None, true));
            assert_eq!(kill.stopped(), 8);
            assert_eq!(did(reader.bad_line(&kill)), Did::End(None, false));
            // After the pipe ended for another reason, a bad line adds nothing.
            let kill = KillSwitch::default();
            kill.publish(8);
            let mut reader = FaceReader::new(2, PartQueue::new(64));
            reader.line(&line(&FromFace::AllowAsk), t0, true, &kill, &believed);
            assert_eq!(did(reader.bad_line(&kill)), Did::End(None, false));
            assert_eq!(kill.stopped(), 0);
            // A face's unlock the core's own read does not believe is passed over: no place, no mark.
            let kill = KillSwitch::default();
            kill.publish(9);
            let queue = PartQueue::new(4);
            let mut reader = FaceReader::new(2, queue.clone());
            let unlock = line(&FromFace::Session(SessionNews::Unlocked));
            assert_eq!(did(reader.line(&unlock, t0, false, &kill, &|said: &FromFace| *said != FromFace::Session(SessionNews::Unlocked))), Did::Skip);
            assert_eq!((kill.stopped(), queue.held()), (0, 0));
        }

        #[test]
        fn a_part_queue_holds_a_fixed_number_of_places() {
            let queue = PartQueue::new(2);
            let first = queue.take().expect("a place");
            let second = queue.take().expect("a place");
            assert!(queue.take().is_none());
            assert_eq!(queue.held(), 2);
            // A place comes back when its message goes, also from a clone of the queue.
            drop(first);
            let again = queue.clone().take().expect("a place again");
            assert!(queue.take().is_none());
            drop((second, again));
            assert_eq!(queue.held(), 0);
        }

        #[test]
        fn a_face_silent_for_2_s_is_an_end_counted_as_one() {
            let t0 = Instant::now();
            let mut life = FaceLife::new(t0);
            assert_eq!(life.start_due(t0), Some(1));
            // The core asks at once, then each second.
            assert_eq!(life.alive_due(t0), Some(1));
            assert_eq!(life.alive_due(at(t0, 500)), None);
            assert_eq!(life.alive_due(at(t0, 1_000)), Some(1));
            // The first ask still has no answer: 2 s after it, the face has ended.
            assert_eq!(life.silent(at(t0, 1_999)), None);
            assert_eq!(life.deadline(), Some(at(t0, 2_000)));
            // An answer is a sign of life for every ask before it. It is nothing for the session.
            assert_eq!(life.heard(1, FromFace::Alive, at(t0, 1_200)), FaceHeard::Drop);
            assert_eq!(life.silent(at(t0, 9_000)), None);
            // The next ask, and no answer to it: one that came before it, or from another face,
            // is none.
            assert_eq!(life.alive_due(at(t0, 2_000)), Some(1));
            assert_eq!(life.heard(1, FromFace::Alive, at(t0, 1_900)), FaceHeard::Drop);
            assert_eq!(life.heard(7, FromFace::Alive, at(t0, 3_000)), FaceHeard::Drop);
            assert_eq!(life.alive_due(at(t0, 3_000)), Some(1));
            assert_eq!(life.silent(at(t0, 3_999)), None);
            assert_eq!(life.silent(at(t0, 4_000)), Some(1));
            // Counted once: the face is ended there, and its own end after it is let go.
            let end = life.ended(1, at(t0, 4_000)).expect("counted");
            assert!(!end.third);
            assert_eq!(life.running(), None);
            assert_eq!(life.silent(at(t0, 9_000)), None);
            assert_eq!(life.alive_due(at(t0, 9_000)), None);
            assert_eq!(life.ended(1, at(t0, 4_100)), None);
            // The third silent face inside a minute ends the grant, as any third end.
            for face in 2..=3 {
                let t = at(t0, 4_000 + face * 3_000);
                assert_eq!(life.start_due(t), Some(face));
                assert_eq!(life.alive_due(t), Some(face));
                let silent = t + ALIVE_MOST;
                assert_eq!(life.silent(silent), Some(face));
                assert_eq!(life.ended(face, silent).map(|end| end.third), Some(face == 3));
            }
            // A core that sent no ask (it was busy) counts no face silent, however long.
            let mut life = FaceLife::new(t0);
            assert_eq!(life.start_due(t0), Some(1));
            assert_eq!(life.silent(at(t0, 60_000)), None);
            assert_eq!(ALIVE_MOST, Duration::from_secs(2));
            assert_eq!(ALIVE_EVERY, Duration::from_secs(1));
        }

        #[test]
        fn a_frozen_face_is_ended_and_a_new_one_started() {
            let t0 = Instant::now();
            let mut life = FaceLife::new(t0);
            assert_eq!(life.start_due(t0), Some(1));
            // Asked at once and a second later; no answer comes.
            assert_eq!(life.alive_due(t0), Some(1));
            assert_eq!(life.alive_due(at(t0, 1_000)), Some(1));
            assert_eq!(life.silent(at(t0, 2_000)), Some(1));
            // Ended: a new face is due at once, with a number of its own.
            let end = life.ended(1, at(t0, 2_000)).expect("counted");
            assert_eq!(end.start_at, at(t0, 2_000));
            assert_eq!(life.deadline(), Some(at(t0, 2_000)));
            assert_eq!(life.start_due(at(t0, 2_000)), Some(2));
            // The new face is asked at once, and its 2 s run from that ask; it answers.
            assert_eq!(life.alive_due(at(t0, 2_000)), Some(2));
            assert_eq!(life.silent(at(t0, 3_999)), None);
            assert_eq!(life.heard(2, FromFace::Alive, at(t0, 2_100)), FaceHeard::Drop);
            assert_eq!(life.silent(at(t0, 4_000)), None);
            // What the old face says now is nothing.
            assert_eq!(life.heard(1, FromFace::Alive, at(t0, 2_200)), FaceHeard::Drop);
            assert_eq!(life.heard(1, FromFace::AllowAsk, at(t0, 2_200)), FaceHeard::Drop);
            // Only one face runs at a time.
            assert_eq!(life.start_due(at(t0, 4_000)), None);
        }

        #[test]
        fn shown_counts_only_for_the_newest_view() {
            let t0 = Instant::now();
            let mut life = FaceLife::new(t0);
            assert_eq!(life.start_due(t0), Some(1));
            let first = life.view();
            let second = life.view();
            assert!(second > first);
            let shown = |n: u64| FromFace::Shown(Icon::Controlled, n);
            // The answer to an older view is old; the answer to the newest is taken, each time.
            assert_eq!(life.heard(1, shown(first), t0), FaceHeard::Old);
            assert_eq!(life.heard(1, shown(second), t0), FaceHeard::Take(shown(second)));
            assert_eq!(life.heard(1, shown(second), t0), FaceHeard::Take(shown(second)));
            // A number the core never gave is old too.
            assert_eq!(life.heard(1, shown(second + 1), t0), FaceHeard::Old);
            // Another face's is nothing.
            assert_eq!(life.heard(2, shown(second), t0), FaceHeard::Drop);
            // A new face: the numbers go on, and only its own newest counts.
            life.ended(1, at(t0, 10)).expect("counted");
            assert_eq!(life.start_due(at(t0, 10)), Some(2));
            assert_eq!(life.heard(2, shown(second), at(t0, 10)), FaceHeard::Old);
            let third = life.view();
            assert!(third > second);
            assert_eq!(life.heard(2, shown(third), at(t0, 10)), FaceHeard::Take(shown(third)));
            // The view's number is in its line, and `shown` gives it back.
            let mut view = View::new(Icon::Controlled, "Phone in control", AllowItem::On);
            view.n = third;
            assert_eq!(Reader::<ToFace>::new().read(&line(&ToFace::View(view.clone()))), Ok(ToFace::View(view)));
            assert_eq!(Reader::<FromFace>::new().read(&line(&shown(third))), Ok(shown(third)));
        }

        #[test]
        fn a_faces_other_messages_count_as_before() {
            let t0 = Instant::now();
            let mut life = FaceLife::new(t0);
            assert_eq!(life.start_due(t0), Some(1));
            // The face that runs now is heard.
            for said in [FromFace::AllowAsk, FromFace::Session(SessionNews::Unlocked), FromFace::StopControl] {
                assert_eq!(life.heard(1, said, t0), FaceHeard::Take(said), "{said:?}");
            }
            // One ended or closed is heard only when it stops something.
            assert_eq!(life.heard(9, FromFace::StopControl, t0), FaceHeard::Take(FromFace::StopControl));
            assert_eq!(life.heard(9, FromFace::AllowAsk, t0), FaceHeard::Drop);
            assert_eq!(life.heard(9, FromFace::Session(SessionNews::Unlocked), t0), FaceHeard::Drop);
        }

        #[test]
        fn after_six_ends_in_ten_minutes_no_face_until_wake_or_a_sign_in() {
            let t0 = Instant::now();
            // Six ends inside ten minutes, each far enough from the last to be started again at once.
            let mut life = FaceLife::new(t0);
            for k in 0..FACE_HOLD_ENDS as u64 {
                let t = at(t0, k * 100_000);
                assert_eq!(life.start_due(t), Some(k + 1), "{k}");
                assert!(!life.held());
                life.ended(k + 1, t).expect("counted");
            }
            assert!(life.held());
            // No face again, however long: nothing is due.
            assert_eq!(life.start_due(at(t0, 3_600_000)), None);
            assert_eq!(life.deadline(), None);
            // `wake now` lifts it: a face starts, and the count is from nothing again.
            let woke = at(t0, 3_600_000);
            life.wake(woke);
            assert!(!life.held());
            assert_eq!(life.start_due(woke), Some(7));
            life.ended(7, woke).expect("counted");
            assert!(!life.held());
            assert_eq!(life.start_due(woke), Some(8));
            // A sign-in starts a new core, with nothing held.
            assert!(!FaceLife::new(t0).held());
            // Six ends over more than ten minutes hold nothing.
            let mut life = FaceLife::new(t0);
            for k in 0..FACE_HOLD_ENDS as u64 {
                let t = at(t0, k * 130_000);
                assert_eq!(life.start_due(t), Some(k + 1), "{k}");
                life.ended(k + 1, t).expect("counted");
            }
            assert!(!life.held());
            assert_eq!((FACE_HOLD_ENDS, FACE_HOLD_WINDOW), (6, Duration::from_secs(600)));
        }

        /// Full access, build step 3, Part G (Stop 2): a close asked from outside is that face's end.
        /// The next starts at once, and the close counts as one end, under the rules there are.
        #[test]
        fn a_new_face_starts_and_the_end_is_counted_as_one() {
            let t0 = Instant::now();
            let mut life = FaceLife::new(t0);
            assert_eq!(life.start_due(t0), Some(1));
            assert_eq!(life.heard(1, FromFace::Close, t0), FaceHeard::Take(FromFace::Close));
            assert_eq!(life.ended(1, t0), Some(FaceEnd { third: false, start_at: t0 }));
            assert!(!life.asleep() && !life.held());
            // Its program's own end after it, and a second close it said, count for nothing more.
            assert_eq!(life.ended(1, at(t0, 50)), None);
            assert_eq!(life.heard(1, FromFace::Close, at(t0, 50)), FaceHeard::Drop);
            assert_eq!(life.start_due(at(t0, 60)), Some(2));
            assert_eq!(life.heard(1, FromFace::Close, at(t0, 70)), FaceHeard::Drop);
            // A session end told to a window (S1) is that face's end too: the one that runs is heard,
            // and one that is over ends no other.
            let end = FromFace::Session(SessionNews::End);
            assert_eq!(life.heard(2, end, at(t0, 70)), FaceHeard::Take(end));
            assert_eq!(life.heard(1, end, at(t0, 70)), FaceHeard::Drop);
            assert_eq!(life.running(), Some(2));
            // A close and any other end count together: the third inside a minute ends the grant.
            assert!(!life.ended(2, at(t0, 20_000)).expect("counted").third);
            assert_eq!(life.start_due(at(t0, 20_000)), Some(3));
            assert!(life.ended(3, at(t0, 40_000)).expect("counted").third);
            // Six in ten minutes hold the faces until the wake. The core is awake all the while.
            for (face, ms) in [(4, 120_000), (5, 240_000), (6, 360_000)] {
                assert!(!life.held());
                assert_eq!(life.start_due(at(t0, ms)), Some(face));
                assert!(life.ended(face, at(t0, ms)).is_some());
            }
            assert!(life.held() && !life.asleep());
            assert_eq!((life.running(), life.start_due(at(t0, 3_600_000))), (None, None));
            life.wake(at(t0, 3_600_000));
            assert_eq!(life.start_due(at(t0, 3_600_000)), Some(7));
        }

        #[test]
        fn stop_rigwake_screen_closes_the_face_uncounted_until_the_wake() {
            let t0 = Instant::now();
            let mut life = FaceLife::new(t0);
            assert_eq!(life.start_due(t0), Some(1));
            assert_eq!(life.closed(), Some(1));
            assert!(life.asleep());
            assert_eq!(life.start_due(at(t0, 60_000)), None);
            assert_eq!(life.deadline(), None);
            // Not an end: its own end after it is let go.
            assert_eq!(life.ended(1, t0), None);
            life.wake(at(t0, 60_000));
            assert!(!life.asleep());
            assert_eq!(life.start_due(at(t0, 60_000)), Some(2));
            // A wake while a face runs changes nothing.
            life.wake(at(t0, 61_000));
            assert_eq!(life.running(), Some(2));
            assert_eq!(life.start_due(at(t0, 61_000)), None);
        }
    }

    /// Stage 3, build step 2, Part D: the away question and the away code's window, at the core's
    /// judge (`Asks`) and at the ask's stand-in (`AskSide`). Reading 7 of
    /// docs/superpowers/plans/2026-12-21-rigwake-screen-stage3-step2-safety.md.
    #[cfg(feature = "dev")]
    mod away_asks {
        use super::*;
        use crate::away::Until;
        use crate::bond::Hidden;

        fn at(t0: Instant, ms: u64) -> Instant {
            t0 + Duration::from_millis(ms)
        }

        /// The PC as the away question may be put: bonded, unticked, no grant, the normal desktop.
        fn normal() -> Facts {
            Facts { granting: false, allow: false, away: false, bonded: true, desktop: true, end_lock: true }
        }

        fn started(out: &[AskOut]) -> Option<(u64, Question)> {
            out.iter().find_map(|said| match said {
                AskOut::Start { ask, question } => Some((*ask, *question)),
                _ => None,
            })
        }

        /// What `out` gives on the away path: the answer's end, the tick, or the files' end.
        fn given(out: &[AskOut]) -> Vec<AskOut> {
            out.iter().filter(|said| matches!(said, AskOut::AwayGiven { .. } | AskOut::AwayShown { .. } | AskOut::AwayNotShown)).cloned().collect()
        }

        /// The away question put at `t` and up: the ask's number.
        fn away_up(asks: &mut Asks, t: Instant) -> u64 {
            let (ask, question) = started(&asks.away(t, normal())).expect("the question is put");
            assert_eq!(question, Question::Away);
            assert_eq!(asks.said(ask, STAND_IN_SHOWN, t, normal()), [AskOut::Shown { q: "away", hidden: Hidden::NoWindow, high: false }]);
            ask
        }

        /// The away code's window for `until` put at `t`, not yet up: the ask's number.
        fn code_put(asks: &mut Asks, until: Until, t: Instant) -> u64 {
            let (ask, question) = started(&asks.away_code(away_digits(), until, t, normal())).expect("the window is put");
            assert_eq!(question, Question::AwayCode { digits: away_digits() });
            ask
        }

        #[test]
        fn away_is_asked_only_with_a_bond_unticked_and_no_grant() {
            let t0 = Instant::now();
            for (facts, why) in [
                (Facts { away: true, ..normal() }, "ticked"),
                (Facts { bonded: false, ..normal() }, "no_bond"),
                (Facts { granting: true, ..normal() }, "granting"),
            ] {
                let mut asks = Asks::default();
                assert_eq!(asks.away(t0, facts), [AskOut::Log { what: "refused", q: "away", why }], "{why}");
            }
            // Allow control ticked is no reason not to ask.
            let mut asks = Asks::default();
            assert!(started(&asks.away(t0, Facts { allow: true, ..normal() })).is_some());
            // A question up, or one in the last 10 s, refuses the next.
            let mut asks = Asks::default();
            let ask = away_up(&mut asks, t0);
            assert_eq!(asks.away(at(t0, 100), normal()), [AskOut::Log { what: "refused", q: "away", why: "busy" }]);
            assert_eq!(asks.allow(at(t0, 100), normal()), [AskOut::Log { what: "refused", q: "allow", why: "busy" }]);
            asks.said(ask, FromAsk::No, at(t0, 2_000), normal());
            assert_eq!(asks.away(at(t0, 11_999), normal()), [AskOut::Log { what: "refused", q: "away", why: "again" }]);
            assert!(started(&asks.away(at(t0, 12_000), normal())).is_some());
            // Away from the normal desktop it waits, and goes up once the desktop is back.
            let mut asks = Asks::default();
            assert_eq!(asks.away(t0, Facts { desktop: false, ..normal() }), [AskOut::Log { what: "waits", q: "away", why: "desktop" }]);
            let (_, question) = started(&asks.due(at(t0, 500), normal())).expect("put once the desktop is back");
            assert_eq!(question, Question::Away);
            // One that waits is let go once ticked, at a grant, or at its 60 s.
            for (facts, ms, why) in [(Facts { away: true, ..normal() }, 500, "ticked"), (Facts { granting: true, ..normal() }, 500, "granting"), (normal(), 60_000, "time")] {
                let mut asks = Asks::default();
                asks.away(t0, Facts { desktop: false, ..normal() });
                let facts = Facts { desktop: false, ..facts };
                assert_eq!(asks.due(at(t0, ms), facts), [AskOut::Log { what: "dropped", q: "away", why }], "{why}");
            }
        }

        #[test]
        fn a_grant_closes_both_away_questions() {
            let t0 = Instant::now();
            let granting = Facts { granting: true, ..normal() };
            // The away question up: closed, nothing given.
            let mut asks = Asks::default();
            let ask = away_up(&mut asks, t0);
            let out = asks.due(at(t0, 500), granting);
            assert_eq!(out, [AskOut::Close { ask }, AskOut::Log { what: "over", q: "away", why: "granting" }]);
            // The away code's window, put while a grant is live: refused, and its files go.
            let mut asks = Asks::default();
            assert_eq!(asks.away_code(away_digits(), Until::Day, t0, granting), [AskOut::Log { what: "refused", q: "away_code", why: "granting" }, AskOut::AwayNotShown]);
            // Up but not yet shown: closed, and its files go.
            let mut asks = Asks::default();
            let ask = code_put(&mut asks, Until::Day, t0);
            let out = asks.due(at(t0, 500), granting);
            assert!(out.contains(&AskOut::Close { ask }));
            assert_eq!(given(&out), [AskOut::AwayNotShown]);
            // Shown, the tick stands: the grant closes the window and takes nothing more.
            let mut asks = Asks::default();
            let ask = code_put(&mut asks, Until::Day, t0);
            assert_eq!(given(&asks.said(ask, STAND_IN_SHOWN, at(t0, 100), normal())), [AskOut::AwayShown { until: Until::Day }]);
            let out = asks.due(at(t0, 500), granting);
            assert!(out.contains(&AskOut::Close { ask }));
            assert_eq!(given(&out), []);
            // An answer at a grant gives nothing, as a yes at a grant.
            let mut asks = Asks::default();
            let ask = away_up(&mut asks, t0);
            assert_eq!(given(&asks.said(ask, FromAsk::Day, at(t0, 2_000), granting)), []);
            // Waiting while a grant comes: let go, its files gone.
            let mut asks = Asks::default();
            asks.away_code(away_digits(), Until::Week, t0, Facts { desktop: false, ..normal() });
            assert_eq!(given(&asks.due(at(t0, 100), Facts { desktop: false, ..granting })), [AskOut::AwayNotShown]);
        }

        #[test]
        fn a_click_in_the_dead_second_counts_for_nothing() {
            let t0 = Instant::now();
            // The ask's side: each of the four buttons is dead its first second; after it, the click is
            // its answer. The away question has no Yes: a click there is nothing at any time.
            for (button, answer) in [(Button::Day, FromAsk::Day), (Button::Week, FromAsk::Week), (Button::Open, FromAsk::Open), (Button::No, FromAsk::No)] {
                let mut side = AskSide::default();
                assert_eq!(side.heard(ToAsk::Ask(Question::Away), t0), AskDoes::Say(STAND_IN_SHOWN));
                for ms in [0, 1, 500, 999] {
                    assert_eq!(side.heard(ToAsk::DevClick(button), at(t0, ms)), AskDoes::Nothing, "{button:?} at {ms}");
                }
                assert_eq!(side.heard(ToAsk::DevClick(Button::Yes), at(t0, 1_000)), AskDoes::Nothing);
                assert_eq!(side.heard(ToAsk::DevClick(button), at(t0, 1_000)), AskDoes::Last(answer));
            }
            // The away code's window: Done only, after its dead second.
            let mut side = AskSide::default();
            side.heard(ToAsk::Ask(Question::AwayCode { digits: away_digits() }), t0);
            assert_eq!(side.heard(ToAsk::DevClick(Button::Yes), at(t0, 999)), AskDoes::Nothing);
            for button in [Button::No, Button::Day, Button::Week, Button::Open] {
                assert_eq!(side.heard(ToAsk::DevClick(button), at(t0, 1_000)), AskDoes::Nothing, "{button:?}");
            }
            assert_eq!(side.heard(ToAsk::DevClick(Button::Yes), at(t0, 1_000)), AskDoes::Last(FromAsk::Yes));
            // The core's side: an answer sooner than a click can come gives nothing, and ends it.
            for answer in [FromAsk::Day, FromAsk::Week, FromAsk::Open] {
                let mut asks = Asks::default();
                let ask = away_up(&mut asks, t0);
                let out = asks.said(ask, answer, at(t0, 999), normal());
                assert_eq!(out, [AskOut::Close { ask }, AskOut::Log { what: "over", q: "away", why: "too_soon" }], "{answer:?}");
                assert_eq!(given(&asks.said(ask, answer, at(t0, 1_500), normal())), []);
            }
            // A yes, which the away question has no button for, is no click at any time.
            let mut asks = Asks::default();
            let ask = away_up(&mut asks, t0);
            let out = asks.said(ask, FromAsk::Yes, at(t0, 5_000), normal());
            assert_eq!(out, [AskOut::Close { ask }, AskOut::Log { what: "over", q: "away", why: "no_button" }]);
            // Nor are the three answers at the away code's window.
            let mut asks = Asks::default();
            let ask = code_put(&mut asks, Until::Day, t0);
            asks.said(ask, STAND_IN_SHOWN, t0, normal());
            let out = asks.said(ask, FromAsk::Week, at(t0, 5_000), normal());
            assert_eq!(out, [AskOut::Close { ask }, AskOut::Log { what: "over", q: "away_code", why: "no_button" }]);
        }

        #[test]
        fn each_of_the_three_answers_gives_its_end_time() {
            let t0 = Instant::now();
            for (answer, until, word, end) in [
                (FromAsk::Day, Until::Day, "day", 1_000 + 86_400),
                (FromAsk::Week, Until::Week, "week", 1_000 + 7 * 86_400),
                (FromAsk::Open, Until::Open, "open", 0),
            ] {
                let mut asks = Asks::default();
                let ask = away_up(&mut asks, t0);
                let out = asks.said(ask, answer, at(t0, 1_000), normal());
                assert_eq!(out, [AskOut::Close { ask }, AskOut::Log { what: "over", q: "away", why: word }, AskOut::AwayGiven { until }]);
                assert_eq!(until.end(1_000), end);
                assert_eq!(until.word(), word);
                // Its window's 60 s, as Allow control's.
                assert_eq!(ask_time(Question::Away), ALLOW_WAIT);
            }
            assert_eq!(ask_time(Question::AwayCode { digits: away_digits() }), AWAY_CODE_WAIT);
        }

        #[test]
        fn cancel_close_and_time_give_nothing() {
            let t0 = Instant::now();
            for (said, ms, why) in [(Some(FromAsk::No), 1_000, "no"), (Some(FromAsk::Closed), 1_000, "closed"), (None, 60_000, "time")] {
                let mut asks = Asks::default();
                let ask = away_up(&mut asks, t0);
                let out = match said {
                    Some(said) => asks.said(ask, said, at(t0, ms), normal()),
                    None => asks.due(at(t0, ms), normal()),
                };
                assert_eq!(out, [AskOut::Close { ask }, AskOut::Log { what: "over", q: "away", why }], "{why}");
            }
            // A stop at the PC, the ask's end, and an answer late or before it was up.
            let mut asks = Asks::default();
            let ask = away_up(&mut asks, t0);
            assert_eq!(given(&asks.stop(at(t0, 2_000))), []);
            let mut asks = Asks::default();
            let ask_gone = away_up(&mut asks, t0);
            assert_eq!(given(&asks.ended(ask_gone, at(t0, 2_000))), []);
            let mut asks = Asks::default();
            let late = away_up(&mut asks, t0);
            assert_eq!(given(&asks.said(late, FromAsk::Day, at(t0, 60_000), normal())), []);
            let mut asks = Asks::default();
            let (unshown, _) = started(&asks.away(t0, normal())).expect("put");
            assert_eq!(given(&asks.said(unshown, FromAsk::Day, at(t0, 2_000), normal())), []);
            // A stop lets one that waits go too.
            let mut asks = Asks::default();
            asks.away(t0, Facts { desktop: false, ..normal() });
            assert_eq!(asks.stop(t0), [AskOut::Log { what: "dropped", q: "away", why: "stop" }]);
            let _ = ask;
        }

        /// The code is no part of the away question, and its answer carries none: the core makes it
        /// only at `AwayGiven`, and puts its window with it.
        #[test]
        fn the_code_is_made_only_after_the_answer() {
            let t0 = Instant::now();
            assert_eq!(line(&ToAsk::Ask(Question::Away)), r#"{"y":"ask","q":"away"}"#);
            let mut asks = Asks::default();
            let ask = away_up(&mut asks, t0);
            let out = asks.said(ask, FromAsk::Week, at(t0, 1_000), normal());
            assert_eq!(given(&out), [AskOut::AwayGiven { until: Until::Week }]);
            assert!(started(&out).is_none(), "no window before the core made the code");
            let ask = code_put(&mut asks, Until::Week, at(t0, 1_100));
            assert!(ask > 0);
        }

        #[test]
        fn the_tick_stands_only_once_the_code_window_is_shown() {
            let t0 = Instant::now();
            // Put: nothing yet. Shown: the tick, once. Done: nothing more.
            let mut asks = Asks::default();
            let ask = code_put(&mut asks, Until::Open, t0);
            let shown = asks.said(ask, STAND_IN_SHOWN, at(t0, 100), normal());
            assert_eq!(shown, [AskOut::Shown { q: "away_code", hidden: Hidden::NoWindow, high: false }, AskOut::AwayShown { until: Until::Open }]);
            assert_eq!(asks.said(ask, STAND_IN_SHOWN, at(t0, 200), normal()), []);
            let done = asks.said(ask, FromAsk::Yes, at(t0, 1_100), normal());
            assert_eq!(done, [AskOut::Close { ask }, AskOut::Log { what: "over", q: "away_code", why: "yes" }]);
            // Its 2 minutes, after shown: closed, the tick stays.
            let mut asks = Asks::default();
            let ask = code_put(&mut asks, Until::Day, t0);
            asks.said(ask, STAND_IN_SHOWN, t0, normal());
            assert_eq!(asks.due(at(t0, 119_999), normal()), []);
            assert_eq!(given(&asks.due(at(t0, 120_000), normal())), []);
            // Never shown: closed, its time, its end, a stop, a code question, each lets the files go.
            for end in 0..5 {
                let mut asks = Asks::default();
                let ask = code_put(&mut asks, Until::Day, t0);
                let out = match end {
                    0 => asks.said(ask, FromAsk::Closed, at(t0, 100), normal()),
                    1 => asks.due(at(t0, 120_000), normal()),
                    2 => asks.ended(ask, at(t0, 100)),
                    3 => asks.stop(at(t0, 100)),
                    _ => asks.said(ask, FromAsk::Yes, at(t0, 1_500), normal()),
                };
                assert_eq!(given(&out), [AskOut::AwayNotShown], "end {end}");
            }
            // Waiting for the desktop at its 2 minutes, or behind a code question.
            let mut asks = Asks::default();
            asks.away_code(away_digits(), Until::Day, t0, Facts { desktop: false, ..normal() });
            assert_eq!(given(&asks.due(at(t0, 119_999), Facts { desktop: false, ..normal() })), []);
            assert_eq!(given(&asks.due(at(t0, 120_000), Facts { desktop: false, ..normal() })), [AskOut::AwayNotShown]);
            let mut asks = Asks::default();
            asks.away_code(away_digits(), Until::Day, t0, Facts { desktop: false, ..normal() });
            assert_eq!(given(&asks.code(3, digits(), false, at(t0, 100), Facts { desktop: false, ..normal() })), [AskOut::AwayNotShown]);
        }

        #[test]
        fn a_window_windows_would_not_hide_leaves_away_off_and_no_files() {
            let t0 = Instant::now();
            // The installed core takes only a window left out of capture, or black in it, at high.
            for (hidden, high, why) in [(Hidden::NoWindow, true, "not_hidden"), (Hidden::Exclude, false, "not_high"), (Hidden::Monitor, false, "not_high")] {
                let mut asks = Asks::with_rule(ShownRule::Window);
                let ask = code_put(&mut asks, Until::Week, t0);
                let out = asks.said(ask, FromAsk::Shown { hidden, high }, at(t0, 100), normal());
                assert_eq!(out, [AskOut::Close { ask }, AskOut::Log { what: "over", q: "away_code", why }, AskOut::AwayNotShown], "{hidden:?} {high}");
            }
            for hidden in [Hidden::Exclude, Hidden::Monitor] {
                let mut asks = Asks::with_rule(ShownRule::Window);
                let ask = code_put(&mut asks, Until::Week, t0);
                assert_eq!(given(&asks.said(ask, FromAsk::Shown { hidden, high: true }, at(t0, 100), normal())), [AskOut::AwayShown { until: Until::Week }]);
            }
        }

        /// The away code's digits go only in its question, on the core's way to the ask: never in a
        /// line of the face's ways, a log out, or any Debug text of the judge's.
        #[test]
        fn no_line_and_no_debug_text_holds_the_digits() {
            let t0 = Instant::now();
            let mut asks = Asks::default();
            let ask = code_put(&mut asks, Until::Day, t0);
            let mut outs = asks.said(ask, STAND_IN_SHOWN, t0, normal());
            outs.extend(asks.said(ask, FromAsk::Yes, at(t0, 1_500), normal()));
            outs.extend(asks.away_code(away_digits(), Until::Day, at(t0, 2_000), normal()));
            outs.extend(asks.stop(at(t0, 2_100)));
            for out in &outs {
                assert!(!format!("{out:?}").contains("482913"), "{out:?}");
            }
            assert!(!format!("{asks:?}").contains("482913"));
            assert!(!format!("{:?}", Question::AwayCode { digits: away_digits() }).contains("482913"));
            assert!(!format!("{:?}", away_digits()).contains("482913"));
            assert_eq!(away_digits().text(), "482913");
            // The ask's own side keeps them out of what it says.
            let mut side = AskSide::default();
            let said = side.heard(ToAsk::Ask(Question::AwayCode { digits: away_digits() }), t0);
            assert!(!format!("{said:?}").contains("482913"));
        }

        #[test]
        fn the_digits_reach_the_ask_only_over_its_pipe() {
            // The question with them is the core's to the ask, and no face reads it.
            let text = line(&ToAsk::Ask(Question::AwayCode { digits: away_digits() }));
            assert!(text.contains("482913"));
            assert_eq!(Reader::<ToAsk>::new().read(&text), Ok(ToAsk::Ask(Question::AwayCode { digits: away_digits() })));
            for way in [Way::CoreToFace, Way::FaceToCore, Way::AskToCore] {
                assert_eq!(read_on(way, &text), Err(Bad::NotTheirs), "{way:?}");
            }
            // Six ASCII digits, and nothing else beside the question's word.
            for bad in [r#""48291""#, r#""4829133""#, r#""48291a""#, "482913", "null"] {
                let text = format!(r#"{{"y":"ask","q":"away_code","digits":{bad}}}"#);
                assert_eq!(Reader::<ToAsk>::new().read(&text), Err(Bad::Fields), "{text}");
            }
            for bad in [r#"{"y":"ask","q":"away_code","digits":"482913","again":false}"#, r#"{"y":"ask","q":"away","digits":"482913"}"#] {
                assert_eq!(Reader::<ToAsk>::new().read(bad), Err(Bad::Fields), "{bad}");
            }
        }

        /// Rule 9: the face's untick raises the stopped mark on the thread that heard it, before the
        /// session hears it; its ask raises nothing.
        #[test]
        fn away_off_raises_the_stop_mark_where_it_is_heard() {
            let kill = KillSwitch::default();
            kill.publish(3);
            assert!(raise_if_stop(&kill, 2, &FromFace::AwayOff));
            assert_eq!((kill.stopped(), kill.closed_face()), (3, 0));
            let kill = KillSwitch::default();
            kill.publish(3);
            assert!(!raise_if_stop(&kill, 2, &FromFace::AwayAsk));
            assert_eq!((kill.stopped(), kill.closed_face()), (0, 0));
        }

        /// The face can ask and can take away, never give: no word of its way says an answer or a
        /// tick, and its two words carry nothing.
        #[test]
        fn allow_away_is_no_word_a_face_can_say() {
            for word in ["day", "week", "open", "yes", "away_on", "away", "until", "away_code"] {
                assert!(!may_say(Way::FaceToCore, word), "{word}");
            }
            for text in [
                r#"{"y":"away_ask","until":"day"}"#,
                r#"{"y":"away_ask","on":true}"#,
                r#"{"y":"away_off","on":true}"#,
                r#"{"y":"day"}"#,
                r#"{"y":"away_on"}"#,
            ] {
                assert!(Reader::<FromFace>::new().read(text).is_err(), "{text}");
            }
            // The ask's three answers are the ask's alone.
            for word in ["day", "week", "open"] {
                assert!(may_say(Way::AskToCore, word) && !may_say(Way::CoreToFace, word), "{word}");
            }
        }
    }

    /// The untick of Lock the PC after away control (the unlock and end-lock plan, part H5): the
    /// question's rules are Allow control's.
    #[cfg(feature = "dev")]
    mod end_lock_asks {
        use super::*;
        use crate::session::Event;

        fn at(t0: Instant, ms: u64) -> Instant {
            t0 + Duration::from_millis(ms)
        }

        /// The PC as the question may be put: bonded, the lock ticked, no grant, the normal desktop.
        fn normal() -> Facts {
            Facts { granting: false, allow: true, away: true, bonded: true, desktop: true, end_lock: true }
        }

        fn started(out: &[AskOut]) -> Option<(u64, Question)> {
            out.iter().find_map(|said| match said {
                AskOut::Start { ask, question } => Some((*ask, *question)),
                _ => None,
            })
        }

        fn line_of(what: &'static str, why: &'static str) -> AskOut {
            AskOut::Log { what, q: "end_lock", why }
        }

        /// The question put at `t`, not yet up: the ask's number.
        fn put(asks: &mut Asks, t: Instant) -> u64 {
            let (ask, question) = started(&asks.end_lock(t, normal())).expect("the question is put");
            assert_eq!(question, Question::EndLock);
            ask
        }

        /// The same, and up.
        fn up(asks: &mut Asks, t: Instant) -> u64 {
            let ask = put(asks, t);
            let shown = AskOut::Shown { q: "end_lock", hidden: bond::Hidden::NoWindow, high: false };
            assert_eq!(asks.said(ask, STAND_IN_SHOWN, t, normal()), [shown]);
            ask
        }

        fn untick() -> AskOut {
            AskOut::Event(Event::EndLock { on: false, by: "ask" })
        }

        #[test]
        fn end_lock_ask_is_refused_as_allow_is() {
            let t0 = Instant::now();
            for (facts, why) in [
                (Facts { end_lock: false, ..normal() }, "unticked"),
                (Facts { bonded: false, ..normal() }, "no_bond"),
                (Facts { granting: true, ..normal() }, "granting"),
            ] {
                let mut asks = Asks::default();
                assert_eq!(asks.end_lock(t0, facts), [line_of("refused", why)], "{why}");
            }
            // A question up, or one of its own in the last 10 s, refuses the next.
            let mut asks = Asks::default();
            let ask = up(&mut asks, t0);
            assert_eq!(asks.end_lock(at(t0, 100), normal()), [line_of("refused", "busy")]);
            asks.said(ask, FromAsk::No, at(t0, 2_000), normal());
            assert_eq!(asks.end_lock(at(t0, 11_999), normal()), [line_of("refused", "again")]);
            assert!(started(&asks.end_lock(at(t0, 12_000), normal())).is_some());
            // Away from the normal desktop it waits, and goes up once the desktop is back.
            let other = |facts: Facts| Facts { desktop: false, ..facts };
            let mut asks = Asks::default();
            assert_eq!(asks.end_lock(t0, other(normal())), [line_of("waits", "desktop")]);
            assert_eq!(asks.deadline(), Some(t0 + ALLOW_WAIT));
            assert_eq!(started(&asks.due(at(t0, 500), normal())).map(|(_, question)| question), Some(Question::EndLock));
            // One that waits is let go once unticked, at a grant, at its 60 s, at a stop, and for the
            // bond's code; the next then waits its 10 s.
            for (facts, ms, why) in [
                (Facts { end_lock: false, ..normal() }, 500, "unticked"),
                (Facts { granting: true, ..normal() }, 500, "granting"),
                (normal(), 60_000, "time"),
            ] {
                let mut asks = Asks::default();
                asks.end_lock(t0, other(normal()));
                assert_eq!(asks.due(at(t0, ms), other(facts)), [line_of("dropped", why)], "{why}");
                assert_eq!(asks.end_lock(at(t0, ms + 9_999), normal()), [line_of("refused", "again")], "{why}");
            }
            let mut asks = Asks::default();
            asks.end_lock(t0, other(normal()));
            assert_eq!(asks.stop(t0), [line_of("dropped", "stop")]);
            let mut asks = Asks::default();
            asks.end_lock(t0, other(normal()));
            assert_eq!(asks.code(3, digits(), false, at(t0, 100), other(normal()))[0], line_of("dropped", "code"));
        }

        #[test]
        fn a_yes_counts_only_shown_after_the_dead_time_on_the_desktop_with_no_grant() {
            let t0 = Instant::now();
            // The one yes that unticks.
            let mut asks = Asks::default();
            let ask = up(&mut asks, t0);
            let out = asks.said(ask, FromAsk::Yes, at(t0, 1_000), normal());
            assert_eq!(out, [AskOut::Close { ask }, line_of("over", "yes"), untick()]);
            // Any other gives nothing, and a second answer none either.
            for (facts, ms, why) in [
                (normal(), 999, "too_soon"),
                (normal(), 60_000, "late"),
                (Facts { granting: true, ..normal() }, 2_000, "granting"),
                (Facts { desktop: false, ..normal() }, 2_000, "desktop"),
                // Asked for a pairing that has gone: a new one starts ticked, and stays so.
                (Facts { bonded: false, ..normal() }, 2_000, "no_bond"),
            ] {
                let mut asks = Asks::default();
                let ask = up(&mut asks, t0);
                assert_eq!(asks.said(ask, FromAsk::Yes, at(t0, ms), facts), [AskOut::Close { ask }, line_of("over", why)], "{why}");
                assert_eq!(asks.said(ask, FromAsk::Yes, at(t0, 2_000), normal()), []);
            }
            let mut asks = Asks::default();
            let ask = put(&mut asks, t0);
            assert_eq!(asks.said(ask, FromAsk::Yes, at(t0, 2_000), normal()), [AskOut::Close { ask }, line_of("over", "unshown")]);
            // Cancel, the close box, the time, a stop, the ask's end and a grant leave it ticked.
            for end in 0..6 {
                let mut asks = Asks::default();
                let ask = up(&mut asks, t0);
                let out = match end {
                    0 => asks.said(ask, FromAsk::No, at(t0, 2_000), normal()),
                    1 => asks.said(ask, FromAsk::Closed, at(t0, 2_000), normal()),
                    2 => asks.due(at(t0, 60_000), normal()),
                    3 => asks.stop(at(t0, 2_000)),
                    4 => asks.ended(ask, at(t0, 2_000)),
                    _ => asks.due(at(t0, 2_000), Facts { granting: true, ..normal() }),
                };
                assert!(!out.iter().any(|said| matches!(said, AskOut::Event(_))), "{end}: {out:?}");
                assert!(out.contains(&AskOut::Close { ask }), "{end}: {out:?}");
            }
            // The window's two buttons, each dead its first second; another button is no click.
            assert_eq!(buttons(Question::EndLock), [Button::No, Button::Yes]);
            assert_eq!(ask_time(Question::EndLock), ALLOW_WAIT);
            for button in BUTTONS {
                assert_eq!(dead_for(Question::EndLock, button), DEAD_TIME, "{button:?}");
            }
            let mut asks = Asks::default();
            let ask = up(&mut asks, t0);
            assert_eq!(asks.said(ask, FromAsk::Day, at(t0, 2_000), normal()), [AskOut::Close { ask }, line_of("over", "no_button")]);
            // The installed core takes only a window hidden from capture, at high.
            let mut asks = Asks::with_rule(ShownRule::Window);
            let ask = put(&mut asks, t0);
            let shown = FromAsk::Shown { hidden: bond::Hidden::Exclude, high: false };
            assert_eq!(asks.said(ask, shown, t0, normal()), [AskOut::Close { ask }, line_of("over", "not_high")]);
        }

        /// The face can ask for the untick, and tick: no word of its way unticks, and its two words
        /// carry nothing.
        #[test]
        fn no_face_word_unticks_the_lock() {
            for word in ["end_lock", "end_lock_off", "end_lock_yes", "nolock", "yes"] {
                assert!(!may_say(Way::FaceToCore, word), "{word}");
            }
            for text in [
                r#"{"y":"end_lock_ask","on":false}"#,
                r#"{"y":"end_lock_on","on":false}"#,
                r#"{"y":"end_lock_off"}"#,
                r#"{"y":"end_lock","on":false}"#,
            ] {
                assert!(Reader::<FromFace>::new().read(text).is_err(), "{text}");
            }
            for said in [FromFace::EndLockAsk, FromFace::EndLockOn] {
                let kill = KillSwitch::default();
                kill.publish(3);
                assert!(!raise_if_stop(&kill, 2, &said));
                assert_eq!((kill.stopped(), kill.closed_face()), (0, 0), "{said:?}");
            }
            // The question goes only on the core's way to the ask.
            let text = line(&ToAsk::Ask(Question::EndLock));
            for way in [Way::CoreToFace, Way::FaceToCore, Way::AskToCore] {
                assert_eq!(read_on(way, &text), Err(Bad::NotTheirs), "{way:?}");
            }
            assert_eq!(Reader::<ToAsk>::new().read(r#"{"y":"ask","q":"end_lock","on":false}"#), Err(Bad::Fields));
        }
    }
}
