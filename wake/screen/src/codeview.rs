//! The ask window at the PC, as plain data: what it shows for each of its questions in the design's
//! own words, where each part sits, which button a click is on, when a click counts, which messages
//! never reach it, and the order in which Windows is asked to hide it from capture.
//! Design: "The ask window" in docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md;
//! the code question is stage 2's code window, "At the PC" in
//! docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md. Stage 3's two (reading 7 of
//! docs/superpowers/plans/2026-12-21-rigwake-screen-stage3-step2-safety.md): the away question, with
//! three buttons for how long and Cancel, and the away code's window, its digits painted, with Done.
//! The end lock question is change 2 of
//! docs/superpowers/specs/2026-12-22-rigwake-screen-unlock-and-end-lock-design.md.
//!
//! The window itself (`local/askwin.rs`, the installed build only) may hold no test, so what it
//! decides sits here, tested. The window only turns these numbers into the library's types and
//! makes the calls. Pure: this file makes no Windows call. The digits are never logged: nothing here
//! writes a line, and `Digits`' Debug shows nothing of them.
//!
//! When a click counts (`Ask`):
//! - its buttons are dead from the window's first paint for the button's dead time (`parts::dead_for`:
//!   1 s for Allow control; for the code question Matches stage 2's 2 s, or 5 s in a second window,
//!   and Doesn't match none), and a click before the first paint never counts;
//! - a click counts only if it was pressed and let go inside the same button, both while it is live;
//! - no button is the default: the window takes no key at all, so Enter and Space press nothing;
//! - a covered window takes no click: for the whole second before the press and the release, every
//!   read of the windows above it found none over any part of it, and no two reads were further
//!   apart than `READ_GAP`. While one is there the window says "Another window is in the way."
//! - one answer ends it, and so does the question's time (60 s; the code question's and the away
//!   code's 2 minutes).

use std::time::{Duration, Instant};

use crate::bond::Hidden;
use crate::parts::{self, Button, FromAsk, Question};

/// The Allow control question, the design's own words.
pub const ALLOW: &str =
    "Let the paired phone control this PC? It can use every window, answer Windows' permission prompts and type on the lock screen.";
/// The code question's lines, stage 2's own words.
pub const TITLE: &str = "A phone asks to pair with this PC.";
pub const CHECK: &str = "Click Matches only if your own phone shows this same code right now.";
pub const AFTER: &str = "After Matches, that phone can see and control this PC.";
/// Added in bold above the code when an earlier window of this pairing closed without an answer.
pub const AGAIN: &str = "A different request. Compare the code again.";
/// Shown while another window lies over the ask window.
pub const IN_THE_WAY: &str = "Another window is in the way.";
/// Stage 3's away question, the plan's own words (reading 7).
pub const AWAY: &str = "Allow this phone to connect from outside your home?";
/// Stage 3's away code window: the design's sentence, in two lines around the large digits.
pub const AWAY_CODE: &str = "Your away code:";
pub const AWAY_CODE_USE: &str = "You type it on the phone each time you connect away from home.";
/// The end lock question, asked at the untick of Lock the PC after away control, and what it means.
pub const END_LOCK_ASK: &str = "Stop locking the PC after away control?";
pub const END_LOCK_RISK: &str = "After away control ends, in any way, the PC stays unlocked.";

/// How long the windows above must have been clear before a click counts.
pub const CLEAR: Duration = Duration::from_secs(1);
/// How often the window reads the windows above it.
pub const READ_EVERY: Duration = Duration::from_millis(100);
/// Two reads further apart than this leave a gap nobody looked into: the clear time starts again.
pub const READ_GAP: Duration = Duration::from_millis(250);

/// A text as Windows' drawing call takes it, in UTF-16. None for no words: then nothing is drawn
/// and the call is not made. Windows reads a text's first character even when its length is 0,
/// and an empty text has no character to read: the ask window ended that way at its first paint
/// (install 1, 2026-12-20), since the line about a window in the way is empty when none is.
pub fn wide(words: &str) -> Option<Vec<u16>> {
    (!words.is_empty()).then(|| words.encode_utf16().collect())
}

/// A button's label in `question`. A button the question's window doesn't have (`parts::buttons`)
/// has none, and is never drawn.
pub fn label(question: &Question, button: Button) -> &'static str {
    match (question, button) {
        (Question::Allow, Button::Yes) => "Allow control",
        (Question::Allow | Question::Away | Question::EndLock, Button::No) => "Cancel",
        (Question::EndLock, Button::Yes) => "Don't lock",
        (Question::Code { .. }, Button::Yes) => "Matches",
        (Question::Code { .. }, Button::No) => "Doesn't match",
        (Question::Away, Button::Day) => "1 day",
        (Question::Away, Button::Week) => "1 week",
        (Question::Away, Button::Open) => "Until I untick it",
        (Question::AwayCode { .. }, Button::Yes) => "Done",
        _ => "",
    }
}

/// The digits as the window shows them: two groups of three.
pub fn grouped(digits: &parts::Digits) -> String {
    let text = digits.text();
    format!("{} {}", &text[..3], &text[3..])
}

/// Each button's place in `View`'s list of which can be clicked.
fn slot(button: Button) -> usize {
    match button {
        Button::Yes => 0,
        Button::No => 1,
        Button::Day => 2,
        Button::Week => 3,
        Button::Open => 4,
    }
}

/// What the window shows at one moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub question: Question,
    /// Which buttons can be clicked now, by `slot`; one the window doesn't have never can.
    live: [bool; 5],
    /// The last read found a window over it.
    pub in_the_way: bool,
    /// Whole seconds left of the question's time, a second begun counted as whole.
    pub left_s: u64,
    /// The question's time is over, or it was answered: the window closes.
    pub over: bool,
}

impl View {
    /// Whether `button` can be clicked now.
    pub fn on(&self, button: Button) -> bool {
        self.live[slot(button)]
    }

    /// "Closes in 2:00.", counting down: the code question's line, as in stage 2, and the away
    /// code's.
    pub fn closes_in(&self) -> String {
        format!("Closes in {}:{:02}.", self.left_s / 60, self.left_s % 60)
    }

    /// Every word the window shows, in its order: the lines, the buttons in the order they are read
    /// (`parts::buttons`; the no first where there are two), the time left where the window has it,
    /// and the line about a window in the way while there is one.
    pub fn words(&self) -> Vec<String> {
        let labels = || parts::buttons(self.question).iter().map(|button| label(&self.question, *button).to_string()).collect::<Vec<_>>();
        let mut words = Vec::new();
        let mut labelled = false;
        for part in parts_of(&self.question) {
            if part == Part::Way {
                continue;
            }
            // The time left sits at the left of the buttons' row, and is read after them.
            if part == Part::Closes {
                words.extend(labels());
                labelled = true;
            }
            words.push(part.text(self));
        }
        if !labelled {
            words.extend(labels());
        }
        if self.in_the_way {
            words.push(IN_THE_WAY.to_string());
        }
        words
    }
}

/// The window's lines of text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The Allow control question.
    Question,
    Title,
    Again,
    /// The code's large digits: the bond's, or the away code's.
    Code,
    Check,
    After,
    /// Stage 3: the away question.
    AwayQuestion,
    /// Stage 3: the away code window's line above the digits, and its line below them.
    AwayTitle,
    AwayUse,
    /// The end lock question, and its line below on what it means.
    EndLockQuestion,
    EndLockRisk,
    /// "Another window is in the way.", or nothing.
    Way,
    /// The time left of the code question and the away code, at the left of the buttons' row.
    Closes,
}

/// How a line is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Plain,
    Bold,
    /// The code's large digits.
    Large,
}

impl Part {
    pub fn style(self) -> Style {
        match self {
            Part::Again | Part::Way => Style::Bold,
            Part::Code => Style::Large,
            _ => Style::Plain,
        }
    }

    /// Its text in `view`.
    pub fn text(self, view: &View) -> String {
        match (self, view.question) {
            (Part::Question, _) => ALLOW.to_string(),
            (Part::Title, _) => TITLE.to_string(),
            (Part::Again, _) => AGAIN.to_string(),
            (Part::Code, Question::Code { digits, .. } | Question::AwayCode { digits }) => grouped(&digits),
            (Part::Code, Question::Allow | Question::Away | Question::EndLock) => String::new(),
            (Part::Check, _) => CHECK.to_string(),
            (Part::After, _) => AFTER.to_string(),
            (Part::AwayQuestion, _) => AWAY.to_string(),
            (Part::AwayTitle, _) => AWAY_CODE.to_string(),
            (Part::AwayUse, _) => AWAY_CODE_USE.to_string(),
            (Part::EndLockQuestion, _) => END_LOCK_ASK.to_string(),
            (Part::EndLockRisk, _) => END_LOCK_RISK.to_string(),
            (Part::Way, _) => if view.in_the_way { IN_THE_WAY.to_string() } else { String::new() },
            (Part::Closes, _) => view.closes_in(),
        }
    }
}

/// The lines of a window, top to bottom.
fn parts_of(question: &Question) -> Vec<Part> {
    match question {
        Question::Allow => vec![Part::Question, Part::Way],
        Question::Code { again, .. } => {
            let mut parts = vec![Part::Title];
            if *again {
                parts.push(Part::Again);
            }
            parts.extend([Part::Code, Part::Check, Part::After, Part::Way, Part::Closes]);
            parts
        }
        Question::Away => vec![Part::AwayQuestion, Part::Way],
        Question::AwayCode { .. } => vec![Part::AwayTitle, Part::Code, Part::AwayUse, Part::Way, Part::Closes],
        Question::EndLock => vec![Part::EndLockQuestion, Part::EndLockRisk, Part::Way],
    }
}

/// The rows of `question`'s buttons, top to bottom, each read left to right: the away question's
/// three answers on one row and Cancel below them on the right; the others on one row.
fn rows(question: &Question) -> Vec<&'static [Button]> {
    match question {
        Question::Away => vec![&[Button::Day, Button::Week, Button::Open], &[Button::No]],
        _ => vec![parts::buttons(*question)],
    }
}

/// A rectangle, in pixels: in the window's client area, or on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    fn contains(&self, x: i32, y: i32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }

    /// Whether the two share any pixel.
    pub fn overlaps(&self, other: &Rect) -> bool {
        self.left < other.right && other.left < self.right && self.top < other.bottom && other.top < self.bottom
    }
}

/// The client area's width, in pixels at 96 dpi.
const WIDTH: i32 = 440;
/// Its margins at the sides, at the top and at the bottom.
const SIDE: i32 = 24;
const TOP: i32 = 20;
const BOTTOM: i32 = 18;
/// Each line's height, and the gaps.
const LINE: i32 = 26;
const CODE: i32 = 64;
const CHECK_LINES: i32 = 46;
const QUESTION_LINES: i32 = 66;
const GAP: i32 = 8;
const ROW_GAP: i32 = 10;
/// A button's size, and the gap between the two.
const BUTTON_W: i32 = 132;
const BUTTON_H: i32 = 34;
const BUTTON_GAP: i32 = 10;
/// The fonts' heights in pixels at 96 dpi.
const PLAIN_PX: i32 = 15;
const LARGE_PX: i32 = 44;

/// Where each part of a window sits at a dpi, in pixels of its client area.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub dpi: u32,
    pub width: i32,
    pub height: i32,
    /// The lines, top to bottom. Closes sits at the left of the buttons' last row.
    pub parts: Vec<(Part, Rect)>,
    /// The buttons, in the order they are read (`parts::buttons`).
    pub buttons: Vec<(Button, Rect)>,
}

impl Frame {
    /// The frame of `question`'s window at `dpi`; a dpi Windows couldn't give (0) counts as 96.
    pub fn at(question: &Question, dpi: u32) -> Frame {
        let dpi = if dpi == 0 { 96 } else { dpi };
        let px = |dips: i32| scale(dips, dpi);
        let mut parts = Vec::new();
        let mut y = TOP;
        let mut place = |part: Part, height: i32, gap: i32, y: &mut i32| {
            parts.push((part, Rect { left: px(SIDE), top: px(*y), right: px(WIDTH - SIDE), bottom: px(*y + height) }));
            *y += height + gap;
        };
        match question {
            Question::Allow => place(Part::Question, QUESTION_LINES, GAP, &mut y),
            Question::Away => place(Part::AwayQuestion, QUESTION_LINES, GAP, &mut y),
            Question::Code { again, .. } => {
                place(Part::Title, LINE, 0, &mut y);
                if *again {
                    place(Part::Again, LINE, 0, &mut y);
                }
                y += GAP;
                place(Part::Code, CODE, GAP, &mut y);
                place(Part::Check, CHECK_LINES, 0, &mut y);
                place(Part::After, LINE, 0, &mut y);
            }
            Question::AwayCode { .. } => {
                place(Part::AwayTitle, LINE, 0, &mut y);
                y += GAP;
                place(Part::Code, CODE, GAP, &mut y);
                place(Part::AwayUse, CHECK_LINES, 0, &mut y);
            }
            Question::EndLock => {
                place(Part::EndLockQuestion, LINE, 0, &mut y);
                place(Part::EndLockRisk, CHECK_LINES, GAP, &mut y);
            }
        }
        place(Part::Way, LINE, ROW_GAP, &mut y);
        // Each row of buttons sits at the right, the last one on the right edge. A row of three
        // fills the width; a shorter one has buttons of the one size.
        let mut placed = Vec::new();
        let mut row = (y, y + BUTTON_H);
        let mut first_left = px(WIDTH - SIDE);
        for (number, buttons) in rows(question).into_iter().enumerate() {
            if number > 0 {
                row = (row.1 + BUTTON_GAP, row.1 + BUTTON_GAP + BUTTON_H);
            }
            let count = buttons.len() as i32;
            let wide = if count >= 3 { (WIDTH - 2 * SIDE - (count - 1) * BUTTON_GAP) / count } else { BUTTON_W };
            let mut right = WIDTH - SIDE;
            for button in buttons.iter().rev() {
                let rect = Rect { left: px(right - wide), top: px(row.0), right: px(right), bottom: px(row.1) };
                placed.push((*button, rect));
                first_left = rect.left;
                right -= wide + BUTTON_GAP;
            }
        }
        if matches!(question, Question::Code { .. } | Question::AwayCode { .. }) {
            parts.push((Part::Closes, Rect { left: px(SIDE), top: px(row.0), right: first_left - px(BUTTON_GAP), bottom: px(row.1) }));
        }
        let buttons = parts::buttons(*question)
            .iter()
            .filter_map(|button| placed.iter().find(|(placed, _)| placed == button).copied())
            .collect();
        Frame { dpi, width: px(WIDTH), height: px(row.1 + BOTTOM), parts, buttons }
    }

    /// A font's height in pixels.
    pub fn font_px(&self, style: Style) -> i32 {
        scale(if style == Style::Large { LARGE_PX } else { PLAIN_PX }, self.dpi)
    }

    /// Where `button` sits, if the window has it.
    pub fn rect(&self, button: Button) -> Option<Rect> {
        self.buttons.iter().find(|(on, _)| *on == button).map(|(_, rect)| *rect)
    }

    /// The button a point (`x`, `y`) of the client area is on, whether it is live or not.
    pub fn button_at(&self, x: i32, y: i32) -> Option<Button> {
        self.buttons.iter().find(|(_, rect)| rect.contains(x, y)).map(|(button, _)| *button)
    }
}

/// `dips` at `dpi`, rounded.
fn scale(dips: i32, dpi: u32) -> i32 {
    ((i64::from(dips) * i64::from(dpi) + 48) / 96) as i32
}

/// Where a window `width` by `height` goes on a screen `screen_w` by `screen_h`: its middle, and
/// never off the top left corner.
pub fn centred(screen_w: i32, screen_h: i32, width: i32, height: i32) -> (i32, i32) {
    (((screen_w - width) / 2).max(0), ((screen_h - height) / 2).max(0))
}

/// The most windows a read walks past above the ask window, visible or not, before it gives up: a
/// read cut off counts as a window in the way.
pub const MOST_ABOVE: usize = 4096;

/// One visible window above the ask window, as read: its place on the screen, None when it couldn't
/// be read, and the compositor's cloak word for it (`DWMWA_CLOAKED`), None when that couldn't be
/// read. The word is 0 for a window that is drawn. Any other word says why it is not: its program,
/// the shell (Start and Search keep their windows visible but cloaked) or its owner cloaked it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Above {
    pub place: Option<Rect>,
    pub cloaked: Option<u32>,
}

impl Above {
    /// Whether the window is drawn, so it can lie over the ask window. A cloaked window draws
    /// nothing. A cloak word that couldn't be read counts as drawn.
    pub fn drawn(&self) -> bool {
        self.cloaked.is_none_or(|word| word == 0)
    }
}

/// One read of the windows above the ask window: whether any lies over any part of it. `own` is the
/// ask window's place on the screen, None when it couldn't be read. `above` holds each visible
/// window above it. `whole`: the read reached the top. A cloaked window is left out, as it draws
/// nothing. Whatever else can't be read, and a read cut off, counts as a window in the way.
pub fn in_the_way(own: Option<Rect>, above: &[Above], whole: bool) -> bool {
    let Some(own) = own else { return true };
    let over = |window: &Above| window.drawn() && window.place.is_none_or(|place| place.overlaps(&own));
    !whole || above.len() > MOST_ABOVE || above.iter().any(over)
}

/// One question's window that is up: when it came up and was first painted, what the reads of the
/// windows above it found, the button pressed on it, and whether it is over.
#[derive(Debug)]
pub struct Ask {
    question: Question,
    up: Instant,
    painted: Option<Instant>,
    /// The first read of the run of clear reads that goes on now.
    clear_since: Option<Instant>,
    /// The last read, and whether it found a window in the way.
    read: Option<(Instant, bool)>,
    pressed: Option<Button>,
    over: bool,
}

impl Ask {
    /// `question`'s window, up from `now`, not painted yet and not read yet.
    pub fn new(question: Question, now: Instant) -> Ask {
        Ask { question, up: now, painted: None, clear_since: None, read: None, pressed: None, over: false }
    }

    pub fn question(&self) -> Question {
        self.question
    }

    /// The window was painted at `now`: the first time starts its dead time.
    pub fn painted(&mut self, now: Instant) {
        self.painted.get_or_insert(now);
    }

    /// A read of the windows above at `now` (`in_the_way`).
    pub fn read(&mut self, now: Instant, in_the_way: bool) {
        let gap = self.read.is_some_and(|(last, _)| now.saturating_duration_since(last) > READ_GAP);
        if in_the_way {
            self.clear_since = None;
        } else if gap || self.clear_since.is_none() {
            self.clear_since = Some(now);
        }
        self.read = Some((now, in_the_way));
    }

    /// Whether the windows above have been clear for the whole last second at `now`.
    fn clear(&self, now: Instant) -> bool {
        let fresh = self.read.is_some_and(|(last, way)| !way && now.saturating_duration_since(last) <= READ_GAP);
        fresh && self.clear_since.is_some_and(|since| now >= since + CLEAR)
    }

    /// Whether a click on `button` can count at `now`. A button the window doesn't have never can.
    pub fn live(&self, button: Button, now: Instant) -> bool {
        let dead_over = self.painted.is_some_and(|painted| now >= painted + parts::dead_for(self.question, button));
        parts::has(self.question, button) && !self.over && dead_over && self.clear(now)
    }

    /// The left button went down on `on` (`Frame::button_at`) at `now`: a press, if that button is
    /// live.
    pub fn down(&mut self, on: Option<Button>, now: Instant) {
        self.pressed = on.filter(|button| self.live(*button, now));
    }

    /// The pointer moved onto `on`, with the left button down or not. The window takes no capture,
    /// so a button let go outside it is never heard: a press is forgotten once the pointer leaves
    /// its button, or a move shows the left button up.
    pub fn moved(&mut self, on: Option<Button>, left_down: bool) {
        if !left_down || on != self.pressed {
            self.pressed = None;
        }
    }

    /// The left button came up on `on` at `now`: the answer when it went down on the same button and
    /// that button is still live. The one answer ends the window.
    pub fn up(&mut self, on: Option<Button>, now: Instant) -> Option<FromAsk> {
        let pressed = self.pressed.take()?;
        if on != Some(pressed) || !self.live(pressed, now) {
            return None;
        }
        self.over = true;
        Some(pressed.answer())
    }

    /// The close box: its answer, once.
    pub fn close_box(&mut self) -> Option<FromAsk> {
        (!std::mem::replace(&mut self.over, true)).then_some(FromAsk::Closed)
    }

    /// The clock: at the question's time the window closes, with no answer.
    pub fn due(&mut self, now: Instant) -> Option<FromAsk> {
        if self.over || now < self.up + parts::ask_time(self.question) {
            return None;
        }
        self.over = true;
        Some(FromAsk::Closed)
    }

    /// What it shows at `now`.
    pub fn view(&self, now: Instant) -> View {
        let time = parts::ask_time(self.question);
        let left = time.saturating_sub(now.saturating_duration_since(self.up));
        let mut live = [false; 5];
        for button in [Button::Yes, Button::No, Button::Day, Button::Week, Button::Open] {
            live[slot(button)] = self.live(button, now);
        }
        View {
            question: self.question,
            live,
            in_the_way: self.read.is_some_and(|(_, way)| way),
            left_s: left.as_secs() + u64::from(left.subsec_nanos() > 0),
            over: self.over || left.is_zero(),
        }
    }
}

/// How Windows is asked to keep a window out of capture, by its own numbers. The window holds each
/// to the library's constant when it is compiled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Affinity {
    /// `WDA_EXCLUDEFROMCAPTURE`: left out of the picture.
    Exclude,
    /// `WDA_MONITOR`: black in the picture.
    Monitor,
}

impl Affinity {
    pub const fn number(self) -> u32 {
        match self {
            Affinity::Exclude => 0x11,
            Affinity::Monitor => 0x01,
        }
    }
}

/// Asks Windows (`set`, true when it took it) to leave the window out of capture, and if it
/// refuses, to show it black. None when it refuses both: the window is then never shown.
pub fn hide(mut set: impl FnMut(Affinity) -> bool) -> Option<Hidden> {
    if set(Affinity::Exclude) {
        Some(Hidden::Exclude)
    } else if set(Affinity::Monitor) {
        Some(Hidden::Monitor)
    } else {
        None
    }
}

/// Windows' keyboard messages, by its own numbers: WM_KEYDOWN to WM_UNICHAR and the input method's
/// composition (0x100 to 0x10F), and the input method's WM_IME_CHAR, WM_IME_KEYDOWN and
/// WM_IME_KEYUP. The window's thread drops every one before it is handed on, so no key reaches the
/// window: its buttons take the mouse only, and none is the default.
pub const KEY_FIRST: u32 = 0x100;
pub const KEY_LAST: u32 = 0x10f;
pub const IME_CHAR: u32 = 0x286;
pub const IME_KEYDOWN: u32 = 0x290;
pub const IME_KEYUP: u32 = 0x291;

/// The left button's bit in a mouse message's wparam, Windows' MK_LBUTTON. Its library constant is
/// in a part of the windows library the helper doesn't build, so the number is kept here alone.
pub const LEFT_DOWN: usize = 0x0001;

/// Whether `message` is one of the keyboard's.
pub fn is_key(message: u32) -> bool {
    (KEY_FIRST..=KEY_LAST).contains(&message) || [IME_CHAR, IME_KEYDOWN, IME_KEYUP].contains(&message)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::bond::{CODE_WAIT, Code, Hidden, MATCHES_GREY, MATCHES_GREY_AGAIN};
    use crate::parts::{ALLOW_WAIT, AWAY_CODE_WAIT, DEAD_TIME, Digits};

    /// A made-up code: the transcript hash's first 4 bytes are the number.
    fn digits(number: u32) -> Digits {
        let mut t = [0; 32];
        t[..4].copy_from_slice(&number.to_be_bytes());
        Digits::of(Code::of(&t))
    }

    fn code(number: u32, again: bool) -> Question {
        Question::Code { digits: digits(number), again }
    }

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// The middle of a rectangle, where a click lands.
    fn middle(rect: Rect) -> (i32, i32) {
        ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2)
    }

    /// An ask up at `t0`, painted at `paint` ms, its windows above read clear every 100 ms from
    /// `t0` up to `until` ms.
    fn clear_ask(question: Question, t0: Instant, paint: u64, until: u64) -> Ask {
        let mut ask = Ask::new(question, t0);
        ask.painted(t0 + ms(paint));
        read_clear(&mut ask, t0, 0, until);
        ask
    }

    /// Clear reads every 100 ms from `from` to `until` ms after `t0`.
    fn read_clear(ask: &mut Ask, t0: Instant, from: u64, until: u64) {
        let mut at = from;
        while at <= until {
            ask.read(t0 + ms(at), false);
            at += 100;
        }
    }

    /// A press and a release of `button` at `at` ms.
    fn click(ask: &mut Ask, button: Button, t0: Instant, at: u64) -> Option<FromAsk> {
        ask.down(Some(button), t0 + ms(at));
        ask.up(Some(button), t0 + ms(at))
    }

    #[test]
    fn the_ask_windows_words_are_the_designs() {
        assert_eq!(
            ALLOW,
            "Let the paired phone control this PC? It can use every window, answer Windows' permission prompts and type on the lock screen."
        );
        assert_eq!((label(&Question::Allow, Button::Yes), label(&Question::Allow, Button::No)), ("Allow control", "Cancel"));
        assert_eq!(IN_THE_WAY, "Another window is in the way.");
        // The code question is stage 2's window, word for word.
        assert_eq!(TITLE, "A phone asks to pair with this PC.");
        assert_eq!(CHECK, "Click Matches only if your own phone shows this same code right now.");
        assert_eq!(AFTER, "After Matches, that phone can see and control this PC.");
        assert_eq!(AGAIN, "A different request. Compare the code again.");
        assert_eq!((label(&code(1, false), Button::Yes), label(&code(1, false), Button::No)), ("Matches", "Doesn't match"));
        let t0 = Instant::now();
        let allow = Ask::new(Question::Allow, t0);
        assert_eq!(allow.view(t0).words(), [ALLOW, "Cancel", "Allow control"]);
        let first = Ask::new(code(482_913, false), t0);
        assert_eq!(
            first.view(t0).words(),
            [TITLE, "482 913", CHECK, AFTER, "Doesn't match", "Matches", "Closes in 2:00."]
        );
        // While a window is in the way it says so.
        let mut covered = Ask::new(Question::Allow, t0);
        covered.read(t0, true);
        assert_eq!(covered.view(t0).words(), [ALLOW, "Cancel", "Allow control", IN_THE_WAY]);
        assert_eq!(Part::Way.text(&covered.view(t0)), IN_THE_WAY);
        assert_eq!(Part::Way.text(&allow.view(t0)), "");
        // A part with no words is not handed to Windows' drawing call: every part of every window
        // gives a text to draw, or none at all, never an empty one.
        assert_eq!(wide(""), None);
        assert_eq!(wide("ab"), Some(vec![0x61, 0x62]));
        assert_eq!(wide(&Part::Way.text(&allow.view(t0))), None);
        assert_eq!(wide(&Part::Way.text(&covered.view(t0))).map(|text| text.len()), Some(IN_THE_WAY.len()));
        for (ask, question) in [(&allow, Question::Allow), (&first, code(482_913, false))] {
            for (part, _) in &Frame::at(&question, 96).parts {
                assert!(wide(&part.text(&ask.view(t0))).is_none_or(|text| !text.is_empty()), "{part:?}");
            }
        }
        // The frames: each part once, top to bottom, the buttons on one row with the no on the left.
        for question in [Question::Allow, code(1, false), code(1, true)] {
            let frame = Frame::at(&question, 96);
            for pair in frame.parts.windows(2) {
                if pair[1].0 != Part::Closes {
                    assert!(pair[0].1.bottom <= pair[1].1.top, "{:?} above {:?}", pair[0].0, pair[1].0);
                }
            }
            let (no, yes) = (frame.rect(Button::No).expect("no"), frame.rect(Button::Yes).expect("yes"));
            assert!(no.right < yes.left);
            assert_eq!((no.top, no.bottom), (yes.top, yes.bottom));
            for (_, rect) in &frame.parts {
                assert!(rect.left >= 0 && rect.right <= frame.width && rect.top >= 0 && rect.bottom <= frame.height);
            }
            assert!(yes.right <= frame.width && yes.bottom <= frame.height);
            assert_eq!(frame.buttons.len(), 2);
        }
        let parts = |question: &Question| Frame::at(question, 96).parts.iter().map(|(part, _)| *part).collect::<Vec<_>>();
        assert_eq!(parts(&Question::Allow), [Part::Question, Part::Way]);
        assert_eq!(parts(&code(1, false)), [Part::Title, Part::Code, Part::Check, Part::After, Part::Way, Part::Closes]);
        assert_eq!(parts(&code(1, true)), [Part::Title, Part::Again, Part::Code, Part::Check, Part::After, Part::Way, Part::Closes]);
    }

    #[test]
    fn the_code_shows_as_two_groups_and_a_second_window_says_so() {
        for (number, shown) in [(482_913, "482 913"), (48_213, "048 213"), (7, "000 007"), (999_999, "999 999"), (0, "000 000")] {
            assert_eq!(grouped(&digits(number)), shown);
        }
        assert_eq!(Part::Code.style(), Style::Large);
        assert_eq!(Part::Again.style(), Style::Bold);
        let frame = Frame::at(&code(1, false), 96);
        assert!(frame.font_px(Style::Large) > 2 * frame.font_px(Style::Plain));
        let t0 = Instant::now();
        assert_eq!(Ask::new(code(48_213, true), t0).view(t0).words()[..3], [TITLE, AGAIN, "048 213"]);
        assert!(Frame::at(&code(1, true), 96).height > Frame::at(&code(1, false), 96).height);
    }

    #[test]
    fn the_dead_second_runs_from_the_first_paint() {
        let t0 = Instant::now();
        assert_eq!(DEAD_TIME, Duration::from_secs(1));
        // Painted 300 ms after it came up, the windows above clear all along: nothing counts before
        // 1 s after the paint, on either button.
        for button in [Button::Yes, Button::No] {
            let mut ask = clear_ask(Question::Allow, t0, 300, 5_000);
            assert!(!ask.live(button, t0 + ms(1_299)));
            assert_eq!(click(&mut ask, button, t0, 1_299), None);
            assert!(ask.live(button, t0 + ms(1_300)));
        }
        // A second paint moves nothing.
        let mut ask = clear_ask(Question::Allow, t0, 300, 5_000);
        ask.painted(t0 + ms(1_200));
        assert!(ask.live(Button::Yes, t0 + ms(1_300)));
        // The code question keeps stage 2's times, from the paint: Matches greyed 2 s (5 s in a
        // second window), Doesn't match never.
        for (again, grey) in [(false, MATCHES_GREY), (true, MATCHES_GREY_AGAIN)] {
            let ask = clear_ask(code(1, again), t0, 300, 10_000);
            let painted = t0 + ms(300);
            assert!(!ask.live(Button::Yes, painted + grey - ms(1)));
            assert!(ask.live(Button::Yes, painted + grey));
            assert!(!ask.view(painted + grey - ms(1)).on(Button::Yes) && ask.view(painted + grey).on(Button::Yes));
            // Doesn't match as soon as the windows above have been clear a second.
            assert!(ask.live(Button::No, t0 + CLEAR));
        }
    }

    #[test]
    fn a_click_before_the_first_paint_never_counts() {
        let t0 = Instant::now();
        // Never painted: no click counts, however late, and the buttons show dead.
        let mut ask = Ask::new(Question::Allow, t0);
        read_clear(&mut ask, t0, 0, 30_000);
        for at in [0, 999, 1_000, 5_000, 30_000] {
            assert_eq!(click(&mut ask, Button::Yes, t0, at), None, "at {at}");
        }
        assert!(!ask.view(t0 + ms(30_000)).on(Button::Yes));
        // Pressed before the paint, let go after it and after the dead second: still nothing.
        let mut ask = Ask::new(code(1, false), t0);
        read_clear(&mut ask, t0, 0, 10_000);
        ask.down(Some(Button::No), t0 + ms(500));
        ask.painted(t0 + ms(600));
        assert_eq!(ask.up(Some(Button::No), t0 + ms(9_000)), None);
        // A fresh press after it counts.
        assert_eq!(click(&mut ask, Button::No, t0, 9_000), Some(FromAsk::No));
    }

    #[test]
    fn a_press_and_release_inside_one_button_after_it_counts() {
        let t0 = Instant::now();
        let mut ask = clear_ask(Question::Allow, t0, 0, 5_000);
        // Pressed on one, let go on the other, or off both: nothing.
        ask.down(Some(Button::No), t0 + ms(2_000));
        assert_eq!(ask.up(Some(Button::Yes), t0 + ms(2_000)), None);
        ask.down(Some(Button::Yes), t0 + ms(2_000));
        assert_eq!(ask.up(None, t0 + ms(2_000)), None);
        // Let go with nothing pressed: nothing.
        assert_eq!(ask.up(Some(Button::Yes), t0 + ms(2_000)), None);
        // Pressed in the dead second, let go after it: nothing; both after it: the answer.
        let mut ask = clear_ask(Question::Allow, t0, 0, 5_000);
        ask.down(Some(Button::Yes), t0 + ms(999));
        assert_eq!(ask.up(Some(Button::Yes), t0 + ms(1_500)), None);
        ask.down(Some(Button::Yes), t0 + ms(1_500));
        assert_eq!(ask.up(Some(Button::Yes), t0 + ms(1_600)), Some(FromAsk::Yes));
        // Dragged off its button with the left button held, or a move with it up: the press goes.
        let mut ask = clear_ask(code(1, false), t0, 0, 10_000);
        ask.down(Some(Button::Yes), t0 + ms(3_000));
        ask.moved(None, true);
        assert_eq!(ask.up(Some(Button::Yes), t0 + ms(3_000)), None);
        ask.down(Some(Button::Yes), t0 + ms(3_000));
        ask.moved(Some(Button::Yes), false);
        assert_eq!(ask.up(Some(Button::Yes), t0 + ms(3_000)), None);
        ask.down(Some(Button::Yes), t0 + ms(3_000));
        ask.moved(Some(Button::Yes), true);
        assert_eq!(ask.up(Some(Button::Yes), t0 + ms(3_100)), Some(FromAsk::Yes));
        // Where the buttons are: each by its place, and nothing else is one.
        for question in [Question::Allow, code(1, false)] {
            let frame = Frame::at(&question, 96);
            let (x, y) = middle(frame.rect(Button::Yes).expect("yes"));
            assert_eq!(frame.button_at(x, y), Some(Button::Yes));
            let (x, y) = middle(frame.rect(Button::No).expect("no"));
            assert_eq!(frame.button_at(x, y), Some(Button::No));
            let (x, y) = middle(frame.parts[0].1);
            assert_eq!(frame.button_at(x, y), None);
            assert_eq!(frame.button_at(-1, -1), None);
        }
        assert_eq!(LEFT_DOWN, 0x0001);
    }

    #[test]
    fn a_cloaked_window_above_draws_nothing_and_is_not_in_the_way() {
        let own = Rect { left: 100, top: 100, right: 500, bottom: 300 };
        let middle = Rect { left: 0, top: 0, right: 1920, bottom: 1080 };
        // The compositor's cloak word: 0 is drawn; 1 by its program, 2 by the shell (Start, Search),
        // 4 from its owner. Any of them, or more than one, draws nothing.
        assert!(in_the_way(Some(own), &[Above { place: Some(middle), cloaked: Some(0) }], true));
        for word in [1, 2, 4, 2 | 4, 0x8000_0000] {
            assert!(!in_the_way(Some(own), &[Above { place: Some(middle), cloaked: Some(word) }], true), "{word}");
            assert!(!Above { place: Some(middle), cloaked: Some(word) }.drawn(), "{word}");
        }
        // A cloak that can't be read counts the window as drawn: fail closed.
        assert!(in_the_way(Some(own), &[Above { place: Some(middle), cloaked: None }], true));
        assert!(Above { place: Some(middle), cloaked: None }.drawn());
        // A cloaked window whose place can't be read draws nothing either.
        assert!(!in_the_way(Some(own), &[Above { place: None, cloaked: Some(2) }], true));
        // A drawn window over it still counts beside a cloaked one, in either order.
        let shell = Above { place: Some(middle), cloaked: Some(2) };
        let over = Above { place: Some(middle), cloaked: Some(0) };
        assert!(in_the_way(Some(own), &[shell, over], true));
        assert!(in_the_way(Some(own), &[over, shell], true));
        // Cloaked windows still count towards the walk's length, and a read cut off is still in the way.
        assert!(in_the_way(Some(own), &vec![shell; MOST_ABOVE + 1], true));
        assert!(in_the_way(Some(own), &[shell], false));
        assert!(in_the_way(None, &[shell], true));
    }

    #[test]
    fn a_window_over_any_part_in_the_last_second_keeps_the_buttons_dead() {
        let own = Rect { left: 100, top: 100, right: 500, bottom: 300 };
        // A window over any part of it is in the way; one beside it, or minimised far off, is not.
        let corner = Rect { left: 499, top: 299, right: 600, bottom: 400 };
        let beside = Rect { left: 500, top: 100, right: 700, bottom: 300 };
        let minimised = Rect { left: -32_000, top: -32_000, right: -31_840, bottom: -31_973 };
        let whole_screen = Rect { left: 0, top: 0, right: 1920, bottom: 1080 };
        let drawn = |place: Option<Rect>| Above { place, cloaked: Some(0) };
        assert!(in_the_way(Some(own), &[drawn(Some(corner))], true));
        assert!(in_the_way(Some(own), &[drawn(Some(whole_screen))], true));
        assert!(!in_the_way(Some(own), &[drawn(Some(beside)), drawn(Some(minimised))], true));
        assert!(!in_the_way(Some(own), &[], true));
        // What can't be read counts as in the way: its own place, a place above, a read cut off.
        assert!(in_the_way(None, &[], true));
        assert!(in_the_way(Some(own), &[drawn(Some(beside)), drawn(None)], true));
        assert!(in_the_way(Some(own), &[drawn(Some(beside))], false));
        assert!(in_the_way(Some(own), &vec![drawn(Some(beside)); MOST_ABOVE + 1], true));
        let t0 = Instant::now();
        // A window over it at 1.5 s: the buttons are dead until a whole second of clear reads after it.
        let mut ask = clear_ask(Question::Allow, t0, 0, 1_400);
        ask.read(t0 + ms(1_500), true);
        assert!(ask.view(t0 + ms(1_500)).in_the_way);
        assert_eq!(click(&mut ask, Button::Yes, t0, 1_500), None);
        read_clear(&mut ask, t0, 1_600, 3_000);
        assert!(!ask.view(t0 + ms(1_600)).in_the_way);
        assert!(!ask.live(Button::Yes, t0 + ms(2_599)));
        assert_eq!(click(&mut ask, Button::Yes, t0, 2_599), None);
        assert_eq!(click(&mut ask, Button::Yes, t0, 2_600), Some(FromAsk::Yes));
        // A press while clear, a window there before the release: nothing.
        let mut ask = clear_ask(Question::Allow, t0, 0, 3_000);
        ask.down(Some(Button::Yes), t0 + ms(3_000));
        ask.read(t0 + ms(3_050), true);
        assert_eq!(ask.up(Some(Button::Yes), t0 + ms(3_060)), None);
        // A gap between reads longer than READ_GAP starts the clear second again.
        let mut ask = clear_ask(Question::Allow, t0, 0, 2_000);
        read_clear(&mut ask, t0, 2_300, 3_000);
        assert!(!ask.live(Button::Yes, t0 + ms(3_000)));
        assert!(!ask.live(Button::Yes, t0 + ms(3_299)));
        read_clear(&mut ask, t0, 3_100, 3_300);
        assert!(ask.live(Button::Yes, t0 + ms(3_300)));
        // And a read that has gone stale is no read: a click 300 ms after the last read is dead.
        assert!(!ask.live(Button::Yes, t0 + ms(3_600)));
        // Never read at all: dead.
        let mut ask = Ask::new(Question::Allow, t0);
        ask.painted(t0);
        assert!(!ask.live(Button::Yes, t0 + ms(5_000)));
        assert_eq!((CLEAR, READ_EVERY, READ_GAP), (Duration::from_secs(1), ms(100), ms(250)));
    }

    #[test]
    fn enter_and_space_press_nothing() {
        // Every keyboard message is dropped before the window hears it: the key's down, up and
        // character, the system keys' too, and the input method's. So Enter (0x0D) and Space (0x20)
        // reach no button, and there is no default button to press.
        for message in [0x100, 0x101, 0x102, 0x103, 0x104, 0x105, 0x106, 0x107, 0x109, 0x10d, 0x10e, 0x10f, 0x286, 0x290, 0x291] {
            assert!(is_key(message), "{message:#x}");
        }
        // The mouse, painting, the timer and the close box's message do reach it.
        for message in [0x0f, 0x10, 0x14, 0x21, 0x113, 0x200, 0x201, 0x202, 0x2e0] {
            assert!(!is_key(message), "{message:#x}");
        }
        // Only a press and a release with the mouse answer: an ask left alone gives nothing, and a
        // release with no press before it gives nothing.
        let t0 = Instant::now();
        let mut ask = clear_ask(Question::Allow, t0, 0, 5_000);
        assert_eq!(ask.up(Some(Button::Yes), t0 + ms(4_000)), None);
        assert_eq!(ask.up(Some(Button::No), t0 + ms(4_000)), None);
    }

    #[test]
    fn one_answer_or_60_s_ends_it() {
        let t0 = Instant::now();
        // One answer: after it nothing more counts, not even the close box.
        let mut ask = clear_ask(Question::Allow, t0, 0, 5_000);
        assert_eq!(click(&mut ask, Button::No, t0, 2_000), Some(FromAsk::No));
        assert_eq!(click(&mut ask, Button::Yes, t0, 3_000), None);
        assert_eq!(ask.close_box(), None);
        assert_eq!(ask.due(t0 + ALLOW_WAIT), None);
        assert!(ask.view(t0 + ms(3_000)).over);
        // The close box answers once.
        let mut ask = clear_ask(Question::Allow, t0, 0, 5_000);
        assert_eq!(ask.close_box(), Some(FromAsk::Closed));
        assert_eq!(ask.close_box(), None);
        assert_eq!(click(&mut ask, Button::Yes, t0, 3_000), None);
        // At 60 s it closes with no answer; the code question at stage 2's 2 minutes.
        assert_eq!(ALLOW_WAIT, Duration::from_secs(60));
        for (question, time) in [(Question::Allow, ALLOW_WAIT), (code(1, false), CODE_WAIT)] {
            let mut ask = clear_ask(question, t0, 0, 5_000);
            assert_eq!(ask.due(t0 + time - ms(1)), None);
            assert!(!ask.view(t0 + time - ms(1)).over);
            assert_eq!(ask.due(t0 + time), Some(FromAsk::Closed));
            assert_eq!(ask.due(t0 + time + ms(1)), None);
            assert!(ask.view(t0 + time).over);
        }
        // Closes in counts down from 2:00, a second begun counted as whole.
        let closes = |at: u64| Ask::new(code(1, false), t0).view(t0 + ms(at)).closes_in();
        assert_eq!((closes(0), closes(999), closes(1_000), closes(110_500), closes(120_000)), (
            "Closes in 2:00.".to_string(),
            "Closes in 2:00.".to_string(),
            "Closes in 1:59.".to_string(),
            "Closes in 0:10.".to_string(),
            "Closes in 0:00.".to_string()
        ));
    }

    #[test]
    fn windows_is_asked_to_exclude_then_monitor_and_else_nothing_is_shown() {
        assert_eq!((Affinity::Exclude.number(), Affinity::Monitor.number()), (0x11, 0x01));
        let ask = |answers: [bool; 2]| {
            let mut asked = Vec::new();
            let hidden = hide(|affinity| {
                asked.push(affinity);
                answers[asked.len() - 1]
            });
            (hidden, asked)
        };
        assert_eq!(ask([true, false]), (Some(Hidden::Exclude), vec![Affinity::Exclude]));
        assert_eq!(ask([false, true]), (Some(Hidden::Monitor), vec![Affinity::Exclude, Affinity::Monitor]));
        assert_eq!(ask([false, false]), (None, vec![Affinity::Exclude, Affinity::Monitor]));
    }

    #[test]
    fn the_window_grows_with_the_screens_dpi_and_sits_in_the_middle() {
        for question in [Question::Allow, code(1, false)] {
            let small = Frame::at(&question, 96);
            let large = Frame::at(&question, 192);
            assert_eq!((large.width, large.height), (small.width * 2, small.height * 2));
            assert_eq!(large.font_px(Style::Plain), small.font_px(Style::Plain) * 2);
            assert_eq!(Frame::at(&question, 0).width, small.width);
        }
        assert_eq!(centred(1000, 800, 400, 200), (300, 300));
        assert_eq!(centred(1001, 801, 400, 200), (300, 300));
        assert_eq!(centred(300, 100, 400, 200), (0, 0));
    }

    /// A made-up away code: "482913".
    fn away_code() -> Question {
        Question::AwayCode { digits: Digits::of_away(&crate::away::AwayCode::read(b"482913").expect("a code")) }
    }

    /// Stage 3's two windows, the away question and the away code's, in the words of reading 7.
    #[test]
    fn the_away_windows_words_are_the_plans() {
        assert_eq!(AWAY, "Allow this phone to connect from outside your home?");
        assert_eq!(AWAY_CODE, "Your away code:");
        assert_eq!(AWAY_CODE_USE, "You type it on the phone each time you connect away from home.");
        let t0 = Instant::now();
        assert_eq!(Ask::new(Question::Away, t0).view(t0).words(), [AWAY, "1 day", "1 week", "Until I untick it", "Cancel"]);
        assert_eq!(Ask::new(away_code(), t0).view(t0).words(), [AWAY_CODE, "482 913", AWAY_CODE_USE, "Done", "Closes in 2:00."]);
        assert_eq!(AWAY_CODE_WAIT, Duration::from_secs(120));
        assert_eq!(Part::Code.style(), Style::Large);
        // The away question: its three answers on a row filling the width, Cancel below them on the
        // right; each by its place.
        let frame = Frame::at(&Question::Away, 96);
        let rects: Vec<Rect> = [Button::Day, Button::Week, Button::Open, Button::No].map(|button| frame.rect(button).expect("placed")).to_vec();
        assert!(rects[0].right < rects[1].left && rects[1].right < rects[2].left);
        assert_eq!((rects[0].top, rects[1].top), (rects[2].top, rects[2].top));
        assert!(rects[3].top > rects[2].bottom && rects[3].right == rects[2].right);
        assert_eq!(frame.rect(Button::Yes), None);
        for (button, rect) in &frame.buttons {
            assert_eq!(frame.button_at(middle(*rect).0, middle(*rect).1), Some(*button));
            assert!(rect.left >= 0 && rect.right <= frame.width && rect.bottom <= frame.height);
        }
        // The away code's window: one button, Done, and the time left at its left.
        let frame = Frame::at(&away_code(), 96);
        assert_eq!(frame.buttons.iter().map(|(button, _)| *button).collect::<Vec<_>>(), [Button::Yes]);
        let parts = frame.parts.iter().map(|(part, _)| *part).collect::<Vec<_>>();
        assert_eq!(parts, [Part::AwayTitle, Part::Code, Part::AwayUse, Part::Way, Part::Closes]);
        assert_eq!(frame.rect(Button::No), None);
        // The away question's buttons are dead its first second, from the paint, as Allow control's;
        // each answers with its own word, and a button the window doesn't have is never live.
        for (button, answer) in [(Button::Day, FromAsk::Day), (Button::Week, FromAsk::Week), (Button::Open, FromAsk::Open), (Button::No, FromAsk::No)] {
            let mut ask = clear_ask(Question::Away, t0, 300, 5_000);
            assert!(!ask.live(button, t0 + ms(1_299)));
            assert_eq!(click(&mut ask, button, t0, 1_299), None);
            assert_eq!(click(&mut ask, button, t0, 1_300), Some(answer));
        }
        let mut ask = clear_ask(Question::Away, t0, 0, 5_000);
        assert!(!ask.live(Button::Yes, t0 + ms(3_000)));
        assert_eq!(click(&mut ask, Button::Yes, t0, 3_000), None);
        let mut ask = clear_ask(away_code(), t0, 0, 5_000);
        for button in [Button::No, Button::Day, Button::Week, Button::Open] {
            assert!(!ask.view(t0 + ms(3_000)).on(button));
        }
        assert_eq!(click(&mut ask, Button::Yes, t0, 3_000), Some(FromAsk::Yes));
        // At its 2 minutes the away code's window closes.
        let mut ask = clear_ask(away_code(), t0, 0, 5_000);
        assert_eq!(ask.due(t0 + AWAY_CODE_WAIT - ms(1)), None);
        assert_eq!(ask.due(t0 + AWAY_CODE_WAIT), Some(FromAsk::Closed));
    }

    /// The untick of Lock the PC after away control (the unlock and end-lock plan, part H5): the
    /// question says what it exposes, in words, and its buttons are as Allow control's.
    #[test]
    fn the_end_lock_question_says_the_pc_stays_unlocked() {
        assert_eq!(END_LOCK_ASK, "Stop locking the PC after away control?");
        // Every end of it, the plain close too, not a lost link alone.
        assert_eq!(END_LOCK_RISK, "After away control ends, in any way, the PC stays unlocked.");
        // Its place holds two lines, as the code question's does, and it is no longer than that one.
        assert!(END_LOCK_RISK.len() <= CHECK.len());
        let t0 = Instant::now();
        assert_eq!(Ask::new(Question::EndLock, t0).view(t0).words(), [END_LOCK_ASK, END_LOCK_RISK, "Cancel", "Don't lock"]);
        let frame = Frame::at(&Question::EndLock, 96);
        assert_eq!(frame.parts.iter().map(|(part, _)| *part).collect::<Vec<_>>(), [Part::EndLockQuestion, Part::EndLockRisk, Part::Way]);
        assert!(frame.parts.windows(2).all(|two| two[0].1.bottom <= two[1].1.top));
        // Dead its first second from the paint, then each its own answer; 60 s with none closes it.
        for (button, answer) in [(Button::Yes, FromAsk::Yes), (Button::No, FromAsk::No)] {
            let mut ask = clear_ask(Question::EndLock, t0, 300, 5_000);
            assert!(!ask.live(button, t0 + ms(1_299)));
            assert_eq!(click(&mut ask, button, t0, 1_299), None);
            assert_eq!(click(&mut ask, button, t0, 1_300), Some(answer));
        }
        let mut ask = clear_ask(Question::EndLock, t0, 0, 5_000);
        assert_eq!(ask.due(t0 + ms(59_999)), None);
        assert_eq!(ask.due(t0 + ms(60_000)), Some(FromAsk::Closed));
    }

    /// Every text of every window, the two layouts of stage 3 among them, is handed to Windows'
    /// drawing call as words or not at all: never an empty text (`wide`), so the window can't end at
    /// its first paint as install 1's did. Each button the window has has a label.
    #[test]
    fn every_text_of_both_layouts_is_non_empty() {
        let t0 = Instant::now();
        for question in [Question::Allow, code(1, false), code(1, true), Question::Away, away_code(), Question::EndLock] {
            for covered in [false, true] {
                let mut ask = Ask::new(question, t0);
                ask.read(t0, covered);
                let view = ask.view(t0);
                for dpi in [96, 144, 192] {
                    let frame = Frame::at(&question, dpi);
                    for (part, rect) in &frame.parts {
                        let text = part.text(&view);
                        assert!(wide(&text).is_none_or(|text| !text.is_empty()), "{part:?}");
                        // Only the line about a window in the way may be empty, when none is.
                        assert!(!text.is_empty() || (*part == Part::Way && !covered), "{part:?} of {question:?}");
                        assert!(rect.right > rect.left && rect.bottom > rect.top, "{part:?}");
                    }
                    assert_eq!(frame.buttons.iter().map(|(button, _)| *button).collect::<Vec<_>>(), parts::buttons(question));
                    for (button, rect) in &frame.buttons {
                        assert!(!label(&question, *button).is_empty(), "{button:?} of {question:?}");
                        assert!(wide(label(&question, *button)).is_some_and(|text| !text.is_empty()));
                        assert!(rect.left >= 0 && rect.right <= frame.width && rect.bottom <= frame.height, "{button:?}");
                    }
                    // No two buttons share a pixel, and none lies over a line of text.
                    for (at, (_, one)) in frame.buttons.iter().enumerate() {
                        for (_, other) in &frame.buttons[at + 1..] {
                            assert!(!one.overlaps(other));
                        }
                        for (part, rect) in &frame.parts {
                            assert!(!one.overlaps(rect), "{part:?}");
                        }
                    }
                }
                assert!(view.words().iter().all(|word| !word.is_empty()));
            }
        }
        // A button the window doesn't have has no label, and is never drawn.
        assert_eq!(label(&Question::Allow, Button::Day), "");
        assert_eq!(label(&away_code(), Button::No), "");
    }
}
