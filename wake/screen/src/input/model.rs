//! The model sink: a made-up desktop the size of the test pattern, drawn on the pattern. The
//! development build only. It makes no Windows call at all: what the gate lets through is kept
//! here, and the pattern draws it, so the page can see where a tap landed.
//! Design: "The three sinks" in docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//!
//! It turns Windows' scale back into pixels by cutting off, so every development run tests the
//! scale rule there and back. Its checks answer from its two pretend boxes and from the test
//! commands (`front normal|admin|none`, `secure on|off`). Its character keys go through one of two
//! fixed layout tables, so no test depends on the layout of the PC it runs on.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::keys::{self, BACKSPACE, LEFT_ALT, LEFT_CTRL, LEFT_SHIFT, LEFT_WIN, SPACE};
use super::scale::pixel_cut;
use super::sink::InputSink;
use super::target::{self, Found, Readable, Target};
use super::wire::{Button, Reason};
use crate::desk::Desk;

/// The words on the pattern while the model is drawn.
pub const CAPTION: &str = "MODEL: input is drawn here, not injected";
pub const ADMIN_LABEL: &str = "admin window (pretend)";
pub const HELPER_LABEL: &str = "helper window (pretend)";
/// The pretend screens of the secure desktop, and one the input thread can't reach.
pub const PROMPT_LABEL: &str = "Windows asks for permission (pretend)";
pub const LOCK_LABEL: &str = "Lock screen (pretend)";
pub const SIGNIN_LABEL: &str = "Sign-in screen (pretend)";
pub const UNREACHABLE_LABEL: &str = "A desktop out of reach (pretend)";
/// The typed line keeps this many characters, the newest.
pub const TYPED_MOST: usize = 64;
/// A click's ring shows for this long.
pub const RING_FOR: Duration = Duration::from_secs(1);

/// Windows' number for a refused call: what a move that is made to fail answers.
pub const MOVE_REFUSED: u32 = 5;

const ENTER: u8 = 0x1c;
/// What Enter adds to the typed line.
const ENTER_MARK: char = '\u{b6}';

/// A rectangle in desktop pixels: left and top inside, right and bottom just outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Rect {
    pub fn contains(&self, x: u32, y: u32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// The nine targets, numbered 1 to 9 row by row, centred at 1/6, 1/2 and 5/6 of each side. On a
/// picture too small for them, or none yet, they are cut to the picture.
pub fn targets(w: u32, h: u32) -> [Rect; 9] {
    let half = (w.min(h) / 24).max(4);
    let xs = [w / 6, w / 2, w * 5 / 6];
    let ys = [h / 6, h / 2, h * 5 / 6];
    std::array::from_fn(|i| {
        let (x, y) = (xs[i % 3], ys[i / 3]);
        Rect {
            left: x.saturating_sub(half),
            top: y.saturating_sub(half),
            right: (x + half).min(w),
            bottom: (y + half).min(h),
        }
    })
}

/// The box a click is refused in as an admin window's: between the top two rows, on the left.
pub fn admin_box(w: u32, h: u32) -> Rect {
    Rect { left: w / 4, top: h / 4, right: w * 5 / 12, bottom: h * 5 / 12 }
}

/// The box a click is refused in as the helper's own window: between the top two rows, on the right.
pub fn helper_box(w: u32, h: u32) -> Rect {
    Rect { left: w * 7 / 12, top: h / 4, right: w * 3 / 4, bottom: h * 5 / 12 }
}

/// The striped band that moves with the wheel: between the bottom two rows, on the left.
pub fn wheel_band(w: u32, h: u32) -> Rect {
    Rect { left: w / 4, top: h * 7 / 12, right: w * 5 / 12, bottom: h * 3 / 4 }
}

/// The panel that names a pretend screen: across the top, above the first row of targets.
pub fn screen_panel(w: u32, h: u32) -> Rect {
    Rect { left: w / 4, top: h / 48, right: w * 3 / 4, bottom: h / 10 }
}

/// What the model says has the keyboard: `front normal`, `front admin`, `front none`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Front {
    #[default]
    Normal,
    Admin,
    Nothing,
}

/// The two stand-in layouts: US, and one where Z and Y swap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Us,
    ZySwap,
}

/// Where a character is on a layout: its key's scan code, and whether Shift is needed with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyFor {
    pub scan: u8,
    pub shift: bool,
}

/// The US layout's letters a to z, by scan code.
const LETTERS: [u8; 26] = [
    0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19, 0x10, 0x13,
    0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
];
/// The US layout's other characters: unshifted, shifted, scan code.
const OTHERS: [(char, char, u8); 22] = [
    ('1', '!', 0x02), ('2', '@', 0x03), ('3', '#', 0x04), ('4', '$', 0x05), ('5', '%', 0x06), ('6', '^', 0x07),
    ('7', '&', 0x08), ('8', '*', 0x09), ('9', '(', 0x0a), ('0', ')', 0x0b), ('-', '_', 0x0c), ('=', '+', 0x0d),
    ('[', '{', 0x1a), (']', '}', 0x1b), (';', ':', 0x27), ('\'', '"', 0x28), ('`', '~', 0x29), ('\\', '|', 0x2b),
    (',', '<', 0x33), ('.', '>', 0x34), ('/', '?', 0x35), (' ', ' ', SPACE),
];

/// The key for a character on a layout, as the real sink finds it: a letter or a digit is its own
/// key, with no Shift added (so Ctrl+Z is Ctrl+Z on every layout); anything else is looked up, and
/// None when the layout has no key for it.
pub fn key_for(layout: Layout, c: char) -> Option<KeyFor> {
    if c.is_ascii_alphabetic() {
        let mut letter = c.to_ascii_lowercase();
        if layout == Layout::ZySwap {
            letter = match letter {
                'y' => 'z',
                'z' => 'y',
                other => other,
            };
        }
        return Some(KeyFor { scan: LETTERS[usize::from(letter as u8 - b'a')], shift: false });
    }
    OTHERS.iter().find_map(|&(plain, shifted, scan)| {
        if c == plain {
            Some(KeyFor { scan, shift: false })
        } else if c == shifted {
            Some(KeyFor { scan, shift: true })
        } else {
            None
        }
    })
}

/// What a character key types with Shift held, as the PC would: a letter in capitals, and the
/// shifted character of the US key that makes it (`1` gives `!`, `-` gives `_`). A character
/// with no key here comes back as it is; `key_for` has refused it before this is asked.
fn shifted(c: char) -> char {
    if c.is_ascii_alphabetic() {
        return c.to_ascii_uppercase();
    }
    OTHERS.iter().find(|&&(plain, shifted, _)| c == plain || c == shifted).map_or(c, |&(_, shifted, _)| shifted)
}

/// A click's ring.
#[derive(Clone, Copy, Debug)]
struct Ring {
    x: u32,
    y: u32,
    button: Button,
    at: Instant,
}

/// The made-up desktop.
#[derive(Debug, Default)]
struct Model {
    w: u32,
    h: u32,
    pointer: (u32, u32),
    buttons: u8,
    /// The keys held, in the order pressed.
    keys: Vec<u8>,
    typed: VecDeque<char>,
    /// The last named key or character key, as it would land.
    last: Option<String>,
    rings: Vec<Ring>,
    wheel: (i32, i32),
    lit: [bool; 9],
    front: Front,
    secure: bool,
    /// The input desktop as the desktop commands say it: the normal one, or a pretend screen.
    screen: Desk,
    /// The sink's move to another desktop fails.
    no_move: bool,
    layout: Layout,
}

impl Model {
    /// The pixel a place on Windows' scale names, cut off as Windows may cut it.
    fn pixel(&self, nx: u16, ny: u16) -> (u32, u32) {
        (pixel_cut(nx, self.w), pixel_cut(ny, self.h))
    }

    /// Ctrl, Alt or Win is held: a key is a shortcut then, not typing.
    fn shortcut(&self) -> bool {
        self.keys.iter().any(|&code| [LEFT_CTRL, LEFT_ALT, LEFT_WIN].contains(&code))
    }

    /// The held modifiers as a shortcut's start: "Ctrl+Shift+".
    fn chord(&self) -> String {
        let mut chord = String::new();
        for (code, name) in [(LEFT_CTRL, "Ctrl"), (LEFT_SHIFT, "Shift"), (LEFT_ALT, "Alt"), (LEFT_WIN, "Win")] {
            if self.keys.contains(&code) {
                chord.push_str(name);
                chord.push('+');
            }
        }
        chord
    }

    fn type_char(&mut self, c: char) {
        if self.typed.len() == TYPED_MOST {
            self.typed.pop_front();
        }
        self.typed.push_back(c);
    }
}

/// A key's short name on the strip: the four modifiers by their plain names, the rest by the
/// page's.
fn key_name(code: u8) -> &'static str {
    match code {
        LEFT_CTRL => "Ctrl",
        LEFT_SHIFT => "Shift",
        LEFT_ALT => "Alt",
        LEFT_WIN => "Win",
        _ => keys::by_code(code).map_or("?", |key| key.name),
    }
}

fn button_name(button: Button) -> &'static str {
    match button {
        Button::Primary => "primary",
        Button::Secondary => "secondary",
        Button::Middle => "middle",
    }
}

/// What the pattern draws for the model, at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    pub w: u32,
    pub h: u32,
    /// Where the cursor is drawn: the model's pointer, in place of the pattern's own.
    pub pointer: (u32, u32),
    /// The nine targets, and whether a click has lit each.
    pub targets: [(Rect, bool); 9],
    pub admin: Rect,
    pub helper: Rect,
    pub band: Rect,
    /// The clicks of the last second: place and button.
    pub rings: Vec<(u32, u32, Button)>,
    /// The strip naming what is held.
    pub held: String,
    /// The last 64 characters typed.
    pub typed: String,
    /// The last named key or character key.
    pub last: String,
    /// What the test commands set: what has the keyboard, and the pretend permission prompt.
    pub status: String,
    /// The pretend screen of the desktop commands, if one shows: its panel and its label.
    pub screen: Option<(Rect, &'static str)>,
    /// The wheel's steps added up, across and down: the band's stripes move by them.
    pub wheel: (i32, i32),
}

/// The model, shared by the sink on the input thread, the pattern on the video thread and the
/// test commands on the session's thread.
#[derive(Clone, Debug, Default)]
pub struct Shared(Arc<Mutex<Model>>);

impl Shared {
    /// The model, also after a thread panicked holding it: it holds nothing that can be left
    /// half done.
    fn model(&self) -> MutexGuard<'_, Model> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The pattern's size: a new desktop, with the pointer in the middle and nothing lit or rung.
    pub fn resize(&self, w: u32, h: u32) {
        let mut model = self.model();
        model.w = w;
        model.h = h;
        model.pointer = (w / 2, h / 2);
        model.rings.clear();
        model.lit = [false; 9];
    }

    pub fn set_front(&self, front: Front) {
        self.model().front = front;
    }

    pub fn set_secure(&self, on: bool) {
        self.model().secure = on;
    }

    /// The desktop commands under full: the input desktop is the normal one, or a pretend screen.
    pub fn set_screen(&self, screen: Desk) {
        self.model().screen = screen;
    }

    /// `move fail input` and `move ok`: whether the sink's move to another desktop fails.
    pub fn set_no_move(&self, fails: bool) {
        self.model().no_move = fails;
    }

    pub fn set_layout(&self, layout: Layout) {
        self.model().layout = layout;
    }

    /// Where the cursor is, in desktop pixels.
    pub fn pointer(&self) -> (u32, u32) {
        self.model().pointer
    }

    /// What to draw at `now`.
    pub fn scene(&self, now: Instant) -> Scene {
        let model = self.model();
        let (w, h) = (model.w, model.h);
        let targets = targets(w, h);
        let mut held: Vec<&str> = Button::ALL.into_iter().filter(|b| model.buttons & b.bit() != 0).map(button_name).collect();
        held.extend(model.keys.iter().map(|&code| key_name(code)));
        let held = if held.is_empty() { "Held: nothing".to_string() } else { format!("Held: {}", held.join(" ")) };
        let front = match model.front {
            Front::Normal => "normal window",
            Front::Admin => ADMIN_LABEL,
            Front::Nothing => "nothing",
        };
        let secure = if model.secure { " | Secure (pretend)" } else { "" };
        Scene {
            w,
            h,
            pointer: model.pointer,
            targets: std::array::from_fn(|i| (targets[i], model.lit[i])),
            admin: admin_box(w, h),
            helper: helper_box(w, h),
            band: wheel_band(w, h),
            rings: model
                .rings
                .iter()
                .filter(|ring| now.saturating_duration_since(ring.at) < RING_FOR)
                .map(|ring| (ring.x, ring.y, ring.button))
                .collect(),
            held,
            typed: model.typed.iter().collect(),
            last: format!("Last key: {}", model.last.as_deref().unwrap_or("none")),
            status: format!("Keyboard: {front}{secure}"),
            screen: match model.screen {
                Desk::Normal => None,
                Desk::Prompt => Some(PROMPT_LABEL),
                Desk::Lock => Some(LOCK_LABEL),
                Desk::Signin => Some(SIGNIN_LABEL),
                Desk::Unreachable => Some(UNREACHABLE_LABEL),
            }
            .map(|label| (screen_panel(w, h), label)),
            wheel: model.wheel,
        }
    }
}

/// The sink the development build's input thread drives.
pub struct ModelSink {
    shared: Shared,
    clock: fn() -> Instant,
    /// The core's own read of the lock: the test commands' pretend one.
    lock: Box<dyn FnMut() -> Option<bool> + Send>,
}

impl ModelSink {
    /// A sink whose lock always reads open.
    pub fn new(shared: Shared) -> ModelSink {
        ModelSink::with_lock(shared, || Some(false))
    }

    /// A sink that reads the lock with `lock`.
    pub fn with_lock(shared: Shared, lock: impl FnMut() -> Option<bool> + Send + 'static) -> ModelSink {
        ModelSink { shared, clock: Instant::now, lock: Box::new(lock) }
    }
}

impl InputSink for ModelSink {
    /// Control may start only on a picture of the pattern's size (the real sink's part 2).
    fn self_check(&mut self, w: u32, h: u32) -> Result<(), u8> {
        let model = self.shared.model();
        if model.w == 0 || (model.w, model.h) != (w, h) {
            return Err(2);
        }
        Ok(())
    }

    /// The made-up desktop has no double-click time: the page keeps its own 500 ms.
    fn double_click(&mut self) -> Option<u32> {
        None
    }

    fn check(&mut self, target: Target) -> Found {
        let model = self.shared.model();
        if model.secure {
            return Found::OtherDesktop;
        }
        // A pretend screen of the secure desktop, where the input thread stands under full, for
        // every target; a desktop out of reach is another desktop, as stage 2's prompt is.
        match model.screen {
            Desk::Normal => {}
            Desk::Prompt | Desk::Lock | Desk::Signin => return Found::Secure,
            Desk::Unreachable => return Found::OtherDesktop,
        }
        match target {
            Target::At { x, y } => {
                let (x, y) = (u32::from(x), u32::from(y));
                if admin_box(model.w, model.h).contains(x, y) {
                    Found::Admin
                } else if helper_box(model.w, model.h).contains(x, y) {
                    Found::Own
                } else {
                    Found::Normal
                }
            }
            Target::Keyboard => match model.front {
                Front::Normal => Found::Normal,
                Front::Admin => Found::Admin,
                Front::Nothing => Found::NoWindow,
            },
        }
    }

    fn move_to(&mut self, nx: u16, ny: u16) -> bool {
        let mut model = self.shared.model();
        model.pointer = model.pixel(nx, ny);
        true
    }

    fn button(&mut self, button: Button, down: bool, nx: u16, ny: u16) -> Result<(), Reason> {
        let now = (self.clock)();
        let mut model = self.shared.model();
        let (x, y) = model.pixel(nx, ny);
        model.pointer = (x, y);
        if !down {
            model.buttons &= !button.bit();
            return Ok(());
        }
        model.buttons |= button.bit();
        model.rings.retain(|ring| now.saturating_duration_since(ring.at) < RING_FOR);
        model.rings.push(Ring { x, y, button, at: now });
        if let Some(i) = targets(model.w, model.h).iter().position(|target| target.contains(x, y)) {
            model.lit[i] = true;
        }
        Ok(())
    }

    fn wheel(&mut self, dx: i16, dy: i16, nx: u16, ny: u16) -> Result<(), Reason> {
        let mut model = self.shared.model();
        model.pointer = model.pixel(nx, ny);
        model.wheel.0 = model.wheel.0.saturating_add(i32::from(dx));
        model.wheel.1 = model.wheel.1.saturating_add(i32::from(dy));
        Ok(())
    }

    fn key(&mut self, code: u8, down: bool) -> Result<(), Reason> {
        let mut model = self.shared.model();
        if down {
            if !model.keys.contains(&code) {
                model.keys.push(code);
            }
        } else {
            model.keys.retain(|&held| held != code);
        }
        Ok(())
    }

    fn key_taps(&mut self, code: u8, count: u8) -> Result<(), Reason> {
        let mut model = self.shared.model();
        let times = if count > 1 { format!(" x{count}") } else { String::new() };
        model.last = Some(format!("{}{}{times}", model.chord(), key_name(code)));
        if model.shortcut() {
            return Ok(());
        }
        for _ in 0..count {
            match code {
                BACKSPACE => {
                    model.typed.pop_back();
                }
                SPACE => model.type_char(' '),
                ENTER => model.type_char(ENTER_MARK),
                _ => {}
            }
        }
        Ok(())
    }

    /// With Shift held and no Ctrl, Alt or Win, the key types its shifted character, as on the PC.
    fn char_key(&mut self, unit: u16, shift_held: bool, win_held: bool) -> Result<(), Reason> {
        let mut model = self.shared.model();
        let c = char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}');
        // The key at L is L on both layouts.
        if win_held && c.eq_ignore_ascii_case(&'l') {
            return Err(Reason::Lock);
        }
        if key_for(model.layout, c).is_none() {
            return Err(Reason::NoKey);
        }
        if model.shortcut() {
            let key = if c.is_ascii_alphabetic() { c.to_ascii_uppercase() } else { c };
            model.last = Some(format!("{}{key}", model.chord()));
        } else {
            model.type_char(if shift_held { shifted(c) } else { c });
        }
        Ok(())
    }

    fn text(&mut self, units: &[u16]) -> Result<(), Reason> {
        let mut model = self.shared.model();
        for c in char::decode_utf16(units.iter().copied()) {
            model.type_char(c.unwrap_or('\u{fffd}'));
        }
        Ok(())
    }

    fn release(&mut self, buttons: u8, keys: &[u8]) {
        let mut model = self.shared.model();
        model.buttons &= !buttons;
        model.keys.retain(|held| !keys.contains(held));
    }

    fn can_read(&mut self) -> Readable {
        target::readable(self.check(Target::Keyboard))
    }

    fn still_down(&mut self, buttons: u8, keys: &[u8]) -> (u8, Vec<u8>) {
        let model = self.shared.model();
        (model.buttons & buttons, keys.iter().copied().filter(|code| model.keys.contains(code)).collect())
    }

    /// The made-up desktop has no real window: its helper's box stands for every window of RigWake's,
    /// whichever part shows it.
    fn set_parts(&mut self, _parts: &[u32]) {}

    /// The pretend screen shows once the sink stands on it. `move fail input` refuses the move.
    fn stand_on(&mut self, to: Desk) -> Result<(), u32> {
        let mut model = self.shared.model();
        if model.no_move {
            return Err(MOVE_REFUSED);
        }
        model.screen = to;
        Ok(())
    }

    fn locked(&mut self) -> Option<bool> {
        (self.lock)()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::input::gate::{Can, Gate, Trigger};
    use crate::input::keys::{BACKSPACE, LEFT_CTRL, LEFT_SHIFT, LEFT_WIN, SPACE};
    use crate::input::scale::absolute;
    use crate::input::target::{Found, Reach, Readable, Target, decide};
    use crate::input::wire::{Button, Event as WireEvent, KeyAction, Packet, Reason, write_packet};

    const W: u32 = 1920;
    const H: u32 = 1080;
    const ENTER: u8 = 0x1c;
    const TAB: u8 = 0x0f;

    fn sink() -> (Shared, ModelSink) {
        let shared = Shared::default();
        shared.resize(W, H);
        (shared.clone(), ModelSink::new(shared))
    }

    /// The pixel's place on Windows' scale.
    fn at(x: u32, y: u32) -> (u16, u16) {
        (absolute(x, W).expect("on the screen"), absolute(y, H).expect("on the screen"))
    }

    fn centre(rect: Rect) -> (u32, u32) {
        ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2)
    }

    fn overlap(a: Rect, b: Rect) -> bool {
        a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
    }

    #[test]
    fn nine_targets_at_a_sixth_a_half_and_five_sixths_and_the_boxes_apart_from_them() {
        for (w, h) in [(640, 360), (1280, 720), (1920, 1080), (2560, 1440), (3840, 2160), (1080, 1920)] {
            let targets = targets(w, h);
            let xs = [w / 6, w / 2, w * 5 / 6];
            let ys = [h / 6, h / 2, h * 5 / 6];
            for (i, target) in targets.iter().enumerate() {
                // Numbered 1 to 9, row by row.
                assert_eq!(centre(*target), (xs[i % 3], ys[i / 3]), "target {} at {w} x {h}", i + 1);
                assert!(target.right <= w && target.bottom <= h);
                assert!(target.right - target.left >= 8);
            }
            let others = [admin_box(w, h), helper_box(w, h), wheel_band(w, h), screen_panel(w, h)];
            for (i, a) in targets.iter().chain(&others).enumerate() {
                for (j, b) in targets.iter().chain(&others).enumerate() {
                    assert!(i == j || !overlap(*a, *b), "{i} and {j} overlap at {w} x {h}");
                }
            }
        }
    }

    #[test]
    fn the_targets_of_a_tiny_or_empty_picture_stay_on_it() {
        for (w, h) in [(0, 0), (1, 1), (10, 10), (23, 600), (600, 23)] {
            for target in targets(w, h) {
                assert!(target.left <= target.right && target.top <= target.bottom, "{target:?} at {w} x {h}");
                assert!(target.right <= w && target.bottom <= h, "{target:?} at {w} x {h}");
            }
        }
        // A click on a model that never had a picture lights nothing, and nothing fails.
        let mut empty = ModelSink::new(Shared::default());
        assert_eq!(empty.button(Button::Primary, true, 0, 0), Ok(()));
    }

    #[test]
    fn the_self_check_wants_the_patterns_size() {
        let mut empty = ModelSink::new(Shared::default());
        assert_eq!(empty.self_check(W, H), Err(2), "no picture yet");
        let (_, mut sink) = sink();
        assert_eq!(sink.self_check(W, H), Ok(()));
        assert_eq!(sink.self_check(1280, 720), Err(2));
    }

    #[test]
    fn the_model_cant_say_the_double_click_time() {
        // The made-up desktop has none, so the development build's grants carry no `dbl`.
        let (_, mut sink) = sink();
        assert_eq!(sink.self_check(W, H), Ok(()));
        assert_eq!(sink.double_click(), None);
    }

    #[test]
    fn the_checks_answer_from_the_pretend_boxes_and_the_test_commands() {
        let (shared, mut sink) = sink();
        let place = |rect: Rect| {
            let (x, y) = centre(rect);
            Target::At { x: x as u16, y: y as u16 }
        };
        assert_eq!(sink.check(place(admin_box(W, H))), Found::Admin);
        assert_eq!(sink.check(place(helper_box(W, H))), Found::Own);
        assert_eq!(sink.check(place(targets(W, H)[4])), Found::Normal);
        assert_eq!(decide(sink.check(place(admin_box(W, H))), place(admin_box(W, H)), Reach::Normal), Err(Reason::Admin));
        assert_eq!(decide(sink.check(place(helper_box(W, H))), place(helper_box(W, H)), Reach::Normal), Err(Reason::Own));
        // Under full the pretend admin box takes a click; the helper's own box never does.
        assert_eq!(decide(sink.check(place(admin_box(W, H))), place(admin_box(W, H)), Reach::Full), Ok(()));
        assert_eq!(decide(sink.check(place(helper_box(W, H))), place(helper_box(W, H)), Reach::Full), Err(Reason::Own));

        assert_eq!((sink.check(Target::Keyboard), sink.can_read()), (Found::Normal, Readable::Yes));
        shared.set_front(Front::Admin);
        assert_eq!((sink.check(Target::Keyboard), sink.can_read()), (Found::Admin, Readable::Admin));
        assert_eq!(decide(Found::Admin, Target::Keyboard, Reach::Full), Ok(()));
        shared.set_front(Front::Nothing);
        assert_eq!(sink.check(Target::Keyboard), Found::NoWindow);
        assert_eq!(decide(Found::NoWindow, Target::Keyboard, Reach::Normal), Err(Reason::NoFocus));
        shared.set_front(Front::Normal);

        // A permission prompt: another desktop, for every target, and no read counts. The model's
        // input thread never stands on it, so full refuses it too.
        shared.set_secure(true);
        assert_eq!(sink.check(Target::Keyboard), Found::OtherDesktop);
        assert_eq!(sink.check(place(targets(W, H)[0])), Found::OtherDesktop);
        assert_eq!(sink.can_read(), Readable::OtherDesktop);
        assert_eq!(decide(Found::OtherDesktop, Target::Keyboard, Reach::Full), Err(Reason::Desktop));
        shared.set_secure(false);
        assert_eq!(sink.can_read(), Readable::Yes);
    }

    #[test]
    fn the_pretend_screens_are_the_secure_desktop_and_one_out_of_reach_is_another() {
        let (shared, mut sink) = sink();
        let place = |rect: Rect| {
            let (x, y) = centre(rect);
            Target::At { x: x as u16, y: y as u16 }
        };
        let every = [Target::Keyboard, place(admin_box(W, H)), place(helper_box(W, H)), place(targets(W, H)[4]), place(screen_panel(W, H))];
        for (screen, found, label) in [
            (Desk::Prompt, Found::Secure, PROMPT_LABEL),
            (Desk::Lock, Found::Secure, LOCK_LABEL),
            (Desk::Signin, Found::Secure, SIGNIN_LABEL),
            (Desk::Unreachable, Found::OtherDesktop, UNREACHABLE_LABEL),
        ] {
            shared.set_screen(screen);
            for target in every {
                assert_eq!(sink.check(target), found, "{screen:?} at {target:?}");
            }
            // Full takes input on the secure desktop; normal refuses it as another desktop, as
            // stage 2 does, and nothing takes input on a desktop out of reach.
            assert_eq!(decide(found, Target::Keyboard, Reach::Full).is_ok(), found == Found::Secure, "{screen:?}");
            assert_eq!(decide(found, Target::Keyboard, Reach::Normal), Err(Reason::Desktop), "{screen:?}");
            // The pattern draws the pretend screen in its panel, with its label.
            assert_eq!(shared.scene(Instant::now()).screen, Some((screen_panel(W, H), label)), "{screen:?}");
        }
        // Stage 2's `secure on` is another desktop on a pretend screen too.
        shared.set_secure(true);
        assert_eq!(sink.check(Target::Keyboard), Found::OtherDesktop);
        shared.set_secure(false);
        shared.set_screen(Desk::Normal);
        assert_eq!(sink.check(Target::Keyboard), Found::Normal);
        assert_eq!(shared.scene(Instant::now()).screen, None);
        assert_eq!(
            (PROMPT_LABEL, LOCK_LABEL, SIGNIN_LABEL, UNREACHABLE_LABEL),
            ("Windows asks for permission (pretend)", "Lock screen (pretend)", "Sign-in screen (pretend)", "A desktop out of reach (pretend)")
        );
    }

    /// Full access, build step 3: the sink moves to a pretend screen, and `move fail input` keeps it
    /// where it stands.
    #[test]
    fn the_sinks_move_shows_the_pretend_screen_and_can_be_made_to_fail() {
        let (shared, mut sink) = sink();
        assert_eq!(sink.stand_on(Desk::Lock), Ok(()));
        assert_eq!(shared.scene(Instant::now()).screen.map(|(_, label)| label), Some(LOCK_LABEL));
        assert_eq!(sink.check(Target::Keyboard), Found::Secure);
        shared.set_no_move(true);
        assert_eq!(sink.stand_on(Desk::Normal), Err(MOVE_REFUSED));
        assert_eq!(sink.check(Target::Keyboard), Found::Secure, "it stays where it is");
        shared.set_no_move(false);
        assert_eq!(sink.stand_on(Desk::Normal), Ok(()));
        assert_eq!(shared.scene(Instant::now()).screen, None);
        // Its lock is the test commands' own.
        assert_eq!(sink.locked(), Some(false));
        assert_eq!(ModelSink::with_lock(Shared::default(), || Some(true)).locked(), Some(true));
    }

    #[test]
    fn a_place_on_windows_scale_comes_back_to_its_pixel_by_cutting_off() {
        for (w, h) in [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)] {
            let shared = Shared::default();
            shared.resize(w, h);
            let mut sink = ModelSink::new(shared.clone());
            for (x, y) in [(0, 0), (1, 1), (w / 3, h / 7), (w / 2, h / 2), (w - 1, h - 1)] {
                let (nx, ny) = (absolute(x, w).unwrap(), absolute(y, h).unwrap());
                assert!(sink.move_to(nx, ny));
                assert_eq!(shared.pointer(), (x, y), "at {w} x {h}");
            }
        }
    }

    #[test]
    fn a_click_rings_for_a_second_lights_its_target_and_holds_its_button_until_up() {
        let (shared, mut sink) = sink();
        let start = Instant::now();
        let (x, y) = centre(targets(W, H)[2]);
        let (nx, ny) = at(x, y);
        assert_eq!(sink.button(Button::Secondary, true, nx, ny), Ok(()));
        let scene = shared.scene(start);
        assert_eq!(scene.pointer, (x, y));
        assert_eq!(scene.rings, [(x, y, Button::Secondary)]);
        assert_eq!(scene.targets.iter().map(|(_, lit)| *lit).collect::<Vec<_>>(), [false, false, true, false, false, false, false, false, false]);
        assert_eq!(scene.held, "Held: secondary");
        assert_eq!(sink.button(Button::Secondary, false, nx, ny), Ok(()));
        assert_eq!(shared.scene(start).held, "Held: nothing");
        assert!(shared.scene(start + RING_FOR + Duration::from_millis(500)).rings.is_empty(), "the ring is gone after 1 s");
        // A click outside every target lights none more.
        let (nx, ny) = at(5, 5);
        sink.button(Button::Primary, true, nx, ny).unwrap();
        sink.button(Button::Primary, false, nx, ny).unwrap();
        assert_eq!(shared.scene(start).targets.iter().filter(|(_, lit)| *lit).count(), 1);
    }

    #[test]
    fn the_wheel_moves_the_band_and_the_pointer() {
        let (shared, mut sink) = sink();
        let (nx, ny) = at(100, 200);
        assert_eq!(sink.wheel(0, -240, nx, ny), Ok(()));
        assert_eq!(sink.wheel(120, 120, nx, ny), Ok(()));
        let scene = shared.scene(Instant::now());
        assert_eq!(scene.wheel, (120, -120));
        assert_eq!(scene.pointer, (100, 200));
    }

    #[test]
    fn keys_are_held_tapped_and_released() {
        let (shared, mut sink) = sink();
        assert_eq!(sink.key(LEFT_CTRL, true), Ok(()));
        assert_eq!(sink.key(LEFT_SHIFT, true), Ok(()));
        assert_eq!(shared.scene(Instant::now()).held, "Held: Ctrl Shift");
        assert_eq!(sink.key_taps(TAB, 2), Ok(()));
        assert_eq!(shared.scene(Instant::now()).last, "Last key: Ctrl+Shift+Tab x2");
        assert_eq!(sink.key(LEFT_CTRL, false), Ok(()));
        assert_eq!(sink.still_down(0b111, &[LEFT_CTRL, LEFT_SHIFT, LEFT_WIN]), (0, vec![LEFT_SHIFT]));
        sink.release(0, &[LEFT_SHIFT]);
        assert_eq!(shared.scene(Instant::now()).held, "Held: nothing");
        assert_eq!(sink.still_down(0b111, &[LEFT_SHIFT]), (0, vec![]));
    }

    #[test]
    fn typing_shows_the_last_64_characters() {
        let (shared, mut sink) = sink();
        let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(sink.text(&units("héllo 😀")), Ok(()));
        assert_eq!(shared.scene(Instant::now()).typed, "héllo 😀");
        // Backspace, Space and Enter edit the line when no Ctrl, Alt or Win is held.
        sink.key_taps(BACKSPACE, 2).unwrap();
        sink.key_taps(SPACE, 1).unwrap();
        sink.key_taps(ENTER, 1).unwrap();
        assert_eq!(shared.scene(Instant::now()).typed, "héllo ¶");
        let long: String = (0..100).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        sink.text(&units(&long)).unwrap();
        let typed = shared.scene(Instant::now()).typed;
        assert_eq!(typed.chars().count(), TYPED_MOST);
        assert!(long.ends_with(&typed));
    }

    #[test]
    fn a_character_key_goes_through_the_layout_table() {
        let (shared, mut sink) = sink();
        // With no Ctrl, Alt or Win held it types.
        assert_eq!(sink.char_key(u16::from(b'a'), false, false), Ok(()));
        assert_eq!(sink.char_key(u16::from(b'!'), true, false), Ok(()));
        assert_eq!(shared.scene(Instant::now()).typed, "a!");
        // With Ctrl held it is a shortcut: the letter's own key, on every layout.
        sink.key(LEFT_CTRL, true).unwrap();
        assert_eq!(sink.char_key(u16::from(b'z'), false, false), Ok(()));
        assert_eq!(shared.scene(Instant::now()).last, "Last key: Ctrl+Z");
        assert_eq!(shared.scene(Instant::now()).typed, "a!");
        sink.key(LEFT_CTRL, false).unwrap();
        // No key for it: refused, nothing typed.
        assert_eq!(sink.char_key(0x20ac, false, false), Err(Reason::NoKey));
        // Win with the key at L: refused.
        sink.key(LEFT_WIN, true).unwrap();
        assert_eq!(sink.char_key(u16::from(b'l'), false, true), Err(Reason::Lock));
        assert_eq!(sink.char_key(u16::from(b'L'), true, true), Err(Reason::Lock));
        assert_eq!(shared.scene(Instant::now()).typed, "a!");
    }

    #[test]
    fn a_character_key_with_shift_held_types_what_the_pc_would() {
        let (shared, mut sink) = sink();
        // Shift held and no Ctrl, Alt or Win: a letter in capitals, and on the US keys the
        // shifted character of the key that makes it.
        for c in [b'a', b'Z', b'1', b'-', b'/', b'?', b' '] {
            assert_eq!(sink.char_key(u16::from(c), true, false), Ok(()));
        }
        assert_eq!(shared.scene(Instant::now()).typed, "AZ!_?? ");
        // Without Shift it types the character as before.
        sink.char_key(u16::from(b'a'), false, false).unwrap();
        // On the Z/Y layout a letter is still its own key.
        shared.set_layout(Layout::ZySwap);
        sink.char_key(u16::from(b'z'), true, false).unwrap();
        assert_eq!(shared.scene(Instant::now()).typed, "AZ!_?? aZ");

        // Through the gate: Shift down from the key row, then two character keys.
        let (shared, sink) = self::sink();
        let start = Instant::now();
        let mut gate = Gate::new(sink, || 0, move || start.elapsed());
        gate.begin(1, Can::ALL, 1, W, H).expect("control starts");
        let packet = Packet {
            epoch: 1,
            pkt: 1,
            next: 4,
            place: None,
            buttons: 0,
            keys: vec![LEFT_SHIFT],
            events: vec![
                WireEvent::Key { code: LEFT_SHIFT, action: KeyAction::Down },
                WireEvent::Char(u16::from(b'a')),
                WireEvent::Char(u16::from(b'3')),
            ],
        };
        gate.handle(&write_packet(&packet), start.elapsed());
        let scene = shared.scene(Instant::now());
        assert_eq!((scene.typed.as_str(), scene.held.as_str()), ("A#", "Held: Shift"));
    }

    #[test]
    fn the_two_layout_tables() {
        // Letters and digits are their own virtual key; the scan code is where the layout puts it.
        assert_eq!(key_for(Layout::Us, 'z'), Some(KeyFor { scan: 0x2c, shift: false }));
        assert_eq!(key_for(Layout::Us, 'y'), Some(KeyFor { scan: 0x15, shift: false }));
        assert_eq!(key_for(Layout::ZySwap, 'z'), Some(KeyFor { scan: 0x15, shift: false }));
        assert_eq!(key_for(Layout::ZySwap, 'Y'), Some(KeyFor { scan: 0x2c, shift: false }));
        assert_eq!(key_for(Layout::Us, '1'), Some(KeyFor { scan: 0x02, shift: false }));
        assert_eq!(key_for(Layout::Us, '0'), Some(KeyFor { scan: 0x0b, shift: false }));
        // Anything else is looked up: Shift is added for the ones that need it.
        assert_eq!(key_for(Layout::Us, '-'), Some(KeyFor { scan: 0x0c, shift: false }));
        assert_eq!(key_for(Layout::Us, '?'), Some(KeyFor { scan: 0x35, shift: true }));
        assert_eq!(key_for(Layout::ZySwap, '!'), Some(KeyFor { scan: 0x02, shift: true }));
        assert_eq!(key_for(Layout::Us, '€'), None);
        assert_eq!(key_for(Layout::Us, '\u{0}'), None);
        // Every letter and digit has a key on both, and the two differ only at Z and Y.
        for c in ('a'..='z').chain('A'..='Z').chain('0'..='9') {
            let (us, swap) = (key_for(Layout::Us, c).unwrap(), key_for(Layout::ZySwap, c).unwrap());
            assert_eq!(us == swap, !"yzYZ".contains(c), "{c}");
        }
        // The Z/Y layout, used by the model.
        let (shared, mut sink) = sink();
        shared.set_layout(Layout::ZySwap);
        sink.key(LEFT_CTRL, true).unwrap();
        sink.char_key(u16::from(b'z'), false, false).unwrap();
        assert_eq!(shared.scene(Instant::now()).last, "Last key: Ctrl+Z");
    }

    #[test]
    fn release_all_through_the_gate_leaves_the_model_holding_nothing() {
        let (shared, sink) = sink();
        let start = Instant::now();
        let mut gate = Gate::new(sink, || 0, move || start.elapsed());
        gate.begin(1, Can::ALL, 1, W, H).expect("control starts");
        let (x, y) = centre(targets(W, H)[4]);
        let (x16, y16) = (x as u16, y as u16);
        let packet = Packet {
            epoch: 1,
            pkt: 1,
            next: 4,
            place: Some((x16, y16)),
            buttons: Button::Primary.bit(),
            keys: vec![LEFT_CTRL, LEFT_SHIFT],
            events: vec![
                WireEvent::Key { code: LEFT_CTRL, action: KeyAction::Down },
                WireEvent::Key { code: LEFT_SHIFT, action: KeyAction::Down },
                WireEvent::Button { button: Button::Primary, down: true, x: x16, y: y16 },
            ],
        };
        gate.handle(&write_packet(&packet), start.elapsed());
        let scene = shared.scene(Instant::now());
        assert_eq!(scene.held, "Held: primary Ctrl Shift");
        assert_eq!(scene.pointer, (x, y));
        gate.end(Trigger::Ended);
        assert_eq!(shared.scene(Instant::now()).held, "Held: nothing");
    }

    #[test]
    fn under_full_the_pretend_admin_box_takes_a_click_through_the_gate() {
        let (x, y) = centre(admin_box(W, H));
        let (x16, y16) = (x as u16, y as u16);
        let click = Packet {
            epoch: 1,
            pkt: 1,
            next: 2,
            place: Some((x16, y16)),
            buttons: Button::Primary.bit(),
            keys: Vec::new(),
            events: vec![WireEvent::Button { button: Button::Primary, down: true, x: x16, y: y16 }],
        };
        for (reach, held) in [(Reach::Normal, "Held: nothing"), (Reach::Full, "Held: primary")] {
            let (shared, sink) = sink();
            let start = Instant::now();
            let mut gate = Gate::new(sink, || 0, move || start.elapsed());
            gate.set_reach(reach);
            gate.begin(1, Can::ALL, 1, W, H).expect("control starts");
            gate.handle(&write_packet(&click), start.elapsed());
            assert_eq!(shared.scene(Instant::now()).held, held, "{reach:?}");
        }
    }

    #[test]
    fn what_is_drawn_for_a_model() {
        let (shared, mut sink) = sink();
        let scene = shared.scene(Instant::now());
        // Before any input: the pointer in the middle, nothing lit, held, typed or rung.
        assert_eq!(scene.pointer, (W / 2, H / 2));
        assert_eq!((scene.w, scene.h), (W, H));
        assert!(scene.targets.iter().all(|(_, lit)| !lit));
        assert_eq!(scene.targets.map(|(rect, _)| rect), targets(W, H));
        assert_eq!((scene.admin, scene.helper, scene.band), (admin_box(W, H), helper_box(W, H), wheel_band(W, H)));
        assert_eq!((scene.held.as_str(), scene.typed.as_str(), scene.last.as_str()), ("Held: nothing", "", "Last key: none"));
        assert_eq!(scene.status, "Keyboard: normal window");
        assert_eq!(CAPTION, "MODEL: input is drawn here, not injected");
        assert_eq!((ADMIN_LABEL, HELPER_LABEL), ("admin window (pretend)", "helper window (pretend)"));

        shared.set_front(Front::Admin);
        shared.set_secure(true);
        assert_eq!(shared.scene(Instant::now()).status, "Keyboard: admin window (pretend) | Secure (pretend)");
        shared.set_front(Front::Nothing);
        shared.set_secure(false);
        assert_eq!(shared.scene(Instant::now()).status, "Keyboard: nothing");

        // A new size is a new desktop: the pointer back in the middle, nothing lit.
        let (nx, ny) = at(10, 10);
        sink.button(Button::Middle, true, nx, ny).unwrap();
        shared.resize(1280, 720);
        let scene = shared.scene(Instant::now());
        assert_eq!((scene.w, scene.h, scene.pointer), (1280, 720, (640, 360)));
        assert!(scene.rings.is_empty());
    }
}
