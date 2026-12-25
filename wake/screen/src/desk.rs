//! The change of desktop: what control does and what the picture shows when the input desktop
//! changes, for each reach, as a pure table. Control applies it (`Control::desktop`). And which
//! desktop it is: `classify`, from the input desktop's name, who is signed in and the core's own
//! read of the lock. Pure, in every build. A watcher (`Watch`) looks at the desktop, and the
//! `Feed` tells each change. The installed build's watcher is a thread of its own (`watch`, with
//! local/desk.rs's reads); the development build's is its test commands `desktop
//! prompt|lock|signin|normal`. With no watcher the core stays on the normal desktop, and a lock is
//! the lock it was before. `Stand` is a thread's move from one desktop to another, with the calls
//! handed in.
//!
//! Design: "When the desktop changes" and "Reach: what the gate lets through" in
//! docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md. Under `normal` every row
//! is stage 2's: a prompt suspends, as `secure on` does, and a lock or the sign-in screen ends the
//! grant, as `lock on` does.

#[cfg(any(test, feature = "dev"))]
use std::sync::Arc;
#[cfg(any(test, feature = "dev"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::channel::{CtlNo, Screen};
use crate::input::gate::Reach;
use crate::input::target::Stands;

/// After a move to the secure desktop where control goes on, presses, keys, the wheel and text wait
/// this long from the new epoch's first good packet: the phone's user sees the prompt before
/// anything can press it. Moves pass. Design: "The wait after a move to the secure desktop".
pub const SECURE_WAIT: Duration = Duration::from_secs(1);

/// The input desktop, as control knows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Desk {
    /// The normal desktop, where the face shows the red icon.
    #[default]
    Normal,
    /// A permission prompt, on the secure desktop.
    Prompt,
    /// The lock screen, on the secure desktop.
    Lock,
    /// The sign-in screen, on the secure desktop.
    Signin,
    /// A desktop the input thread can't move to (the screen saver's, if it won't open).
    Unreachable,
}

impl Desk {
    pub const ALL: [Desk; 5] = [Desk::Normal, Desk::Prompt, Desk::Lock, Desk::Signin, Desk::Unreachable];

    /// The secure desktop: a permission prompt, the lock screen or the sign-in screen.
    pub fn secure(self) -> bool {
        matches!(self, Desk::Prompt | Desk::Lock | Desk::Signin)
    }

    /// Its word in the log and in the test commands.
    pub fn word(self) -> &'static str {
        match self {
            Desk::Normal => "normal",
            Desk::Prompt => "prompt",
            Desk::Lock => "lock",
            Desk::Signin => "signin",
            Desk::Unreachable => "unreachable",
        }
    }

    /// Its label on the page: `state`'s `d`. Only Windows' own three screens have one.
    pub fn screen(self) -> Option<Screen> {
        match self {
            Desk::Prompt => Some(Screen::Prompt),
            Desk::Lock => Some(Screen::Lock),
            Desk::Signin => Some(Screen::Signin),
            Desk::Normal | Desk::Unreachable => None,
        }
    }
}

// ---- Which desktop it is ------------------------------------------------------------------------

/// The input desktop's name, as one of five fixed words. The name itself goes no further.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeskName {
    /// The desktop the programs are on.
    #[default]
    Default,
    /// Windows' secure desktop: a permission prompt, the lock screen, the sign-in screen, and the
    /// screen of Ctrl+Alt+Del.
    Winlogon,
    /// The screen saver's. No move to it is tried.
    ScreenSaver,
    /// Any other name.
    Other,
    /// Windows gave no name.
    Unread,
}

impl DeskName {
    /// From the name Windows gives. Windows compares these names in any case of letters.
    pub fn of(name: Option<&str>) -> DeskName {
        let Some(name) = name else { return DeskName::Unread };
        for (known, read) in [("Default", DeskName::Default), ("Winlogon", DeskName::Winlogon), ("Screen-saver", DeskName::ScreenSaver)] {
            if name.eq_ignore_ascii_case(known) {
                return read;
            }
        }
        DeskName::Other
    }

    /// Whether the watcher asks who is signed in: only the secure desktop's screen depends on it.
    pub fn asks_who(self) -> bool {
        self == DeskName::Winlogon
    }

    /// Its word in the log.
    pub fn word(self) -> &'static str {
        match self {
            DeskName::Default => "default",
            DeskName::Winlogon => "winlogon",
            DeskName::ScreenSaver => "screensaver",
            DeskName::Other => "other",
            DeskName::Unread => "unread",
        }
    }
}

/// What a watcher sees at one look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub name: DeskName,
    /// Whether someone is signed in at the core's session. None when Windows can't say.
    pub signed_in: Option<bool>,
}

/// The watcher of the input desktop. It only reads, and it decides nothing: `Feed` does.
pub trait Watch {
    fn look(&mut self) -> Look;
}

/// How often the watcher looks.
pub const LOOK_EVERY: Duration = Duration::from_millis(100);

/// The watcher's thread: a look, told when it differs from the one before (the first always), then a
/// rest, over and over. It ends when `tell` finds nobody to tell, or `rest` says so.
pub fn watch(watcher: &mut impl Watch, mut rest: impl FnMut(Duration) -> bool, mut tell: impl FnMut(Look) -> bool) {
    let mut last = None;
    loop {
        let look = watcher.look();
        if last != Some(look) {
            last = Some(look);
            if !tell(look) {
                return;
            }
        }
        if !rest(LOOK_EVERY) {
            return;
        }
    }
}

/// How often who is signed in is asked while the secure desktop stays. It may stay all night.
pub const WHO_EVERY: Duration = Duration::from_secs(1);

/// The watcher's last answer to who is signed in, and when it was asked. None before the first ask,
/// and off the secure desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Who(Option<(Instant, Option<bool>)>);

impl Who {
    /// One look, from the name just read. `ask` asks Windows whether someone is signed in: only where
    /// the screen depends on it, when the name changed to that, and then once each `WHO_EVERY`. The
    /// looks between give the last answer.
    pub fn look(&mut self, name: DeskName, now: Instant, ask: impl FnOnce() -> Option<bool>) -> Look {
        if !name.asks_who() {
            self.0 = None;
        } else if self.0.is_none_or(|(asked, _)| now.saturating_duration_since(asked) >= WHO_EVERY) {
            self.0 = Some((now, ask()));
        }
        Look { name, signed_in: self.0.and_then(|(_, answer)| answer) }
    }
}

/// Windows' number when a session has no user's token: nobody is signed in there.
const NO_TOKEN: u32 = 1008;

/// Whether someone is signed in, from Windows' answer to the ask for the session's user token. Only
/// its one number for nobody says nobody; any other failure says nothing.
pub fn signed_in_of(asked: Result<(), u32>) -> Option<bool> {
    match asked {
        Ok(()) => Some(true),
        Err(NO_TOKEN) => Some(false),
        Err(_) => None,
    }
}

// ---- A thread's move ----------------------------------------------------------------------------

/// The number of a move that was not made because the desktop that opened is not the one the thread
/// was told to go to. The helper's own: Windows never sets this bit (bit 29) in its numbers.
pub const NOT_THE_ONE: u32 = 0x2000_0001;

/// The numbers of a capture's move that failed after the thread stood there: the capture couldn't be
/// opened, or no picture came from it in time. The helper's own, as `NOT_THE_ONE` is; the `capture`
/// line says more.
pub const NO_CAPTURE: u32 = 0x2000_0002;
pub const NO_PICTURE: u32 = 0x2000_0003;

/// Where a thread stands, and the desktop handle it stands on. `H` is an open desktop that closes when
/// it is dropped. A thread starts on the normal desktop, on the program's own handle: none is held.
pub struct Stand<H> {
    on: Stands,
    held: Option<H>,
}

impl<H> Default for Stand<H> {
    fn default() -> Stand<H> {
        Stand { on: Stands::Normal, held: None }
    }
}

impl<H> Stand<H> {
    /// The desktop the thread stands on.
    pub fn on(&self) -> Stands {
        self.on
    }

    /// The thread stands where `to` shows already.
    pub fn is_at(&self, to: Desk) -> bool {
        where_to(to).is_some_and(|(there, _)| self.on == there)
    }

    /// Moves the thread to `to`. `open` opens the desktop that takes input now, `name` reads the name
    /// of what was opened, and `enter` puts the thread there. What opened may be another desktop than
    /// the one control was told of: then no move is made, and the watcher's next look settles it. The
    /// handle in use stays open, and the one the thread left is closed once it has left. A move that
    /// fails leaves the thread where it was and closes what was opened.
    pub fn step(
        &mut self,
        to: Desk,
        open: impl FnOnce() -> Result<H, u32>,
        name: impl FnOnce(&H) -> DeskName,
        enter: impl FnOnce(&H) -> Result<(), u32>,
    ) -> Result<(), u32> {
        let Some((there, named)) = where_to(to) else { return Err(NOT_THE_ONE) };
        if self.on == there {
            return Ok(());
        }
        let opened = open()?;
        if name(&opened) != named {
            return Err(NOT_THE_ONE);
        }
        enter(&opened)?;
        self.on = there;
        // The handle before this one is dropped here, after the thread left it.
        self.held = Some(opened);
        Ok(())
    }
}

/// Where a thread stands for `to`, and that desktop's name. None for a desktop no move is tried to.
fn where_to(to: Desk) -> Option<(Stands, DeskName)> {
    match to {
        Desk::Normal => Some((Stands::Normal, DeskName::Default)),
        Desk::Prompt | Desk::Lock | Desk::Signin => Some((Stands::Secure, DeskName::Winlogon)),
        Desk::Unreachable => None,
    }
}

/// The second stop thread's way to the secure desktop, where it stays for its life. `open` opens that
/// desktop by its name, whichever one shows; the name of what opened is compared before the thread
/// goes there, as in `Stand::step`. Gives the handle it stands on, for the thread to keep. A failure is
/// its step's fixed word and Windows' number; then nothing stays open, and no thread runs there.
#[cfg(any(test, feature = "inject"))]
pub fn take_post<H>(
    open: impl FnOnce() -> Result<H, u32>,
    name: impl FnOnce(&H) -> DeskName,
    enter: impl FnOnce(&H) -> Result<(), u32>,
) -> Result<H, (&'static str, u32)> {
    let opened = open().map_err(|err| ("open", err))?;
    if name(&opened) != DeskName::Winlogon {
        return Err(("name", NOT_THE_ONE));
    }
    enter(&opened).map_err(|err| ("enter", err))?;
    Ok(opened)
}

/// The capture thread's way from one desktop to another: its `Stand`, with the calls of the build.
/// It is made on that thread and stays there.
pub trait Mover {
    /// The thread stands where `to` shows already.
    fn is_at(&self, to: Desk) -> bool;
    /// Moves the thread to `to`, as `Stand::step` does.
    fn step(&mut self, to: Desk) -> Result<(), u32>;
}

/// Makes the video thread's mover, called on that thread.
pub type MakeMover = Box<dyn FnOnce() -> Box<dyn Mover> + Send>;

/// A build with no watcher: its thread stays on the normal desktop.
#[cfg(not(any(feature = "dev", feature = "inject")))]
pub struct Stays;

#[cfg(not(any(feature = "dev", feature = "inject")))]
impl Mover for Stays {
    fn is_at(&self, to: Desk) -> bool {
        to == Desk::Normal
    }

    fn step(&mut self, to: Desk) -> Result<(), u32> {
        if to == Desk::Normal { Ok(()) } else { Err(NOT_THE_ONE) }
    }
}

/// Development and the tests: a mover with no Windows call. It goes wherever it is told, and is
/// refused, with Windows' number for it, while `refuse` says so (`move fail capture`).
#[cfg(any(test, feature = "dev"))]
#[derive(Default)]
pub struct PretendMover {
    stand: Stand<DeskName>,
    refuse: Arc<AtomicBool>,
}

#[cfg(any(test, feature = "dev"))]
impl PretendMover {
    pub fn make(refuse: Arc<AtomicBool>) -> MakeMover {
        Box::new(|| Box::new(PretendMover { stand: Stand::default(), refuse }))
    }
}

#[cfg(any(test, feature = "dev"))]
impl Mover for PretendMover {
    fn is_at(&self, to: Desk) -> bool {
        self.stand.is_at(to)
    }

    fn step(&mut self, to: Desk) -> Result<(), u32> {
        let shows = where_to(to).map_or(DeskName::Other, |(_, name)| name);
        let refused = self.refuse.load(Ordering::Acquire);
        self.stand.step(to, || Ok(shows), |opened| *opened, |_| if refused { Err(5) } else { Ok(()) })
    }
}

/// Which desktop it is, from one look and the core's own read of the lock. No word of the face is
/// here. A name that is not one of the two it may stand on is out of reach: no move is tried.
pub fn classify(look: Look, locked: bool) -> Desk {
    match look.name {
        DeskName::Default => Desk::Normal,
        DeskName::Winlogon if look.signed_in == Some(false) => Desk::Signin,
        DeskName::Winlogon if locked => Desk::Lock,
        DeskName::Winlogon => Desk::Prompt,
        DeskName::ScreenSaver | DeskName::Other | DeskName::Unread => Desk::Unreachable,
    }
}

/// A change the feed tells, with what it was read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Told {
    pub desk: Desk,
    pub look: Look,
    pub locked: bool,
    /// How long after the desktop was first read as `winlogon`, in ms: 0 at that read, and off it. At
    /// the end of an unlock whose lock read lagged (`UNLOCK_LAG`), how long it lagged.
    pub ms: u64,
}

/// How long the lock read may lag behind the desktop at an unlock. Windows may show the normal desktop
/// a moment before its answer says unlocked. For this long at most that is an unlock under way, not a
/// lock: control is suspended, and the read is made again. It gives nothing: control waits for the
/// read that says unlocked.
pub const UNLOCK_LAG: Duration = Duration::from_secs(3);

/// The watcher's last look and the core's last read of the lock, and the desktop the two give. It
/// tells a change once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Feed {
    look: Look,
    locked: bool,
    desk: Desk,
    /// When the desktop was first read as `winlogon`, while it is.
    since: Option<Instant>,
    /// When the normal desktop came back from the lock or sign-in screen with the read still locked,
    /// while that is waited out.
    lag: Option<Instant>,
}

/// The time from `since` to `now`, in ms.
fn ms_between(since: Instant, now: Instant) -> u64 {
    u64::try_from(now.saturating_duration_since(since).as_millis()).unwrap_or(u64::MAX)
}

impl Feed {
    /// The desktop as last told.
    pub fn desk(&self) -> Desk {
        self.desk
    }

    /// The secure desktop shows: a lock there is a screen of its own, not stage 1's lock.
    pub fn on_winlogon(&self) -> bool {
        self.look.name == DeskName::Winlogon
    }

    /// How long the secure desktop has shown at `now`, in ms. 0 off it.
    pub fn since_first_read(&self, now: Instant) -> u64 {
        self.since.map_or(0, |since| ms_between(since, now))
    }

    /// An unlock whose lock read lags is being waited out: the normal desktop counts as out of reach.
    pub fn lags(&self) -> bool {
        self.lag.is_some()
    }

    /// When that wait ends at the latest.
    pub fn lag_ends(&self) -> Option<Instant> {
        self.lag.map(|since| since + UNLOCK_LAG)
    }

    /// The watcher's look, with the lock as the core read it right after it (None: Windows couldn't
    /// say, and the read before holds).
    pub fn looked(&mut self, look: Look, locked: Option<bool>, now: Instant) -> Option<Told> {
        self.look = look;
        self.locked = locked.unwrap_or(self.locked);
        if !self.on_winlogon() {
            self.since = None;
        } else if self.since.is_none() {
            self.since = Some(now);
        }
        if look.name != DeskName::Default {
            self.lag = None;
        } else if matches!(self.desk, Desk::Lock | Desk::Signin) {
            self.lag = Some(now);
        }
        self.tell(now)
    }

    /// The core's read of the lock, between two looks.
    pub fn locked(&mut self, locked: bool, now: Instant) -> Option<Told> {
        self.locked = locked;
        self.tell(now)
    }

    fn tell(&mut self, now: Instant) -> Option<Told> {
        let mut ms = self.since_first_read(now);
        if let Some(since) = self.lag
            && (!self.locked || now.saturating_duration_since(since) >= UNLOCK_LAG)
        {
            self.lag = None;
            ms = ms_between(since, now);
        }
        let desk = if self.lags() { Desk::Unreachable } else { classify(self.look, self.locked) };
        if desk == self.desk {
            return None;
        }
        self.desk = desk;
        Some(Told { desk, look: self.look, locked: self.locked, ms })
    }
}

// ---- What a change does -------------------------------------------------------------------------

/// What control does at a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Does {
    /// Control goes on, in a new epoch: after `SECURE_WAIT` (`wait`) on the secure desktop, at once
    /// on the normal one. On the normal desktop only once a face has reported the red icon; with
    /// `face_again`, only a report after this change counts.
    GoesOn { wait: bool, face_again: bool },
    /// The grant ends, as at a lock in stage 2. Allow control stays ticked.
    Ends,
    /// Suspended, until a change lets it go on.
    Suspended,
}

/// What the picture shows after a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picture {
    /// The normal desktop.
    Desktop,
    /// The permission prompt.
    Prompt,
    /// The lock screen.
    LockScreen,
    /// The sign-in screen.
    SigninScreen,
    /// Stage 1's Locked view.
    Locked,
    /// Stage 2's view of a permission prompt: the capture can't show it.
    Secure,
}

/// One change: what control does, and what the picture shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub does: Does,
    pub picture: Picture,
}

/// The table: the change from `from` to `to` under `reach`. None when nothing changed.
pub fn change(from: Desk, to: Desk, reach: Reach) -> Option<Change> {
    if from == to {
        return None;
    }
    let (does, picture) = match (reach, to) {
        // Stage 2's: the prompt suspends, a lock ends the grant, the desktop brings back what was
        // suspended. A grant ended at a lock has nothing to bring back.
        (Reach::Normal, Desk::Prompt | Desk::Unreachable) => (Does::Suspended, Picture::Secure),
        (Reach::Normal, Desk::Lock | Desk::Signin) => (Does::Ends, Picture::Locked),
        (Reach::Normal, Desk::Normal) => (Does::GoesOn { wait: false, face_again: false }, Picture::Desktop),
        // Row 1: a permission prompt appears. The phone can answer it, after the wait.
        (Reach::Full, Desk::Prompt) => (Does::GoesOn { wait: true, face_again: false }, Picture::Prompt),
        // Row 3: Windows locks, or switches to the sign-in screen. Only a new tap on Control gives
        // a new grant there (row 4, `ask`).
        (Reach::Full, Desk::Lock) => (Does::Ends, Picture::LockScreen),
        (Reach::Full, Desk::Signin) => (Does::Ends, Picture::SigninScreen),
        // Row 6: a desktop the input thread can't move to.
        (Reach::Full, Desk::Unreachable) => (Does::Suspended, Picture::Locked),
        // Row 2: the prompt is answered. Row 5: an unlock or a sign-in, and any return from a
        // desktop the thread couldn't reach: the face's word before it doesn't count.
        (Reach::Full, Desk::Normal) => (Does::GoesOn { wait: false, face_again: from != Desk::Prompt }, Picture::Desktop),
    };
    Some(Change { does, picture })
}

/// What control does under `full` when a move ends on the desktop it began on: the desktop changed
/// and changed back before the threads stood on the one between. The gate was shut for the move, so
/// what goes on goes on in a new epoch.
pub fn stay(on: Desk) -> Does {
    match on {
        Desk::Normal => Does::GoesOn { wait: false, face_again: false },
        Desk::Prompt => Does::GoesOn { wait: true, face_again: false },
        Desk::Lock | Desk::Signin => Does::Ends,
        Desk::Unreachable => Does::Suspended,
    }
}

/// Whether a new grant may begin on `desk` under `reach`, or the refusal. Under `full` the lock
/// screen and the sign-in screen take a new ask (row 4); a permission prompt takes none, nor does a
/// desktop the thread can't reach. Under `normal`, stage 2's: only the normal desktop.
pub fn ask(desk: Desk, reach: Reach) -> Result<(), CtlNo> {
    match (desk, reach) {
        (Desk::Normal, _) | (Desk::Lock | Desk::Signin, Reach::Full) => Ok(()),
        (Desk::Lock | Desk::Signin, Reach::Normal) => Err(CtlNo::Locked),
        (Desk::Prompt | Desk::Unreachable, _) => Err(CtlNo::State),
    }
}

/// Where control stands on a desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The normal desktop: on only once a face has reported the red icon.
    Desktop,
    /// The secure desktop under `full`: on, each new epoch after `SECURE_WAIT`. No face is
    /// needed there: nothing at the PC shows on the secure desktop.
    Secure,
    /// Control can't be on: the thread can't reach the desktop, or `normal` keeps off the secure
    /// desktop.
    Shut,
}

/// Where control stands on `desk` under `reach`.
pub fn place(desk: Desk, reach: Reach) -> Place {
    match (desk, reach) {
        (Desk::Normal, _) => Place::Desktop,
        (Desk::Prompt | Desk::Lock | Desk::Signin, Reach::Full) => Place::Secure,
        (Desk::Prompt | Desk::Lock | Desk::Signin, Reach::Normal) | (Desk::Unreachable, _) => Place::Shut,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    fn goes_on(wait: bool, face_again: bool) -> Does {
        Does::GoesOn { wait, face_again }
    }

    fn look(name: DeskName, signed_in: Option<bool>) -> Look {
        Look { name, signed_in }
    }

    /// Reading 1: the name, who is signed in and the core's own lock read say which screen it is.
    #[test]
    fn default_is_normal_and_winlogon_is_signin_lock_or_prompt_by_the_cores_reads() {
        // The normal desktop whatever the two other reads say: a lock read there is the core's own
        // lock, as before this step.
        for signed_in in [None, Some(false), Some(true)] {
            for locked in [false, true] {
                assert_eq!(classify(look(DeskName::Default, signed_in), locked), Desk::Normal, "{signed_in:?} {locked}");
            }
        }
        // Nobody signed in: the sign-in screen, whatever the lock read says.
        assert_eq!(classify(look(DeskName::Winlogon, Some(false)), false), Desk::Signin);
        assert_eq!(classify(look(DeskName::Winlogon, Some(false)), true), Desk::Signin);
        // Someone is signed in, or Windows can't say: the lock read decides.
        for signed_in in [None, Some(true)] {
            assert_eq!(classify(look(DeskName::Winlogon, signed_in), true), Desk::Lock, "{signed_in:?}");
            assert_eq!(classify(look(DeskName::Winlogon, signed_in), false), Desk::Prompt, "{signed_in:?}");
        }
        // Windows' names, in any case of letters.
        for (name, read) in [("Default", DeskName::Default), ("DEFAULT", DeskName::Default), ("Winlogon", DeskName::Winlogon), ("winlogon", DeskName::Winlogon)] {
            assert_eq!(DeskName::of(Some(name)), read, "{name}");
        }
    }

    #[test]
    fn any_other_name_or_an_unread_one_is_unreachable() {
        assert_eq!(DeskName::of(Some("Screen-saver")), DeskName::ScreenSaver);
        for other in ["", "Default ", "Default2", "Winlogon\\x", "another"] {
            assert_eq!(DeskName::of(Some(other)), DeskName::Other, "{other:?}");
        }
        assert_eq!(DeskName::of(None), DeskName::Unread);
        for name in [DeskName::ScreenSaver, DeskName::Other, DeskName::Unread] {
            for signed_in in [None, Some(false), Some(true)] {
                for locked in [false, true] {
                    assert_eq!(classify(look(name, signed_in), locked), Desk::Unreachable, "{name:?} {signed_in:?} {locked}");
                }
            }
        }
        // The log says one of five fixed words, never the name Windows gave.
        assert_eq!(
            [DeskName::Default, DeskName::Winlogon, DeskName::ScreenSaver, DeskName::Other, DeskName::Unread].map(DeskName::word),
            ["default", "winlogon", "screensaver", "other", "unread"]
        );
    }

    /// Readings 1 and 2: only a change is told, with the time since the desktop was first read as
    /// `winlogon`.
    #[test]
    fn the_feed_tells_each_change_once_with_the_time_between_the_two_reads() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let (prompt, normal) = (look(DeskName::Winlogon, Some(true)), look(DeskName::Default, Some(true)));
        let mut feed = Feed::default();
        assert_eq!(feed.desk(), Desk::Normal);
        assert_eq!(feed.looked(normal, Some(false), at(0)), None);
        // It first reads as a prompt; 130 ms later the lock read finds the lock.
        assert_eq!(feed.looked(prompt, Some(false), at(1_000)), Some(Told { desk: Desk::Prompt, look: prompt, locked: false, ms: 0 }));
        assert_eq!(feed.looked(prompt, Some(false), at(1_100)), None);
        assert_eq!(feed.locked(false, at(1_120)), None);
        assert_eq!(feed.locked(true, at(1_130)), Some(Told { desk: Desk::Lock, look: prompt, locked: true, ms: 130 }));
        assert_eq!(feed.locked(true, at(1_200)), None);
        assert_eq!(feed.desk(), Desk::Lock);
        assert_eq!(feed.since_first_read(at(1_250)), 250);
        // The unlock, then the next visit: the time starts again.
        assert_eq!(feed.looked(normal, Some(false), at(9_000)).map(|told| (told.desk, told.ms)), Some((Desk::Normal, 0)));
        assert_eq!(feed.since_first_read(at(9_100)), 0);
        assert_eq!(feed.looked(prompt, Some(true), at(10_000)).map(|told| (told.desk, told.ms)), Some((Desk::Lock, 0)));
        // A lock read with no answer changes nothing: the last one holds.
        assert_eq!(feed.looked(normal, None, at(11_000)).map(|told| told.locked), Some(true));
        assert_eq!(feed.looked(prompt, None, at(12_000)).map(|told| told.desk), Some(Desk::Lock));
        // A lock read on the normal desktop is no change of desktop.
        feed.looked(normal, Some(false), at(13_000));
        assert_eq!(feed.locked(true, at(13_100)), None);
        // From one desktop out of reach to another: nothing new.
        assert_eq!(feed.looked(look(DeskName::ScreenSaver, None), None, at(14_000)).map(|told| told.desk), Some(Desk::Unreachable));
        assert_eq!(feed.looked(look(DeskName::Unread, None), None, at(14_100)), None);
        assert!(!feed.on_winlogon());
    }

    /// A watcher that sees these looks in turn, and the last one from then on.
    struct Sees {
        looks: Vec<Look>,
        asked: Cell<usize>,
    }

    impl Watch for Sees {
        fn look(&mut self) -> Look {
            let at = self.asked.get();
            self.asked.set(at + 1);
            self.looks[at.min(self.looks.len() - 1)]
        }
    }

    #[test]
    fn the_watcher_asks_every_100_ms_and_tells_only_a_change() {
        let (normal, prompt) = (look(DeskName::Default, None), look(DeskName::Winlogon, Some(true)));
        let signin = look(DeskName::Winlogon, Some(false));
        let mut sees = Sees { looks: vec![normal, normal, prompt, prompt, prompt, signin, normal, normal], asked: Cell::new(0) };
        let (mut rests, mut told) = (Vec::new(), Vec::new());
        watch(
            &mut sees,
            |rest| {
                rests.push(rest);
                rests.len() < 20
            },
            |look| {
                told.push(look);
                true
            },
        );
        // The first look is always told. Each rest is 100 ms, with one look before it.
        assert_eq!(told, [normal, prompt, signin, normal]);
        assert_eq!(rests, [Duration::from_millis(100); 20]);
        assert_eq!(sees.asked.get(), 20);
        // It ends when nobody listens any more.
        let mut sees = Sees { looks: vec![normal, prompt, normal], asked: Cell::new(0) };
        let mut told = 0;
        watch(
            &mut sees,
            |_| true,
            |_| {
                told += 1;
                told < 2
            },
        );
        assert_eq!((told, sees.asked.get()), (2, 2));
    }

    /// The secure desktop may show all night. The name is read at each look; who is signed in is asked
    /// when the name changes to that desktop's, and then once a second.
    #[test]
    fn who_is_signed_in_is_asked_at_a_change_and_once_a_second() {
        let start = Instant::now();
        let mut who = Who::default();
        let mut asked = Vec::new();
        let mut look = |who: &mut Who, name: DeskName, ms: u64, answer: Option<bool>| {
            let look = who.look(name, start + Duration::from_millis(ms), || {
                asked.push(ms);
                answer
            });
            assert_eq!(look.name, name);
            look.signed_in
        };
        // Off the secure desktop nobody is asked.
        assert_eq!(look(&mut who, DeskName::Default, 0, Some(true)), None);
        // The change, then the same answer for a second, ten looks of 100 ms.
        assert_eq!(look(&mut who, DeskName::Winlogon, 100, Some(true)), Some(true));
        for ms in (200..1_100).step_by(100) {
            assert_eq!(look(&mut who, DeskName::Winlogon, ms, Some(false)), Some(true), "{ms}");
        }
        assert_eq!(look(&mut who, DeskName::Winlogon, 1_100, Some(false)), Some(false));
        assert_eq!(look(&mut who, DeskName::Winlogon, 1_200, None), Some(false));
        // Windows can't say: that is the answer until the next ask, not the one before.
        assert_eq!(look(&mut who, DeskName::Winlogon, 2_100, None), None);
        assert_eq!(look(&mut who, DeskName::Winlogon, 2_200, Some(true)), None);
        // Away and back within the second is a change: asked again, and nothing is kept from before.
        for other in [DeskName::Default, DeskName::ScreenSaver, DeskName::Other, DeskName::Unread] {
            assert_eq!(look(&mut who, other, 2_300, Some(true)), None, "{other:?}");
        }
        assert_eq!(look(&mut who, DeskName::Winlogon, 2_400, Some(true)), Some(true));
        assert_eq!(asked, [100, 1_100, 2_100, 2_400]);
        // Ten hours on the lock screen: one ask a second, not ten.
        let (mut who, mut asks) = (Who::default(), 0);
        for ms in (0..36_000_000).step_by(100) {
            who.look(DeskName::Winlogon, start + Duration::from_millis(ms), || {
                asks += 1;
                Some(true)
            });
        }
        assert_eq!(asks, 36_000);
    }

    /// Nobody signed in is Windows' one number for it. Any other failure says nothing.
    #[test]
    fn nobody_is_signed_in_only_by_windows_own_number_for_it() {
        assert_eq!(signed_in_of(Ok(())), Some(true));
        assert_eq!(signed_in_of(Err(1008)), Some(false));
        for number in [0, 5, 87, 1314, 7022] {
            assert_eq!(signed_in_of(Err(number)), None, "{number}");
        }
        // Only the secure desktop needs the answer.
        assert!(DeskName::Winlogon.asks_who());
        for name in [DeskName::Default, DeskName::ScreenSaver, DeskName::Other, DeskName::Unread] {
            assert!(!name.asks_who(), "{name:?}");
        }
    }

    /// A pretend desktop handle: it says when it was closed.
    struct Opened<'a> {
        name: DeskName,
        said: &'a RefCell<Vec<String>>,
    }

    impl Drop for Opened<'_> {
        fn drop(&mut self) {
            self.said.borrow_mut().push(format!("close {}", self.name.word()));
        }
    }

    /// One move of `stand` to `to`, where the input desktop that opens is `shows` and Windows answers
    /// the move with `enters`.
    fn step<'a>(stand: &mut Stand<Opened<'a>>, to: Desk, shows: DeskName, enters: Result<(), u32>, said: &'a RefCell<Vec<String>>) -> Result<(), u32> {
        stand.step(
            to,
            || {
                said.borrow_mut().push("open".into());
                Ok(Opened { name: shows, said })
            },
            |opened| opened.name,
            |opened| {
                said.borrow_mut().push(format!("enter {}", opened.name.word()));
                enters
            },
        )
    }

    /// A thread's move: the desktop is opened, its own name compared, then the thread goes there, and
    /// only then the one it left is closed. Nothing is left open at any end.
    #[test]
    fn a_move_goes_only_to_the_desktop_it_was_told_and_closes_the_one_it_left() {
        let said = RefCell::new(Vec::new());
        let take = || std::mem::take(&mut *said.borrow_mut());
        let mut stand = Stand::default();
        assert_eq!(stand.on(), Stands::Normal);
        // It is there already: nothing opens.
        assert_eq!(step(&mut stand, Desk::Normal, DeskName::Default, Ok(()), &said), Ok(()));
        assert_eq!(take(), Vec::<String>::new());
        assert_eq!(step(&mut stand, Desk::Prompt, DeskName::Winlogon, Ok(()), &said), Ok(()));
        assert_eq!((stand.on(), take()), (Stands::Secure, vec!["open".into(), "enter winlogon".into()]));
        // From a prompt to the lock screen is the same desktop.
        assert_eq!(step(&mut stand, Desk::Lock, DeskName::Winlogon, Ok(()), &said), Ok(()));
        assert_eq!(step(&mut stand, Desk::Signin, DeskName::Winlogon, Ok(()), &said), Ok(()));
        assert_eq!(take(), Vec::<String>::new());
        // The desktop changed again before the move: it is another one, and the thread stays.
        for shows in [DeskName::Winlogon, DeskName::ScreenSaver, DeskName::Other, DeskName::Unread] {
            assert_eq!(step(&mut stand, Desk::Normal, shows, Ok(()), &said), Err(NOT_THE_ONE));
            assert_eq!((stand.on(), take()), (Stands::Secure, vec!["open".into(), format!("close {}", shows.word())]), "{shows:?}");
        }
        // Windows refuses the move: its number, the thread stays, and the new handle is closed.
        assert_eq!(step(&mut stand, Desk::Normal, DeskName::Default, Err(170), &said), Err(170));
        assert_eq!((stand.on(), take()), (Stands::Secure, vec!["open".into(), "enter default".into(), "close default".into()]));
        // It works: the one it left is closed after it left.
        assert_eq!(step(&mut stand, Desk::Normal, DeskName::Default, Ok(()), &said), Ok(()));
        assert_eq!((stand.on(), take()), (Stands::Normal, vec!["open".into(), "enter default".into(), "close winlogon".into()]));
        // One that won't open: Windows' number. A desktop out of reach is never tried.
        assert_eq!(stand.step(Desk::Lock, || Err(5), |_| DeskName::Winlogon, |_| Ok(())), Err(5));
        assert_eq!(step(&mut stand, Desk::Unreachable, DeskName::Other, Ok(()), &said), Err(NOT_THE_ONE));
        assert_eq!((stand.on(), take()), (Stands::Normal, vec![]));
        // A hundred prompts leave one handle open, the one in use.
        for _ in 0..100 {
            step(&mut stand, Desk::Prompt, DeskName::Winlogon, Ok(()), &said).unwrap();
            step(&mut stand, Desk::Normal, DeskName::Default, Ok(()), &said).unwrap();
        }
        let said = take();
        let count = |what: &str| said.iter().filter(|said| said.starts_with(what)).count();
        assert_eq!((count("open"), count("close")), (200, 200));
        // The number is the helper's own: bit 29 is never in one of Windows'.
        assert_eq!(NOT_THE_ONE & (1 << 29), 1 << 29);
    }

    /// Step 3, Part F: the second stop thread's one act before its queue. It goes only to a desktop
    /// whose own name is the secure one's, and keeps that handle. Each failure says its step and
    /// Windows' number, and closes what was opened.
    #[test]
    fn the_second_stop_thread_goes_to_the_secure_desktop_or_says_which_step_failed() {
        let said = RefCell::new(Vec::new());
        let take = || std::mem::take(&mut *said.borrow_mut());
        let post = |opens: Result<DeskName, u32>, enters: Result<(), u32>| {
            take_post(
                || opens.map(|name| Opened { name, said: &said }),
                |opened| opened.name,
                |opened| {
                    said.borrow_mut().push(format!("enter {}", opened.name.word()));
                    enters
                },
            )
        };
        let there = post(Ok(DeskName::Winlogon), Ok(())).ok().expect("it stands there");
        assert_eq!(take(), ["enter winlogon"], "the handle in use stays open");
        drop(there);
        assert_eq!(take(), ["close winlogon"]);
        assert_eq!(post(Err(5), Ok(())).err(), Some(("open", 5)));
        assert_eq!(take(), Vec::<String>::new());
        for other in [DeskName::Default, DeskName::ScreenSaver, DeskName::Other, DeskName::Unread] {
            assert_eq!(post(Ok(other), Ok(())).err(), Some(("name", NOT_THE_ONE)), "{other:?}");
            assert_eq!(take(), [format!("close {}", other.word())], "{other:?}: never entered");
        }
        assert_eq!(post(Ok(DeskName::Winlogon), Err(170)).err(), Some(("enter", 170)));
        assert_eq!(take(), ["enter winlogon", "close winlogon"]);
    }

    /// The unlock: while the lock read lags behind the desktop, the normal desktop counts as one out of
    /// reach, so control waits. It ends at the first read that says unlocked, or after 3 s.
    #[test]
    fn after_the_lock_screen_a_lock_read_that_lags_is_waited_out_for_3_s_at_most() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let (lock, signin, normal) = (look(DeskName::Winlogon, Some(true)), look(DeskName::Winlogon, Some(false)), look(DeskName::Default, None));
        assert_eq!(UNLOCK_LAG, Duration::from_secs(3));
        for screen in [lock, signin] {
            let mut feed = Feed::default();
            feed.looked(screen, Some(true), at(0));
            assert!(!feed.lags());
            let lagging = Told { desk: Desk::Unreachable, look: normal, locked: true, ms: 0 };
            assert_eq!(feed.looked(normal, Some(true), at(1_000)), Some(lagging), "{screen:?}");
            assert_eq!(feed.lag_ends(), Some(at(4_000)));
            // Read again, and looked at again: the 3 s run on from the first look.
            assert_eq!(feed.locked(true, at(2_000)), None);
            assert_eq!(feed.looked(normal, Some(true), at(3_999)), None);
            assert_eq!(feed.lag_ends(), Some(at(4_000)));
            // Unlocked: the normal desktop, with how long the read lagged.
            let mut unlocked = feed;
            assert_eq!(unlocked.locked(false, at(3_999)), Some(Told { desk: Desk::Normal, look: normal, locked: false, ms: 2_999 }));
            assert!(!unlocked.lags());
            assert_eq!(unlocked.lag_ends(), None);
            // Locked again after that is no lag.
            assert_eq!(unlocked.locked(true, at(4_000)), None);
            assert!(!unlocked.lags());
            // Still locked after 3 s: the normal desktop, locked.
            assert_eq!(feed.locked(true, at(4_000)), Some(Told { desk: Desk::Normal, look: normal, locked: true, ms: 3_000 }));
            assert!(!feed.lags());
        }
        // Unlocked at the first look: no lag at all.
        let mut feed = Feed::default();
        feed.looked(lock, Some(true), at(0));
        assert_eq!(feed.looked(normal, Some(false), at(1_000)).map(|told| told.desk), Some(Desk::Normal));
        assert!(!feed.lags());
        // From a prompt, or with no lock screen before it, a lock is a lock at once.
        for before in [Some((lock, false)), None] {
            let mut feed = Feed::default();
            if let Some((look, locked)) = before {
                feed.looked(look, Some(locked), at(0));
            }
            feed.looked(normal, Some(true), at(1_000));
            assert!(!feed.lags(), "{before:?}");
            assert_eq!(feed.desk(), Desk::Normal);
        }
        // Any other desktop ends the wait: the rows go by what shows there.
        for (other, desk) in [(lock, Desk::Lock), (look(DeskName::ScreenSaver, None), Desk::Unreachable)] {
            let mut feed = Feed::default();
            feed.looked(lock, Some(true), at(0));
            feed.looked(normal, Some(true), at(1_000));
            feed.looked(other, Some(true), at(1_100));
            assert!(!feed.lags());
            assert_eq!(feed.desk(), desk);
        }
    }

    /// What control does when a move ends on the desktop it left: a new epoch there, as nothing
    /// of the one before counts.
    #[test]
    fn a_move_that_ends_where_it_began_goes_on_in_a_new_epoch() {
        assert_eq!(stay(Desk::Normal), goes_on(false, false));
        assert_eq!(stay(Desk::Prompt), goes_on(true, false));
        assert_eq!(stay(Desk::Lock), Does::Ends);
        assert_eq!(stay(Desk::Signin), Does::Ends);
        assert_eq!(stay(Desk::Unreachable), Does::Suspended);
    }

    #[test]
    fn only_the_secure_desktops_screens_have_a_label() {
        assert_eq!(
            Desk::ALL.map(Desk::screen),
            [None, Some(Screen::Prompt), Some(Screen::Lock), Some(Screen::Signin), None]
        );
    }

    #[test]
    fn the_six_rows_under_full() {
        let full = |from, to| change(from, to, Reach::Full).expect("a change");
        // 1. A permission prompt appears: on, in a new epoch, after the wait. The prompt shows.
        assert_eq!(full(Desk::Normal, Desk::Prompt), Change { does: goes_on(true, false), picture: Picture::Prompt });
        // 2. The prompt is answered: on, in a new epoch, no wait, the face's word still counts.
        assert_eq!(full(Desk::Prompt, Desk::Normal), Change { does: goes_on(false, false), picture: Picture::Desktop });
        // 3. Windows locks, or switches to the sign-in screen: the grant ends.
        for from in [Desk::Normal, Desk::Prompt, Desk::Signin, Desk::Unreachable] {
            assert_eq!(full(from, Desk::Lock), Change { does: Does::Ends, picture: Picture::LockScreen }, "{from:?}");
        }
        for from in [Desk::Normal, Desk::Prompt, Desk::Lock, Desk::Unreachable] {
            assert_eq!(full(from, Desk::Signin), Change { does: Does::Ends, picture: Picture::SigninScreen }, "{from:?}");
        }
        // 4. On the lock screen or the sign-in screen a new ask is granted (under full only).
        assert_eq!(ask(Desk::Lock, Reach::Full), Ok(()));
        assert_eq!(ask(Desk::Signin, Reach::Full), Ok(()));
        // 5. Unlock or sign-in: on once a face reports the red icon after it.
        for from in [Desk::Lock, Desk::Signin, Desk::Unreachable] {
            assert_eq!(full(from, Desk::Normal), Change { does: goes_on(false, true), picture: Picture::Desktop }, "{from:?}");
        }
        // 6. A desktop the thread can't reach: suspended, stage 1's Locked view.
        for from in [Desk::Normal, Desk::Prompt, Desk::Lock, Desk::Signin] {
            assert_eq!(full(from, Desk::Unreachable), Change { does: Does::Suspended, picture: Picture::Locked }, "{from:?}");
        }
        // Each move onto the secure desktop where control goes on has the wait; nothing else does.
        for from in Desk::ALL {
            for to in Desk::ALL {
                if let Some(Change { does: Does::GoesOn { wait, .. }, .. }) = change(from, to, Reach::Full) {
                    assert_eq!(wait, to.secure(), "{from:?} to {to:?}");
                    assert_eq!(wait, place(to, Reach::Full) == Place::Secure, "{from:?} to {to:?}");
                }
            }
        }
        assert_eq!(SECURE_WAIT, Duration::from_secs(1));
    }

    #[test]
    fn under_normal_every_row_is_stage_2s() {
        for from in Desk::ALL {
            for to in Desk::ALL {
                let Some(Change { does, picture }) = change(from, to, Reach::Normal) else {
                    assert_eq!(from, to);
                    continue;
                };
                let stage_2 = match to {
                    // As `secure on`: suspended, stage 2's view of the prompt.
                    Desk::Prompt | Desk::Unreachable => (Does::Suspended, Picture::Secure),
                    // As `lock on`: the grant ends, stage 1's Locked view.
                    Desk::Lock | Desk::Signin => (Does::Ends, Picture::Locked),
                    // As `secure off` or `lock off`: what was suspended comes back at once.
                    Desk::Normal => (goes_on(false, false), Picture::Desktop),
                };
                assert_eq!((does, picture), stage_2, "{from:?} to {to:?}");
                // No full row leaks: no wait, no face asked again, no picture of the secure desktop.
                assert!(!matches!(does, Does::GoesOn { wait: true, .. } | Does::GoesOn { face_again: true, .. }));
                assert!(!matches!(picture, Picture::Prompt | Picture::LockScreen | Picture::SigninScreen));
            }
        }
        // No grant begins off the normal desktop, and control stands nowhere else.
        assert_eq!(ask(Desk::Normal, Reach::Normal), Ok(()));
        assert_eq!(ask(Desk::Lock, Reach::Normal), Err(CtlNo::Locked));
        assert_eq!(ask(Desk::Signin, Reach::Normal), Err(CtlNo::Locked));
        assert_eq!(ask(Desk::Prompt, Reach::Normal), Err(CtlNo::State));
        assert_eq!(ask(Desk::Unreachable, Reach::Normal), Err(CtlNo::State));
        for desk in Desk::ALL {
            let expected = if desk == Desk::Normal { Place::Desktop } else { Place::Shut };
            assert_eq!(place(desk, Reach::Normal), expected, "{desk:?}");
        }
    }

    #[test]
    fn no_change_is_nothing_and_a_prompt_or_an_unreachable_desktop_takes_no_new_ask() {
        for reach in [Reach::Normal, Reach::Full] {
            for desk in Desk::ALL {
                assert_eq!(change(desk, desk, reach), None, "{desk:?} {reach:?}");
            }
            assert_eq!(ask(Desk::Prompt, reach), Err(CtlNo::State));
            assert_eq!(ask(Desk::Unreachable, reach), Err(CtlNo::State));
            assert_eq!(place(Desk::Unreachable, reach), Place::Shut);
        }
        assert_eq!(place(Desk::Normal, Reach::Full), Place::Desktop);
        for desk in [Desk::Prompt, Desk::Lock, Desk::Signin] {
            assert!(desk.secure());
            assert_eq!(place(desk, Reach::Full), Place::Secure);
        }
        assert!(!Desk::Normal.secure() && !Desk::Unreachable.secure());
        assert_eq!(Desk::ALL.map(Desk::word), ["normal", "prompt", "lock", "signin", "unreachable"]);
        assert_eq!(Desk::default(), Desk::Normal);
    }
}
