//! What the real sink sends, as plain data: the records of Windows' one input call, as numbers.
//! Design: "Injection in the helper" ("Mouse", "Keys", "Text", "Release all") and "DPI awareness
//! and the self-check" in docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//! The real sink (build step 5, the installed build only) may hold no test, so everything that
//! decides sits here, in every build, tested: one function for each call of the sink, which gives
//! the records of that one call. The real sink turns each record into the library's type and
//! hands the list to Windows; it decides nothing. This file makes no Windows call. Pure.

use super::keys::{self, LEFT_SHIFT};
use super::scale::pixel_cut;
use super::wire::{Button, Reason};

/// One record of Windows' input call, as plain numbers: a mouse record or a keyboard record. The
/// flags are this file's own numbers below. The real sink checks each against the library's
/// constant when it is compiled. A record can hold typed text, so it can't be printed outside the
/// tests.
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub enum Rec {
    /// `dx` and `dy` are a place on Windows' scale when the flags hold `MOUSE_ABSOLUTE`, else 0.
    /// `data` is the wheel's step, below 0 as Windows writes it, else 0.
    Mouse { dx: i32, dy: i32, data: u32, flags: u32 },
    /// `vk` is the virtual key, 0 when the key goes by its scan code or as text. `scan` is the
    /// scan code, or the UTF-16 unit when the flags hold `KEY_UNICODE`.
    Key { vk: u16, scan: u16, flags: u32 },
}

// The mouse record's flags, by Windows' numbers (its MOUSEEVENTF names).
/// The record moves the pointer.
pub const MOUSE_MOVE: u32 = 0x0001;
pub const MOUSE_LEFT_DOWN: u32 = 0x0002;
pub const MOUSE_LEFT_UP: u32 = 0x0004;
pub const MOUSE_RIGHT_DOWN: u32 = 0x0008;
pub const MOUSE_RIGHT_UP: u32 = 0x0010;
pub const MOUSE_MIDDLE_DOWN: u32 = 0x0020;
pub const MOUSE_MIDDLE_UP: u32 = 0x0040;
/// The wheel, up and down: `data` is the step, above 0 for up.
pub const MOUSE_WHEEL: u32 = 0x0800;
/// The wheel, across: `data` is the step, above 0 for right.
pub const MOUSE_HWHEEL: u32 = 0x1000;
/// The scale covers every monitor. Never sent: the place must stay on the primary monitor, the
/// captured one, even when a second one is plugged in. A test holds every mouse record to that.
pub const MOUSE_VIRTUAL_DESK: u32 = 0x4000;
/// `dx` and `dy` are a place on the scale 0 to 65,535 across the primary monitor.
pub const MOUSE_ABSOLUTE: u32 = 0x8000;

/// What holds a place: a move to it, on the primary monitor's scale.
const HOLD: u32 = MOUSE_MOVE | MOUSE_ABSOLUTE;

/// Whether the owner swapped the mouse buttons, from Windows' answer (its SM_SWAPBUTTON metric):
/// 0 when not.
pub fn swapped_of(metric: i32) -> bool {
    metric != 0
}

/// A button's two flags, down and up. Primary means "the click": with the buttons swapped that
/// is the right button, and secondary the left.
fn button_flags(button: Button, swapped: bool) -> (u32, u32) {
    match (button, swapped) {
        (Button::Primary, false) | (Button::Secondary, true) => (MOUSE_LEFT_DOWN, MOUSE_LEFT_UP),
        (Button::Secondary, false) | (Button::Primary, true) => (MOUSE_RIGHT_DOWN, MOUSE_RIGHT_UP),
        (Button::Middle, _) => (MOUSE_MIDDLE_DOWN, MOUSE_MIDDLE_UP),
    }
}

/// A mouse record at a place on Windows' scale.
fn at(nx: u16, ny: u16, data: u32, flags: u32) -> Rec {
    Rec::Mouse { dx: i32::from(nx), dy: i32::from(ny), data, flags: HOLD | flags }
}

/// A wheel step as Windows takes it: a signed number in an unsigned field.
fn step(by: i16) -> u32 {
    i32::from(by).cast_unsigned()
}

/// `move_to`: one record, the pointer to this place.
pub fn move_to(nx: u16, ny: u16) -> Vec<Rec> {
    vec![at(nx, ny, 0, 0)]
}

/// `button`: one record that holds the place and the button, down or up. The place and the click
/// are one record, so the PC's own mouse can't come between them.
pub fn button(button: Button, down: bool, nx: u16, ny: u16, swapped: bool) -> Vec<Rec> {
    let (is_down, is_up) = button_flags(button, swapped);
    vec![at(nx, ny, 0, if down { is_down } else { is_up })]
}

/// `wheel`: one call. Its first record holds the place and the step up or down. The step across
/// is a second record with no place of its own when both are set, and takes the first record's
/// place when it comes alone. A step of nothing is no record.
pub fn wheel(dx: i16, dy: i16, nx: u16, ny: u16) -> Vec<Rec> {
    match (dx, dy) {
        (0, 0) => Vec::new(),
        (0, dy) => vec![at(nx, ny, step(dy), MOUSE_WHEEL)],
        (dx, 0) => vec![at(nx, ny, step(dx), MOUSE_HWHEEL)],
        (dx, dy) => vec![at(nx, ny, step(dy), MOUSE_WHEEL), Rec::Mouse { dx: 0, dy: 0, data: step(dx), flags: MOUSE_HWHEEL }],
    }
}

// The keyboard record's flags, by Windows' numbers (its KEYEVENTF names).
/// The scan code is an extended key's.
pub const KEY_EXTENDED: u32 = 0x0001;
/// The key goes up. Without it, it goes down.
pub const KEY_UP: u32 = 0x0002;
/// `scan` is a UTF-16 unit, typed as text. The virtual key is 0.
pub const KEY_UNICODE: u32 = 0x0004;
/// The key is named by `scan`, its scan code. The virtual key is 0.
pub const KEY_SCANCODE: u32 = 0x0008;

/// A named key's record, down or up: by its scan code, with the extended flag for an extended
/// key. None for a code outside the key table.
fn named(code: u8, down: bool) -> Option<Rec> {
    let key = keys::by_code(code)?;
    let extended = if key.extended() { KEY_EXTENDED } else { 0 };
    let up = if down { 0 } else { KEY_UP };
    Some(Rec::Key { vk: 0, scan: u16::from(key.scan()), flags: KEY_SCANCODE | extended | up })
}

/// `key`: one record, a named key down or up. A code outside the key table is no record; the
/// reader has refused it long before.
pub fn key(code: u8, down: bool) -> Vec<Rec> {
    named(code, down).into_iter().collect()
}

/// `key_taps`: a named key down then up, `count` times, as one call.
pub fn key_taps(code: u8, count: u8) -> Vec<Rec> {
    let (Some(down), Some(up)) = (named(code, true), named(code, false)) else {
        return Vec::new();
    };
    (0..count).flat_map(|_| [down, up]).collect()
}

/// `text`: for each UTF-16 unit a down and an up that carry the unit itself, as one call, so
/// nothing can come between its characters. A character outside the basic plane is its two
/// units, one after the other.
pub fn text(units: &[u16]) -> Vec<Rec> {
    let typed = |unit: u16, up: u32| Rec::Key { vk: 0, scan: unit, flags: KEY_UNICODE | up };
    units.iter().flat_map(|&unit| [typed(unit, 0), typed(unit, KEY_UP)]).collect()
}

/// `release`: every up as one call. The buttons by their bits, primary, secondary, middle, at
/// the pointer's place with no move; then the keys in the order given. Bits past the three
/// buttons and codes outside the key table name nothing.
pub fn release(buttons: u8, keys: &[u8], swapped: bool) -> Vec<Rec> {
    let held = Button::ALL.into_iter().filter(|button| buttons & button.bit() != 0);
    let mut records: Vec<Rec> = held.map(|button| Rec::Mouse { dx: 0, dy: 0, data: 0, flags: button_flags(button, swapped).1 }).collect();
    records.extend(keys.iter().filter_map(|&code| named(code, false)));
    records
}

/// The PC's keyboard layout, as the two look-ups a character key needs. The real sink asks
/// Windows, for the layout of the window with the keyboard, and hands each answer back as it
/// comes. The tests answer from made-up tables.
pub trait Layout {
    /// The key that types this UTF-16 unit, as Windows answers: the virtual key in the low byte
    /// and the shift state in the high one, or -1 when no key types it.
    fn key_for(&mut self, unit: u16) -> i16;
    /// Where a virtual key sits, as Windows answers: its scan code, with 0xE0 in the byte above
    /// it for an extended key, or 0 when the layout has no such key.
    fn scan_of(&mut self, vk: u16) -> u32;
}

/// The shift state's bit for Shift. Any other bit refuses the key: Ctrl, Alt, or one this plan
/// doesn't know.
const STATE_SHIFT: u8 = 0x01;
/// The virtual key every layout calls L. The real sink checks it against the library's.
pub const VK_L: u16 = 0x4c;
/// The place L has on the keyboard: its scan code, not extended.
const SCAN_L: u16 = 0x26;

/// A letter a to z or A to Z, or a digit, is its own key: the capital letter or the digit itself
/// is the virtual key, with no look-up. So Ctrl+Z is Ctrl+Z on every layout, even one that types
/// no "z".
fn own_key(unit: u16) -> Option<u16> {
    let byte = u8::try_from(unit).ok()?;
    byte.is_ascii_alphanumeric().then(|| u16::from(byte.to_ascii_uppercase()))
}

/// `char_key`: the key that types this UTF-16 unit on the PC's layout, down then up, as one call,
/// with the virtual key and the scan code both set. Left Shift goes round the press when the key
/// needs it, unless `shift_held` says it is down already.
/// - Err(NoKey), and no record: no key types the unit, its key needs Ctrl or Alt, or the layout
///   gives the key no place this plan knows.
/// - Err(Lock), and no record: `win_held`, and the key is the one at L, by the name the layout
///   gives it or by its place, whatever character it types there.
pub fn char_plan(unit: u16, shift_held: bool, win_held: bool, layout: &mut impl Layout) -> Result<Vec<Rec>, Reason> {
    let (vk, state) = match own_key(unit) {
        Some(vk) => (vk, 0),
        None => {
            let answer = layout.key_for(unit);
            if answer == -1 {
                return Err(Reason::NoKey);
            }
            let [vk, state] = answer.to_le_bytes();
            (u16::from(vk), state)
        }
    };
    if vk == 0 {
        return Err(Reason::NoKey);
    }
    if win_held && vk == VK_L {
        return Err(Reason::Lock);
    }
    if state & !STATE_SHIFT != 0 {
        return Err(Reason::NoKey);
    }
    let place = layout.scan_of(vk);
    let extended = match place >> 8 {
        0 => 0,
        0xe0 => KEY_EXTENDED,
        _ => return Err(Reason::NoKey),
    };
    let scan = u16::from(place.to_le_bytes()[0]);
    if scan == 0 {
        return Err(Reason::NoKey);
    }
    if win_held && extended == 0 && scan == SCAN_L {
        return Err(Reason::Lock);
    }
    let add_shift = state & STATE_SHIFT != 0 && !shift_held;
    let mut records = Vec::with_capacity(4);
    if add_shift {
        records.extend(named(LEFT_SHIFT, true));
    }
    records.push(Rec::Key { vk, scan, flags: extended });
    records.push(Rec::Key { vk, scan, flags: extended | KEY_UP });
    if add_shift {
        records.extend(named(LEFT_SHIFT, false));
    }
    Ok(records)
}

/// Whether a call went through: Windows took every record of it, and there was one. No record is
/// nothing to send, and never counts as sent.
pub fn took_all(records: &[Rec], taken: u32) -> bool {
    !records.is_empty() && usize::try_from(taken) == Ok(records.len())
}

/// The three buttons' flags, down and up.
const BUTTON_FLAGS: [(u32, u32); 3] =
    [(MOUSE_LEFT_DOWN, MOUSE_LEFT_UP), (MOUSE_RIGHT_DOWN, MOUSE_RIGHT_UP), (MOUSE_MIDDLE_DOWN, MOUSE_MIDDLE_UP)];

/// The ups owed after a call of which Windows took only the first `taken` records: an up for
/// each key and button that went down among those, with no up taken after it. The newest press
/// comes first, as in a release all, and a button's up has no move. The real sink sends these
/// before it answers `failed`, so a character key, text or a tap that fails part way leaves
/// nothing held: the gate can't know which key a character used. Only ups come back. When
/// Windows took every record the call went through, and nothing is owed: what it pressed is
/// meant to be down.
pub fn ups_owed(records: &[Rec], taken: u32) -> Vec<Rec> {
    let taken = usize::try_from(taken).unwrap_or(usize::MAX);
    if taken >= records.len() {
        return Vec::new();
    }
    let mut owed: Vec<Rec> = Vec::new();
    for record in &records[..taken] {
        match *record {
            Rec::Key { vk, scan, flags } => {
                let up = Rec::Key { vk, scan, flags: flags | KEY_UP };
                owed.retain(|other| *other != up);
                if flags & KEY_UP == 0 {
                    owed.push(up);
                }
            }
            Rec::Mouse { flags, .. } => {
                for (is_down, is_up) in BUTTON_FLAGS {
                    let up = Rec::Mouse { dx: 0, dy: 0, data: 0, flags: is_up };
                    if flags & (is_down | is_up) != 0 {
                        owed.retain(|other| *other != up);
                    }
                    if flags & is_down != 0 {
                        owed.push(up);
                    }
                }
            }
        }
    }
    owed.reverse();
    owed
}

/// What the real sink reads for the self-check, each as Windows answers.
#[derive(Clone, Copy)]
pub struct SelfReads {
    /// The input thread's DPI awareness, by Windows' number.
    pub awareness: i32,
    /// The primary monitor's width and height as this thread sees them.
    pub screen: (i32, i32),
    /// The monitor at desktop pixel (0, 0). None when there is none there, or it couldn't be read.
    pub monitor: Option<Monitor>,
}

/// A monitor as Windows describes it: whether it is the primary one, and its rectangle on the
/// desktop, with right and bottom just outside.
#[derive(Clone, Copy)]
pub struct Monitor {
    pub primary: bool,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Windows' number for per-monitor awareness (its DPI_AWARENESS_PER_MONITOR_AWARE).
pub const PER_MONITOR: i32 = 2;

/// `self_check`: may control start on a picture of `w` by `h` pixels? All three must hold, and
/// Err names the first that doesn't, for the log:
/// 1. the input thread's awareness is per-monitor;
/// 2. the primary monitor's size as this thread sees it is the captured size;
/// 3. the captured output's corner is (0, 0).
///
/// Part 3 is read from the monitor at desktop pixel (0, 0): it must be the primary one, start
/// there and have the captured size. A picture with no size never passes.
pub fn self_check_of(reads: &SelfReads, w: u32, h: u32) -> Result<(), u8> {
    if reads.awareness != PER_MONITOR {
        return Err(1);
    }
    let size = (i64::from(w), i64::from(h));
    if w == 0 || h == 0 || (i64::from(reads.screen.0), i64::from(reads.screen.1)) != size {
        return Err(2);
    }
    let captured = |monitor: &Monitor| {
        monitor.primary && (monitor.left, monitor.top) == (0, 0) && (i64::from(monitor.right), i64::from(monitor.bottom)) == size
    };
    if !reads.monitor.as_ref().is_some_and(captured) {
        return Err(3);
    }
    Ok(())
}

/// The desktop pixel a place on Windows' scale was made from, on a monitor of `w` by `h` pixels:
/// `scale::absolute` turned back, which cutting off does exactly (the scale's own tests hold it
/// for every pixel). None while the monitor has no size.
pub fn aimed(nx: u16, ny: u16, w: u32, h: u32) -> Option<(u32, u32)> {
    (w != 0 && h != 0).then(|| (pixel_cut(nx, w), pixel_cut(ny, h)))
}

/// The aim check: whether the pointer, as Windows reads it back after a move, is on the aimed
/// pixel. A read that failed is a miss, and so is any place off the primary monitor.
pub fn arrived(read: Option<(i32, i32)>, nx: u16, ny: u16, w: u32, h: u32) -> bool {
    let (Some((x, y)), Some((aim_x, aim_y))) = (read, aimed(nx, ny, w, h)) else {
        return false;
    };
    (u32::try_from(x), u32::try_from(y)) == (Ok(aim_x), Ok(aim_y))
}

// The virtual keys Windows reads the mouse buttons' states by (its VK_LBUTTON, VK_RBUTTON and
// VK_MBUTTON): the buttons as they sit on the mouse, whatever the owner swapped. The real sink
// checks each against the library's.
pub const VK_LEFT_BUTTON: u16 = 0x01;
pub const VK_RIGHT_BUTTON: u16 = 0x02;
pub const VK_MIDDLE_BUTTON: u16 = 0x04;

/// The virtual key a button's state is read back by: that of the button its records press. So
/// with the buttons swapped, primary is read by the right one.
pub fn button_vk(button: Button, swapped: bool) -> u16 {
    match button_flags(button, swapped).0 {
        MOUSE_LEFT_DOWN => VK_LEFT_BUTTON,
        MOUSE_RIGHT_DOWN => VK_RIGHT_BUTTON,
        _ => VK_MIDDLE_BUTTON,
    }
}

/// `still_down`: which of these buttons and keys Windows still reads as down. `state` is
/// Windows' answer for one virtual key, as it comes: the key is down when the answer's top bit
/// is set. Each is read once, the buttons first, then the keys in the order given. Bits past the
/// three buttons and codes outside the key table are not read, and are not down. Read-only, and
/// believed only when `can_read` said yes.
pub fn still_down(buttons: u8, codes: &[u8], swapped: bool, mut state: impl FnMut(u16) -> i16) -> (u8, Vec<u8>) {
    let mut down_buttons = 0;
    for button in Button::ALL {
        if buttons & button.bit() != 0 && state(button_vk(button, swapped)) < 0 {
            down_buttons |= button.bit();
        }
    }
    let down_keys = codes.iter().copied().filter(|&code| keys::by_code(code).is_some_and(|key| state(key.vk) < 0)).collect();
    (down_buttons, down_keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::keys::{self, LEFT_ALT, LEFT_CTRL, LEFT_SHIFT, LEFT_WIN, LockKey};
    use crate::input::scale::absolute_place;

    /// A place on Windows' scale.
    const NX: u16 = 12_345;
    const NY: u16 = 54_321;
    /// What holds a place: the move, on the scale of the primary monitor.
    const HOLD: u32 = MOUSE_MOVE | MOUSE_ABSOLUTE;

    fn at(flags: u32) -> Rec {
        Rec::Mouse { dx: 12_345, dy: 54_321, data: 0, flags }
    }

    /// Every list of mouse records the functions here can make, for the rules that hold for all.
    fn mouse_lists() -> Vec<Vec<Rec>> {
        let mut lists = vec![move_to(NX, NY), move_to(0, 0), move_to(u16::MAX, u16::MAX)];
        for swapped in [false, true] {
            for button in Button::ALL {
                lists.push(self::button(button, true, NX, NY, swapped));
                lists.push(self::button(button, false, NX, NY, swapped));
            }
            lists.push(release(0x07, &[], swapped));
        }
        for (dx, dy) in [(0, 120), (0, -120), (40, 0), (-40, 0), (-7, 120), (i16::MAX, i16::MIN)] {
            lists.push(wheel(dx, dy, NX, NY));
        }
        lists
    }

    #[test]
    fn the_flags_are_windows_own_numbers() {
        // Microsoft's numbers for the mouse record's flags.
        assert_eq!(
            [MOUSE_MOVE, MOUSE_LEFT_DOWN, MOUSE_LEFT_UP, MOUSE_RIGHT_DOWN, MOUSE_RIGHT_UP, MOUSE_MIDDLE_DOWN, MOUSE_MIDDLE_UP],
            [0x0001, 0x0002, 0x0004, 0x0008, 0x0010, 0x0020, 0x0040]
        );
        assert_eq!([MOUSE_WHEEL, MOUSE_HWHEEL, MOUSE_VIRTUAL_DESK, MOUSE_ABSOLUTE], [0x0800, 0x1000, 0x4000, 0x8000]);
    }

    #[test]
    fn a_move_is_one_record_absolute_and_never_virtual_desk() {
        assert_eq!(move_to(NX, NY), [at(MOUSE_MOVE | MOUSE_ABSOLUTE)]);
        // The two ends of the scale.
        assert_eq!(move_to(0, 0), [Rec::Mouse { dx: 0, dy: 0, data: 0, flags: HOLD }]);
        assert_eq!(move_to(u16::MAX, u16::MAX), [Rec::Mouse { dx: 65_535, dy: 65_535, data: 0, flags: HOLD }]);
        // No mouse record of any call spreads the scale over every monitor: the place can't leave
        // the primary one, which is the captured one.
        for list in mouse_lists() {
            for record in list {
                let Rec::Mouse { flags, .. } = record else { panic!("a key record in a mouse call") };
                assert_eq!(flags & MOUSE_VIRTUAL_DESK, 0);
            }
        }
    }

    #[test]
    fn a_button_is_one_record_that_holds_its_place() {
        let rows = [
            (Button::Primary, MOUSE_LEFT_DOWN, MOUSE_LEFT_UP),
            (Button::Secondary, MOUSE_RIGHT_DOWN, MOUSE_RIGHT_UP),
            (Button::Middle, MOUSE_MIDDLE_DOWN, MOUSE_MIDDLE_UP),
        ];
        for (button, down, up) in rows {
            // The place and the button are one record, so nothing can come between them.
            assert_eq!(self::button(button, true, NX, NY, false), [at(HOLD | down)], "{button:?} down");
            assert_eq!(self::button(button, false, NX, NY, false), [at(HOLD | up)], "{button:?} up");
        }
    }

    #[test]
    fn swapped_buttons_swap_primary_and_secondary() {
        // Windows says 0 when the owner didn't swap the buttons, and another number when they did.
        assert!(!swapped_of(0));
        assert!(swapped_of(1) && swapped_of(-1));
        // Primary means "the click": with the buttons swapped that is the right button.
        assert_eq!(button(Button::Primary, true, NX, NY, true), [at(HOLD | MOUSE_RIGHT_DOWN)]);
        assert_eq!(button(Button::Primary, false, NX, NY, true), [at(HOLD | MOUSE_RIGHT_UP)]);
        assert_eq!(button(Button::Secondary, true, NX, NY, true), [at(HOLD | MOUSE_LEFT_DOWN)]);
        assert_eq!(button(Button::Secondary, false, NX, NY, true), [at(HOLD | MOUSE_LEFT_UP)]);
        // The middle button is the middle one either way.
        assert_eq!(button(Button::Middle, true, NX, NY, true), button(Button::Middle, true, NX, NY, false));
        assert_eq!(button(Button::Middle, false, NX, NY, true), button(Button::Middle, false, NX, NY, false));
    }

    #[test]
    fn a_wheel_step_is_one_call_whose_first_record_holds_the_place() {
        // Down: above 0 is up, so a step down is below 0, as Windows counts it.
        assert_eq!(wheel(0, -120, NX, NY), [Rec::Mouse { dx: 12_345, dy: 54_321, data: 0xffff_ff88, flags: HOLD | MOUSE_WHEEL }]);
        assert_eq!(wheel(0, 3, NX, NY), [Rec::Mouse { dx: 12_345, dy: 54_321, data: 3, flags: HOLD | MOUSE_WHEEL }]);
        // Across alone takes the first record's place.
        assert_eq!(wheel(40, 0, NX, NY), [Rec::Mouse { dx: 12_345, dy: 54_321, data: 40, flags: HOLD | MOUSE_HWHEEL }]);
        assert_eq!(wheel(-40, 0, NX, NY), [Rec::Mouse { dx: 12_345, dy: 54_321, data: 0xffff_ffd8, flags: HOLD | MOUSE_HWHEEL }]);
        // Both: across is a second record of the same call, with no place of its own.
        assert_eq!(
            wheel(-7, 120, NX, NY),
            [
                Rec::Mouse { dx: 12_345, dy: 54_321, data: 120, flags: HOLD | MOUSE_WHEEL },
                Rec::Mouse { dx: 0, dy: 0, data: 0xffff_fff9, flags: MOUSE_HWHEEL },
            ]
        );
        // A step of nothing is no record. The reader refuses one before it gets here.
        assert_eq!(wheel(0, 0, NX, NY), []);
        // A wheel step presses no button.
        let buttons = MOUSE_LEFT_DOWN | MOUSE_LEFT_UP | MOUSE_RIGHT_DOWN | MOUSE_RIGHT_UP | MOUSE_MIDDLE_DOWN | MOUSE_MIDDLE_UP;
        for (dx, dy) in [(0, 120), (40, 0), (-7, 120)] {
            for record in wheel(dx, dy, NX, NY) {
                assert!(matches!(record, Rec::Mouse { flags, .. } if flags & buttons == 0));
            }
        }
    }

    // ---- Keys and text ----

    const ENTER: u8 = 0x1c;
    const HOME: u8 = 0xc7;
    const DELETE: u8 = 0xd3;

    /// A named key's record: no virtual key, its scan code, and the flags.
    fn named(scan: u16, flags: u32) -> Rec {
        Rec::Key { vk: 0, scan, flags: KEY_SCANCODE | flags }
    }

    #[test]
    fn the_key_flags_are_windows_own_numbers() {
        // Microsoft's numbers for the keyboard record's flags.
        assert_eq!([KEY_EXTENDED, KEY_UP, KEY_UNICODE, KEY_SCANCODE], [0x0001, 0x0002, 0x0004, 0x0008]);
    }

    #[test]
    fn a_named_key_goes_by_scan_code_with_its_extended_flag() {
        // Three written out: a plain key, an extended one, and Left Win.
        assert_eq!(key(LEFT_CTRL, true), [Rec::Key { vk: 0, scan: 0x1d, flags: KEY_SCANCODE }]);
        assert_eq!(key(LEFT_CTRL, false), [Rec::Key { vk: 0, scan: 0x1d, flags: KEY_SCANCODE | KEY_UP }]);
        assert_eq!(key(HOME, true), [Rec::Key { vk: 0, scan: 0x47, flags: KEY_SCANCODE | KEY_EXTENDED }]);
        assert_eq!(key(LEFT_WIN, false), [Rec::Key { vk: 0, scan: 0x5b, flags: KEY_SCANCODE | KEY_EXTENDED | KEY_UP }]);
        // Every key of the table, by the table's own scan code and mark.
        for known in keys::KEYS {
            let extended = if known.extended() { KEY_EXTENDED } else { 0 };
            assert_eq!(key(known.code, true), [named(known.scan().into(), extended)], "{}", known.name);
            assert_eq!(key(known.code, false), [named(known.scan().into(), extended | KEY_UP)], "{}", known.name);
        }
        // A code outside the table is no record: the power key, a letter's scan code, nothing.
        for code in [0xde, 0x1e, 0x00, 0xff] {
            assert_eq!(key(code, true), [], "{code:#04x}");
            assert_eq!(key(code, false), [], "{code:#04x}");
        }
    }

    #[test]
    fn a_tap_of_count_is_count_downs_and_ups() {
        let (down, up) = (named(0x1c, 0), named(0x1c, KEY_UP));
        assert_eq!(key_taps(ENTER, 1), [down, up]);
        assert_eq!(key_taps(ENTER, 3), [down, up, down, up, down, up]);
        let (down, up) = (named(0x53, KEY_EXTENDED), named(0x53, KEY_EXTENDED | KEY_UP));
        assert_eq!(key_taps(DELETE, 2), [down, up, down, up]);
        // The most the wire allows, and the most the count can say.
        assert_eq!(key_taps(ENTER, 32).len(), 64);
        assert_eq!(key_taps(ENTER, u8::MAX).len(), 510);
        // No taps, or a code outside the table: no record.
        assert_eq!(key_taps(ENTER, 0), []);
        assert_eq!(key_taps(0xde, 2), []);
    }

    /// Unlock from the phone, rule 1: the lock picture's two keys are Left Ctrl and Space, each one
    /// down and one up by its scan code, and nothing else.
    #[test]
    fn lock_keys_are_one_down_and_one_up() {
        for (key, scan, word) in [(LockKey::Ctrl, 0x1d, "ctrl"), (LockKey::Space, 0x39, "space")] {
            assert_eq!(key_taps(key.code(), 1), [named(scan, 0), named(scan, KEY_UP)], "{key:?}");
            assert_eq!(key.word(), word);
        }
        assert_eq!(LockKey::Space.code(), keys::SPACE);
        assert_eq!(keys::by_code(keys::SPACE).map(|key| key.name), Some("Space"));
    }

    #[test]
    fn text_is_a_down_and_an_up_for_each_unit() {
        let unit = |unit: u16, flags: u32| Rec::Key { vk: 0, scan: unit, flags: KEY_UNICODE | flags };
        assert_eq!(text(&[0x6e, 0xe9]), [unit(0x6e, 0), unit(0x6e, KEY_UP), unit(0xe9, 0), unit(0xe9, KEY_UP)]);
        // A character outside the basic plane goes as its two units, one after the other.
        let emoji: Vec<u16> = "\u{1f600}".encode_utf16().collect();
        assert_eq!(emoji, [0xd83d, 0xde00]);
        assert_eq!(text(&emoji), [unit(0xd83d, 0), unit(0xd83d, KEY_UP), unit(0xde00, 0), unit(0xde00, KEY_UP)]);
        assert_eq!(text(&[]), []);
        // Text never goes by a virtual key or a scan code.
        for record in text(&[0x41, 0x0d, 0x20ac]) {
            assert!(matches!(record, Rec::Key { vk: 0, flags, .. } if flags & (KEY_SCANCODE | KEY_EXTENDED) == 0));
        }
    }

    #[test]
    fn release_is_the_buttons_then_the_keys_as_ups_with_no_move() {
        let up = |flags: u32| Rec::Mouse { dx: 0, dy: 0, data: 0, flags };
        // Primary, secondary, middle, then the keys in the order given: the gate gives the newest
        // press first.
        assert_eq!(
            release(0x07, &[LEFT_WIN, LEFT_SHIFT, LEFT_CTRL], false),
            [
                up(MOUSE_LEFT_UP),
                up(MOUSE_RIGHT_UP),
                up(MOUSE_MIDDLE_UP),
                named(0x5b, KEY_EXTENDED | KEY_UP),
                named(0x2a, KEY_UP),
                named(0x1d, KEY_UP),
            ]
        );
        // Only what is named.
        assert_eq!(release(Button::Middle.bit(), &[], false), [up(MOUSE_MIDDLE_UP)]);
        assert_eq!(release(Button::Secondary.bit(), &[LEFT_ALT], false), [up(MOUSE_RIGHT_UP), named(0x38, KEY_UP)]);
        assert_eq!(release(0, &[LEFT_SHIFT], false), [named(0x2a, KEY_UP)]);
        assert_eq!(release(0, &[], false), []);
        // Bits past the three buttons and codes outside the table name nothing.
        assert_eq!(release(0xf8, &[0xde, 0x1e], false), []);
        // Swapped buttons: primary is the right one, still first.
        assert_eq!(release(0x07, &[], true), [up(MOUSE_RIGHT_UP), up(MOUSE_LEFT_UP), up(MOUSE_MIDDLE_UP)]);
        // Ups only, at the pointer's place: no record moves, and none presses.
        let downs = MOUSE_LEFT_DOWN | MOUSE_RIGHT_DOWN | MOUSE_MIDDLE_DOWN;
        for swapped in [false, true] {
            for record in release(0x07, &keys::MODIFIERS, swapped) {
                match record {
                    Rec::Mouse { dx, dy, data, flags } => {
                        assert_eq!((dx, dy, data, flags & (MOUSE_MOVE | MOUSE_ABSOLUTE | downs)), (0, 0, 0, 0));
                    }
                    Rec::Key { flags, .. } => assert_eq!(flags & KEY_UP, KEY_UP),
                }
            }
        }
    }

    // ---- Character keys, from made-up layout answers ----

    /// A made-up layout: Windows' two answers, by unit and by virtual key, and what it was asked.
    #[derive(Default)]
    struct Table {
        keys: Vec<(u16, i16)>,
        scans: Vec<(u16, u32)>,
        asked_keys: Vec<u16>,
        asked_scans: Vec<u16>,
    }

    impl Layout for Table {
        fn key_for(&mut self, unit: u16) -> i16 {
            self.asked_keys.push(unit);
            self.keys.iter().find(|(known, _)| *known == unit).map_or(-1, |&(_, answer)| answer)
        }

        fn scan_of(&mut self, vk: u16) -> u32 {
            self.asked_scans.push(vk);
            self.scans.iter().find(|(known, _)| *known == vk).map_or(0, |&(_, scan)| scan)
        }
    }

    /// Windows' answer for a unit: the virtual key in the low byte, the shift state in the high one.
    fn answer(vk: u8, state: u8) -> i16 {
        i16::from_le_bytes([vk, state])
    }

    const SHIFT: u8 = 1;
    const CTRL: u8 = 2;
    const ALT: u8 = 4;
    /// The virtual key and the scan code of the key that types a minus on the US layout.
    const MINUS: (u8, u16) = (0xbd, 0x0c);
    const EURO: u16 = 0x20ac;

    /// The US layout's scan codes for the letters a to z.
    const US_LETTERS: [u32; 26] = [
        0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19, 0x10, 0x13, 0x1f, 0x14, 0x16,
        0x2f, 0x11, 0x2d, 0x15, 0x2c,
    ];

    /// The US layout, as far as these tests ask: the letters, the digits, and the minus key, which
    /// types an underscore with Shift.
    fn us() -> Table {
        let mut table = Table::default();
        for (vk, scan) in (0x41u16..).zip(US_LETTERS) {
            table.scans.push((vk, scan));
        }
        for (vk, scan) in (0x31u16..=0x39).zip(0x02u32..) {
            table.scans.push((vk, scan));
        }
        table.scans.push((0x30, 0x0b));
        table.scans.push((MINUS.0.into(), MINUS.1.into()));
        table.keys.push((u16::from(b'-'), answer(MINUS.0, 0)));
        table.keys.push((u16::from(b'_'), answer(MINUS.0, SHIFT)));
        table
    }

    /// A character key's two records: the virtual key and the scan code both set, down then up.
    fn pressed(vk: u16, scan: u16, extended: u32) -> [Rec; 2] {
        [Rec::Key { vk, scan, flags: extended }, Rec::Key { vk, scan, flags: extended | KEY_UP }]
    }

    #[test]
    fn a_letter_or_a_digit_is_its_own_key_with_no_lookup() {
        for unit in (b'a'..=b'z').chain(b'A'..=b'Z').chain(b'0'..=b'9') {
            let mut layout = us();
            let vk = u16::from(unit.to_ascii_uppercase());
            let scan = layout.scans.iter().find(|(known, _)| *known == vk).map(|&(_, scan)| u16::try_from(scan).unwrap()).unwrap();
            // The capital letter or the digit itself, with no Shift added, even for a capital.
            assert_eq!(char_plan(unit.into(), false, false, &mut layout), Ok(pressed(vk, scan, 0).to_vec()), "{unit:#04x}");
            // The layout is asked where the key is, never which key types the character.
            assert_eq!((layout.asked_keys, layout.asked_scans), (vec![], vec![vk]), "{unit:#04x}");
        }
        assert_eq!(char_plan(b'z'.into(), false, false, &mut us()), Ok(pressed(0x5a, 0x2c, 0).to_vec()));
        // Where Z and Y swap, Ctrl+Z is still the key that layout calls Z, at its place there.
        let mut swapped = us();
        swapped.scans.retain(|(vk, _)| ![0x59, 0x5a].contains(vk));
        swapped.scans.extend([(0x59, 0x2c), (0x5a, 0x15)]);
        assert_eq!(char_plan(b'z'.into(), false, false, &mut swapped), Ok(pressed(0x5a, 0x15, 0).to_vec()));
        // A layout that types no "z" at all still has the key: it is never asked for the character.
        let mut no_z = us();
        assert_eq!(no_z.key_for(b'z'.into()), -1);
        no_z.asked_keys.clear();
        assert_eq!(char_plan(b'z'.into(), true, false, &mut no_z), Ok(pressed(0x5a, 0x2c, 0).to_vec()));
        assert!(no_z.asked_keys.is_empty());
        // Any other letter or digit is looked up: an accented letter, a full-width digit.
        for unit in [0x00e9, 0xff11] {
            let mut layout = us();
            layout.keys.push((unit, answer(0x32, 0)));
            assert_eq!(char_plan(unit, false, false, &mut layout), Ok(pressed(0x32, 0x03, 0).to_vec()), "{unit:#06x}");
            assert_eq!(layout.asked_keys, [unit]);
        }
    }

    #[test]
    fn a_key_that_is_missing_or_needs_ctrl_or_alt_is_nokey() {
        // No key types it: Windows says -1. The layout is asked nothing more.
        let mut layout = us();
        assert_eq!(char_plan(EURO, false, false, &mut layout), Err(Reason::NoKey));
        assert_eq!((layout.asked_keys, layout.asked_scans), (vec![EURO], vec![]));
        // Its key needs Ctrl or Alt (AltGr is both), or a state this plan doesn't know.
        for state in [CTRL, ALT, CTRL | ALT, SHIFT | CTRL, SHIFT | ALT, SHIFT | CTRL | ALT, 8, 16, 32, 0x40, 0x80, 0xfe] {
            for shift_held in [false, true] {
                let mut layout = us();
                layout.keys.push((EURO, answer(0x35, state)));
                assert_eq!(char_plan(EURO, shift_held, false, &mut layout), Err(Reason::NoKey), "state {state:#04x}");
                assert!(layout.asked_scans.is_empty(), "state {state:#04x}");
            }
        }
        // An answer with no virtual key in it.
        for state in [0, SHIFT] {
            let mut layout = us();
            layout.keys.push((EURO, answer(0, state)));
            assert_eq!(char_plan(EURO, false, false, &mut layout), Err(Reason::NoKey));
        }
        // A key with no place on the layout, or a place this plan doesn't know: no scan code, one
        // past a byte, or a mark that isn't the extended one. A letter's key too.
        for scan in [0, 0x100, 0x0126, 0xe000, 0xe100, 0xe11d, 0x1_0026, 0xe0_0026, u32::MAX] {
            let mut layout = us();
            layout.keys.push((EURO, answer(0xdf, 0)));
            layout.scans.retain(|(vk, _)| *vk != 0x51);
            layout.scans.extend([(0xdf, scan), (0x51, scan)]);
            assert_eq!(char_plan(EURO, false, false, &mut layout), Err(Reason::NoKey), "scan {scan:#x}");
            assert_eq!(char_plan(b'q'.into(), false, false, &mut layout), Err(Reason::NoKey), "scan {scan:#x}");
        }
    }

    #[test]
    fn shift_is_added_round_the_press_unless_held() {
        let (shift_down, shift_up) = (named(0x2a, 0), named(0x2a, KEY_UP));
        let [down, up] = pressed(MINUS.0.into(), MINUS.1, 0);
        // An underscore is the minus key with Shift: Left Shift goes round the press, by its scan code.
        assert_eq!(char_plan(b'_'.into(), false, false, &mut us()), Ok(vec![shift_down, down, up, shift_up]));
        // Held already: none is added, so none is let go of either.
        assert_eq!(char_plan(b'_'.into(), true, false, &mut us()), Ok(vec![down, up]));
        // A key that needs none gets none, with Shift held or not.
        assert_eq!(char_plan(b'-'.into(), false, false, &mut us()), Ok(vec![down, up]));
        assert_eq!(char_plan(b'-'.into(), true, false, &mut us()), Ok(vec![down, up]));
        // The key itself goes by its virtual key with its scan code beside it, never by the scan code alone.
        for record in [down, up] {
            assert!(matches!(record, Rec::Key { vk: 0xbd, scan: 0x0c, flags } if flags & (KEY_SCANCODE | KEY_UNICODE) == 0));
        }
        // An extended key's place: the mark becomes the flag, and the scan code is its low byte.
        let mut layout = us();
        layout.keys.push((0x00f7, answer(0x6f, 0)));
        layout.scans.push((0x6f, 0xe035));
        assert_eq!(char_plan(0x00f7, false, false, &mut layout), Ok(pressed(0x6f, 0x35, KEY_EXTENDED).to_vec()));
    }

    #[test]
    fn with_win_held_the_key_at_l_is_lock_and_nothing_is_sent() {
        // l and L: the key is L itself, and the layout isn't even asked.
        for unit in [b'l', b'L'] {
            let mut layout = us();
            assert_eq!(char_plan(unit.into(), false, true, &mut layout), Err(Reason::Lock));
            assert_eq!((layout.asked_keys, layout.asked_scans), (vec![], vec![]));
            // Without Win it is a key like any other.
            assert_eq!(char_plan(unit.into(), false, false, &mut us()), Ok(pressed(0x4c, 0x26, 0).to_vec()));
        }
        // A character whose key the layout calls L, as U+0434 on a Cyrillic one, with Shift or not,
        // and even when the key would be refused for needing Ctrl and Alt.
        for state in [0, SHIFT, CTRL | ALT] {
            let mut layout = us();
            layout.keys.push((0x0434, answer(0x4c, state)));
            assert_eq!(char_plan(0x0434, false, true, &mut layout), Err(Reason::Lock), "state {state}");
            assert!(layout.asked_scans.is_empty(), "state {state}");
        }
        // A key at L's place under another name: a looked-up one, and a letter's.
        let mut layout = us();
        layout.keys.push((0x00f8, answer(0xc0, 0)));
        layout.scans.retain(|(vk, _)| *vk != 0x58);
        layout.scans.extend([(0xc0, 0x26), (0x58, 0x26)]);
        assert_eq!(char_plan(0x00f8, false, true, &mut layout), Err(Reason::Lock));
        assert_eq!(char_plan(b'x'.into(), false, true, &mut layout), Err(Reason::Lock));
        // Without Win both go.
        assert_eq!(char_plan(0x00f8, false, false, &mut layout), Ok(pressed(0xc0, 0x26, 0).to_vec()));
        assert_eq!(char_plan(b'x'.into(), false, false, &mut layout), Ok(pressed(0x58, 0x26, 0).to_vec()));
        // With Win held any other key goes: Win+E, Win with the minus key.
        assert_eq!(char_plan(b'e'.into(), false, true, &mut us()), Ok(pressed(0x45, 0x12, 0).to_vec()));
        assert_eq!(char_plan(b'-'.into(), false, true, &mut us()), Ok(pressed(MINUS.0.into(), MINUS.1, 0).to_vec()));
        // An extended key with L's number is another place.
        let mut layout = us();
        layout.keys.push((0x00f7, answer(0x6f, 0)));
        layout.scans.push((0x6f, 0xe026));
        assert_eq!(char_plan(0x00f7, false, true, &mut layout), Ok(pressed(0x6f, 0x26, KEY_EXTENDED).to_vec()));
    }

    // ---- A call Windows took only part of ----

    #[test]
    fn what_a_failed_call_pressed_gets_its_ups() {
        let (shift_down, shift_up) = (named(0x2a, 0), named(0x2a, KEY_UP));
        let [down, up] = pressed(MINUS.0.into(), MINUS.1, 0);
        // A character key with Shift round it: Shift, the key, the key up, Shift up.
        let plan = char_plan(b'_'.into(), false, false, &mut us()).unwrap();
        assert_eq!(plan, [shift_down, down, up, shift_up]);
        assert_eq!(ups_owed(&plan, 0), []);
        assert_eq!(ups_owed(&plan, 1), [shift_up]);
        // The newest press goes up first, as in a release all.
        assert_eq!(ups_owed(&plan, 2), [up, shift_up]);
        assert_eq!(ups_owed(&plan, 3), [shift_up]);
        // All taken: nothing is owed. More than all is taken as all.
        assert_eq!(ups_owed(&plan, 4), []);
        assert_eq!(ups_owed(&plan, 5), []);
        assert_eq!(ups_owed(&plan, u32::MAX), []);

        // Text: a unit that went down without its up.
        let typed = text(&[0x61, 0x62]);
        let up_of = |unit: u16| Rec::Key { vk: 0, scan: unit, flags: KEY_UNICODE | KEY_UP };
        assert_eq!(ups_owed(&typed, 1), [up_of(0x61)]);
        assert_eq!(ups_owed(&typed, 2), []);
        assert_eq!(ups_owed(&typed, 3), [up_of(0x62)]);
        // The same unit twice is one key: owed once.
        assert_eq!(ups_owed(&text(&[0x61, 0x61]), 3), [up_of(0x61)]);

        // Taps: a down taken without its up.
        let taps = key_taps(DELETE, 2);
        let delete_up = named(0x53, KEY_EXTENDED | KEY_UP);
        assert_eq!(ups_owed(&taps, 1), [delete_up]);
        assert_eq!(ups_owed(&taps, 2), []);
        assert_eq!(ups_owed(&taps, 3), [delete_up]);

        // A call of one record was taken or not: nothing is half done.
        for one in [key(LEFT_CTRL, true), button(Button::Primary, true, NX, NY, false), move_to(NX, NY), wheel(0, 120, NX, NY)] {
            assert_eq!(ups_owed(&one, 0), []);
            assert_eq!(ups_owed(&one, 1), []);
        }
        // Ups owe nothing, however many were taken: the gate reads a release back itself.
        let ups = release(0x07, &[LEFT_WIN, LEFT_CTRL], false);
        for taken in 0..=5 {
            assert_eq!(ups_owed(&ups, taken), [], "{taken} taken");
        }
        // The wheel's two records press nothing.
        assert_eq!(ups_owed(&wheel(-7, 120, NX, NY), 1), []);

        // A button that went down without its up is owed with no move, whichever button it is.
        let rows = [(MOUSE_LEFT_DOWN, MOUSE_LEFT_UP), (MOUSE_RIGHT_DOWN, MOUSE_RIGHT_UP), (MOUSE_MIDDLE_DOWN, MOUSE_MIDDLE_UP)];
        for (is_down, is_up) in rows {
            let click = [at(HOLD | is_down), at(HOLD | is_up)];
            assert_eq!(ups_owed(&click, 1), [Rec::Mouse { dx: 0, dy: 0, data: 0, flags: is_up }]);
            assert_eq!(ups_owed(&click, 2), []);
        }
        // Only ups come back, in every case above.
        for taken in 0..=4 {
            for record in ups_owed(&plan, taken) {
                assert!(matches!(record, Rec::Key { flags, .. } if flags & KEY_UP != 0));
            }
        }
    }

    #[test]
    fn a_call_went_through_only_when_windows_took_every_record() {
        let plan = char_plan(b'_'.into(), false, false, &mut us()).unwrap();
        assert!(took_all(&plan, 4));
        for taken in [0, 1, 2, 3, 5, u32::MAX] {
            assert!(!took_all(&plan, taken), "{taken} of 4");
        }
        // No record is nothing to send: it never counts as sent.
        assert!(!took_all(&[], 0));
        assert!(!took_all(&[], 1));
    }

    // ---- The self-check and the aim check, from made-up reads ----

    const W: u32 = 1920;
    const H: u32 = 1080;

    /// The monitor at (0, 0) of a PC whose primary monitor is the captured one.
    const CAPTURED: Monitor = Monitor { primary: true, left: 0, top: 0, right: 1920, bottom: 1080 };

    /// Reads that pass on a picture of `W` by `H`.
    fn good() -> SelfReads {
        SelfReads { awareness: PER_MONITOR, screen: (1920, 1080), monitor: Some(CAPTURED) }
    }

    #[test]
    fn the_self_check_names_the_part_that_failed() {
        // Windows' number for per-monitor awareness.
        assert_eq!(PER_MONITOR, 2);
        assert_eq!(self_check_of(&good(), W, H), Ok(()));
        // Part 1: the thread's awareness isn't per-monitor: invalid, unaware, system, or unknown.
        for awareness in [-1, 0, 1, 3, i32::MAX] {
            assert_eq!(self_check_of(&SelfReads { awareness, ..good() }, W, H), Err(1), "awareness {awareness}");
        }
        // Part 2: the primary monitor, as this thread sees it, isn't the captured size.
        for screen in [(1280, 720), (1920, 1200), (1921, 1080), (1080, 1920), (0, 0), (-1920, -1080), (2400, 1350)] {
            assert_eq!(self_check_of(&SelfReads { screen, ..good() }, W, H), Err(2), "screen {screen:?}");
        }
        assert_eq!(self_check_of(&good(), 1280, 720), Err(2));
        // A picture with no size never passes, whatever Windows says.
        let empty = SelfReads { screen: (0, 0), monitor: Some(Monitor { right: 0, bottom: 0, ..CAPTURED }), ..good() };
        assert_eq!(self_check_of(&empty, 0, 0), Err(2));
        assert_eq!(self_check_of(&SelfReads { screen: (0, 1080), ..good() }, 0, H), Err(2));
        // Part 3: the captured output's corner isn't (0, 0): no monitor there, or one that
        // couldn't be read; not the primary one; one that starts elsewhere; one of another size.
        let others = [
            None,
            Some(Monitor { primary: false, ..CAPTURED }),
            Some(Monitor { left: -1920, right: 0, ..CAPTURED }),
            Some(Monitor { left: 1, right: 1921, ..CAPTURED }),
            Some(Monitor { top: -1080, bottom: 0, ..CAPTURED }),
            Some(Monitor { top: 1, bottom: 1081, ..CAPTURED }),
            Some(Monitor { right: 2560, ..CAPTURED }),
            Some(Monitor { bottom: 1200, ..CAPTURED }),
            Some(Monitor { right: -1920, bottom: -1080, ..CAPTURED }),
        ];
        for (row, monitor) in others.into_iter().enumerate() {
            assert_eq!(self_check_of(&SelfReads { monitor, ..good() }, W, H), Err(3), "row {row}");
        }
        // The first part that fails is the one named.
        assert_eq!(self_check_of(&SelfReads { awareness: 1, screen: (1, 1), monitor: None }, W, H), Err(1));
        assert_eq!(self_check_of(&SelfReads { screen: (1, 1), monitor: None, ..good() }, W, H), Err(2));
    }

    #[test]
    fn the_pointer_arrived_only_on_the_aimed_pixel() {
        for (w, h) in [(1920, 1080), (1366, 768), (3840, 2160), (640, 480), (7680, 4320), (1080, 1920)] {
            for (x, y) in [(0, 0), (w - 1, h - 1), (0, h - 1), (w - 1, 0), (w / 2, h / 2), (w / 3, h * 2 / 3), (1, 1)] {
                let (nx, ny) = absolute_place(x, y, w, h).unwrap();
                // The place on the scale names the pixel it was made from.
                assert_eq!(aimed(nx, ny, w, h), Some((x, y)), "{x}, {y} of {w} x {h}");
                let (px, py) = (i32::try_from(x).unwrap(), i32::try_from(y).unwrap());
                assert!(arrived(Some((px, py)), nx, ny, w, h), "{x}, {y} of {w} x {h}");
                // One pixel off, any way, is a miss: better no click than a click somewhere else.
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, -1)] {
                    assert!(!arrived(Some((px + dx, py + dy)), nx, ny, w, h), "{x}, {y} of {w} x {h}, off by {dx}, {dy}");
                }
                // A read that failed is a miss.
                assert!(!arrived(None, nx, ny, w, h));
            }
        }
        // Every pixel of a side comes back from its place on the scale.
        for x in 0..1366 {
            let (nx, ny) = absolute_place(x, 0, 1366, 768).unwrap();
            assert_eq!(aimed(nx, ny, 1366, 768), Some((x, 0)));
        }
        // A pointer on another monitor, left of or above the primary one, never arrived.
        assert!(!arrived(Some((-1, 0)), 0, 0, W, H));
        assert!(!arrived(Some((0, -1)), 0, 0, W, H));
        assert!(!arrived(Some((i32::MIN, i32::MIN)), 0, 0, W, H));
        // Before any picture has a size nothing is aimed, and nothing arrives.
        for (w, h) in [(0, 0), (0, H), (W, 0)] {
            assert_eq!(aimed(0, 0, w, h), None);
            assert!(!arrived(Some((0, 0)), 0, 0, w, h));
        }
    }

    // ---- The read-back, from made-up states ----

    #[test]
    fn each_key_and_button_has_the_key_its_state_is_read_by() {
        // The 32 keys by the page's names, each with Windows' virtual key, written out.
        let table: [(&str, u16); 32] = [
            ("Escape", 0x1b),
            ("Backspace", 0x08),
            ("Tab", 0x09),
            ("Enter", 0x0d),
            ("ControlLeft", 0xa2),
            ("ShiftLeft", 0xa0),
            ("AltLeft", 0xa4),
            ("Space", 0x20),
            ("F1", 0x70),
            ("F2", 0x71),
            ("F3", 0x72),
            ("F4", 0x73),
            ("F5", 0x74),
            ("F6", 0x75),
            ("F7", 0x76),
            ("F8", 0x77),
            ("F9", 0x78),
            ("F10", 0x79),
            ("F11", 0x7a),
            ("F12", 0x7b),
            ("Home", 0x24),
            ("ArrowUp", 0x26),
            ("PageUp", 0x21),
            ("ArrowLeft", 0x25),
            ("ArrowRight", 0x27),
            ("End", 0x23),
            ("ArrowDown", 0x28),
            ("PageDown", 0x22),
            ("Insert", 0x2d),
            ("Delete", 0x2e),
            ("MetaLeft", 0x5b),
            ("ContextMenu", 0x5d),
        ];
        for ((name, vk), known) in table.into_iter().zip(keys::KEYS) {
            assert_eq!((known.name, known.vk), (name, vk));
        }
        // No two keys are read by one virtual key, and none by a mouse button's.
        for known in keys::KEYS {
            assert_eq!(keys::KEYS.iter().filter(|other| other.vk == known.vk).count(), 1, "{}", known.name);
            assert!(known.vk > 0x04, "{}", known.name);
        }
        // Windows reads the buttons as they sit on the mouse: left 1, right 2, middle 4. So a
        // button is read by the one its records press, and with the buttons swapped that is the
        // right one for primary.
        let read_by = |swapped| Button::ALL.map(|button| button_vk(button, swapped));
        assert_eq!(read_by(false), [0x01, 0x02, 0x04]);
        assert_eq!(read_by(true), [0x02, 0x01, 0x04]);
        for swapped in [false, true] {
            assert_eq!(button(Button::Primary, true, NX, NY, swapped) == [at(HOLD | MOUSE_RIGHT_DOWN)], button_vk(Button::Primary, swapped) == 0x02);
        }

        // At the PC the right button, Left Ctrl and Left Win read as down. A key is down when
        // the top bit of Windows' answer is set; the low bit alone says only that it was pressed
        // since the last read.
        let held = [0x02, 0xa2, 0x5b];
        let mut asked = Vec::new();
        let state = |vk: u16| {
            asked.push(vk);
            if held.contains(&vk) { i16::MIN } else { 1 }
        };
        let down = still_down(0x07, &[LEFT_WIN, LEFT_SHIFT, LEFT_CTRL], false, state);
        assert_eq!(down, (Button::Secondary.bit(), vec![LEFT_WIN, LEFT_CTRL]));
        // Each is read once, by its own key: the buttons, then the keys in the order given.
        assert_eq!(asked, [0x01, 0x02, 0x04, 0x5b, 0xa0, 0xa2]);
        // With the buttons swapped the right button is primary.
        let state = |vk: u16| if held.contains(&vk) { -1 } else { 0 };
        assert_eq!(still_down(0x07, &[], true, state), (Button::Primary.bit(), vec![]));
        // Only what is asked is read.
        let mut asked = Vec::new();
        let state = |vk: u16| {
            asked.push(vk);
            i16::MIN
        };
        assert_eq!(still_down(Button::Middle.bit(), &[LEFT_ALT], false, state), (Button::Middle.bit(), vec![LEFT_ALT]));
        assert_eq!(asked, [0x04, 0xa4]);
        // Bits past the three buttons and codes outside the table are not read, and are not down.
        let mut asked: Vec<u16> = Vec::new();
        let state = |vk: u16| {
            asked.push(vk);
            i16::MIN
        };
        assert_eq!(still_down(0xf8, &[0xde, 0x1e], false, state), (0, vec![]));
        assert!(asked.is_empty());
        // Any answer below the top bit is up.
        for answer in [0, 1, 0x7fff] {
            assert_eq!(still_down(0x07, &keys::MODIFIERS, false, |_| answer), (0, vec![]), "{answer:#x}");
        }
    }
}
