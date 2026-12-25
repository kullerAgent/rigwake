//! The sink: input's last step, "do it", behind one interface. Everything before it is shared and
//! pure: the `inp` reader, the grant check, the caps, the gate.
//! Design: "The three sinks" in docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//! Three sinks will implement it, and a build holds only its own: the recorder below (the unit
//! tests only), the model (the development build, from build step 2) and the real sink (the
//! installed build, from build step 5). Places are on Windows' scale, 0 to 65,535 each way.

use super::target::{Found, Readable, Target};
use super::wire::{Button, Reason};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::desk::Desk;

/// The one interface every sink has. A call that acts returns Err(Reason::Failed) when Windows
/// took fewer events than were sent.
pub trait InputSink {
    /// May control start on a picture of `w` by `h` pixels? Err holds which of the self-check's
    /// three parts failed, 1 to 3, for the log.
    fn self_check(&mut self, w: u32, h: u32) -> Result<(), u8>;
    /// The PC's double-click time in ms, for the grant's `dbl`, when the sink can say. Only the
    /// real sink can: the recorder and the model have no desktop to ask. Asked after a
    /// self-check that passed. Read-only.
    fn double_click(&mut self) -> Option<u32>;
    /// What is at the target: the window at a place, or the one with the keyboard. Read-only.
    fn check(&mut self, target: Target) -> Found;
    /// The pointer to this place. Whether it arrived there: the aim check.
    fn move_to(&mut self, nx: u16, ny: u16) -> bool;
    /// One button, down or up, that holds its place too, as one call.
    fn button(&mut self, button: Button, down: bool, nx: u16, ny: u16) -> Result<(), Reason>;
    /// One wheel event that holds its place too, as one call. Above 0 is up and right.
    fn wheel(&mut self, dx: i16, dy: i16, nx: u16, ny: u16) -> Result<(), Reason>;
    /// One of the four modifiers, down or up.
    fn key(&mut self, code: u8, down: bool) -> Result<(), Reason>;
    /// A named key, down then up, `count` times, as one call.
    fn key_taps(&mut self, code: u8, count: u8) -> Result<(), Reason>;
    /// The key that makes this UTF-16 unit on the PC's layout, pressed and released. With
    /// `shift_held` Left Shift is down already, so none is added round the press. Err(NoKey) when
    /// the layout has no key for the unit, or its key needs Ctrl or Alt. With `win_held` Left Win
    /// is down: Err(Lock) when the unit's key is the one at L, whatever the layout types with it,
    /// and nothing is sent.
    fn char_key(&mut self, unit: u16, shift_held: bool, win_held: bool) -> Result<(), Reason>;
    /// Typed text, as UTF-16 units, as one call.
    fn text(&mut self, units: &[u16]) -> Result<(), Reason>;
    /// Every up as one call: the buttons by their bits, primary first, then the keys in the order
    /// given. Ups are never refused.
    fn release(&mut self, buttons: u8, keys: &[u8]);
    /// Whether a read of the keys' states can be believed now. Read-only.
    fn can_read(&mut self) -> Readable;
    /// Which of these buttons and keys Windows still reads as down. Read-only, and believed only
    /// when `can_read` said Yes.
    fn still_down(&mut self, buttons: u8, keys: &[u8]) -> (u8, Vec<u8>);
    /// The process ids of the parts the core started and holds open, given as each starts and
    /// ends: from now on a window of any of them is RigWake's own.
    fn set_parts(&mut self, parts: &[u32]);
    /// The input desktop changed to `to`: the calling thread moves to it, so what it sends goes
    /// there. Err holds Windows' number: the thread stays where it is. Asked only for a desktop the
    /// rules let it stand on (`desk::classify`), and for one it stands on already, which is no move.
    #[cfg(any(feature = "dev", feature = "inject"))]
    fn stand_on(&mut self, to: Desk) -> Result<(), u32>;
    /// Whether the PC is locked now, as the core reads it itself. None when Windows can't say.
    /// Read-only.
    fn locked(&mut self) -> Option<bool>;
}

/// One call to the recorder that acts.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    Move { nx: u16, ny: u16 },
    Button { button: Button, down: bool, nx: u16, ny: u16 },
    Wheel { dx: i16, dy: i16, nx: u16, ny: u16 },
    Key { code: u8, down: bool },
    Taps { code: u8, count: u8 },
    Char { unit: u16, shift_held: bool },
    Text(Vec<u16>),
    Release { buttons: u8, keys: Vec<u8> },
    /// The thread was asked to stand on this desktop, whether or not it could.
    #[cfg(any(feature = "dev", feature = "inject"))]
    Stand(Desk),
}

#[cfg(test)]
impl Call {
    /// Whether the call only lets go: a button up, a key up, or a release. A move to another desktop
    /// presses nothing, so it counts as one that may come after a stop.
    pub fn is_up(&self) -> bool {
        #[cfg(any(feature = "dev", feature = "inject"))]
        if matches!(self, Call::Stand(_)) {
            return true;
        }
        matches!(self, Call::Button { down: false, .. } | Call::Key { down: false, .. } | Call::Release { .. })
    }
}

/// A call, with what Windows holds after it, and whether a stop had been read before it.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recorded {
    pub call: Call,
    /// The buttons held after the call, as bits.
    pub buttons: u8,
    /// The keys held after the call, in the order they were pressed.
    pub keys: Vec<u8>,
    /// Whether the stop script had already answered with a raised mark.
    pub after_stop: bool,
    /// How many times the stop script had been read before the call: 0 with no script.
    pub reads: u64,
    /// Whether the call failed: it was sent, and Windows took fewer events than that.
    pub failed: bool,
}

/// A scripted reader of the `stopped` mark: 0 for the first `raise_at` reads, then `value`.
#[cfg(test)]
#[derive(Debug, Default)]
pub struct StopScript {
    reads: std::cell::Cell<u64>,
    raise_at: u64,
    value: u64,
    seen: std::cell::Cell<bool>,
}

#[cfg(test)]
impl StopScript {
    pub fn new(raise_at: u64, value: u64) -> std::rc::Rc<StopScript> {
        std::rc::Rc::new(StopScript { raise_at, value, ..StopScript::default() })
    }

    /// The mark as the gate reads it now.
    pub fn read(&self) -> u64 {
        let read = self.reads.get();
        self.reads.set(read.saturating_add(1));
        if read < self.raise_at {
            return 0;
        }
        self.seen.set(true);
        self.value
    }

    /// How many times it has been read.
    pub fn reads(&self) -> u64 {
        self.reads.get()
    }

    /// Whether it has answered with the raised value yet.
    pub fn seen(&self) -> bool {
        self.seen.get()
    }
}

/// The recorder: keeps every call that acts, with what is held after each. Its answers to the
/// checks and reads are scripted, so tests reach every refusal. Unit tests only.
#[cfg(test)]
#[derive(Debug)]
pub struct Recorder {
    /// Every call that acts, in order.
    pub calls: Vec<Recorded>,
    /// Every target checked, in order.
    pub looks: Vec<Target>,
    /// What `self_check` answers.
    pub self_check: Result<(), u8>,
    /// What `double_click` answers: none, unless a test scripts a time.
    pub double_click: Option<u32>,
    /// What `check` finds at any place.
    pub at: Found,
    /// What `check` finds at the keyboard.
    pub keyboard: Found,
    /// Whether a move arrives.
    pub arrives: bool,
    /// Whether every call that presses, taps, types or scrolls fails.
    pub failing: bool,
    /// Whether a tap fails part way: its first down goes, then the call fails.
    pub half_taps: bool,
    /// The units the layout has no key for.
    pub no_key: Vec<u16>,
    /// The units whose key is the one at L on the stand-in layout, as U+0434 is on a Cyrillic one.
    pub lock_units: Vec<u16>,
    /// What `can_read` answers.
    pub readable: Readable,
    /// Buttons and keys that read as down whatever was sent: the PC's own mouse or keyboard.
    pub held_at_pc: (u8, Vec<u8>),
    /// The stop script the gate reads, so each call knows whether it came after a stop.
    pub stop: Option<std::rc::Rc<StopScript>>,
    /// The parts' ids it was last given.
    pub parts: Vec<u32>,
    /// What a move to another desktop answers.
    pub stands: Result<(), u32>,
    /// What `locked` answers, and how often it was asked.
    pub locked: Option<bool>,
    pub lock_reads: u32,
    buttons: u8,
    keys: Vec<u8>,
}

#[cfg(test)]
impl Default for Recorder {
    fn default() -> Recorder {
        Recorder {
            calls: Vec::new(),
            looks: Vec::new(),
            self_check: Ok(()),
            double_click: None,
            at: Found::Normal,
            keyboard: Found::Normal,
            arrives: true,
            failing: false,
            half_taps: false,
            no_key: Vec::new(),
            lock_units: Vec::new(),
            readable: Readable::Yes,
            held_at_pc: (0, Vec::new()),
            stop: None,
            parts: Vec::new(),
            stands: Ok(()),
            locked: Some(false),
            lock_reads: 0,
            buttons: 0,
            keys: Vec::new(),
        }
    }
}

#[cfg(test)]
impl Recorder {
    /// The calls without what was held after them.
    pub fn acts(&self) -> Vec<Call> {
        self.calls.iter().map(|recorded| recorded.call.clone()).collect()
    }

    /// What Windows holds now: the buttons' bits, and the keys in the order pressed.
    pub fn held(&self) -> (u8, &[u8]) {
        (self.buttons, &self.keys)
    }

    /// Whether every call made after a stop was read only lets go.
    pub fn ups_only_after_stop(&self) -> bool {
        self.calls.iter().filter(|recorded| recorded.after_stop).all(|recorded| recorded.call.is_up())
    }

    /// Whether the mark was read before each call that presses, taps, types, scrolls or moves, and
    /// after the call of that kind before it: so none went without a read of its own. Ups need
    /// none. Only with a stop script, which counts the reads.
    pub fn a_read_before_each_act(&self) -> bool {
        let mut last = 0;
        self.calls.iter().filter(|recorded| !recorded.call.is_up()).all(|recorded| {
            let read = recorded.reads > last;
            last = recorded.reads;
            read
        })
    }

    /// The guard's check: nothing is held.
    pub fn assert_released(&self) {
        assert!(self.buttons == 0 && self.keys.is_empty(), "still held: buttons {:#04x}, {} keys", self.buttons, self.keys.len());
    }

    /// Keeps a call with what is held after it.
    fn keep(&mut self, call: Call) {
        let after_stop = self.stop.as_ref().is_some_and(|stop| stop.seen());
        let reads = self.stop.as_ref().map_or(0, |stop| stop.reads());
        self.calls.push(Recorded { call, buttons: self.buttons, keys: self.keys.clone(), after_stop, reads, failed: false });
    }

    /// Keeps a call that presses, taps, types or scrolls, and says whether it went through.
    fn act(&mut self, call: Call) -> Result<(), Reason> {
        self.keep(call);
        if self.failing {
            self.failed();
            return Err(Reason::Failed);
        }
        Ok(())
    }

    /// Marks the last call kept as failed.
    fn failed(&mut self) {
        if let Some(last) = self.calls.last_mut() {
            last.failed = true;
        }
    }

    fn let_go(&mut self, buttons: u8, keys: &[u8]) {
        self.buttons &= !buttons;
        self.keys.retain(|code| !keys.contains(code));
    }
}

#[cfg(test)]
impl InputSink for Recorder {
    fn self_check(&mut self, _w: u32, _h: u32) -> Result<(), u8> {
        self.self_check
    }

    fn double_click(&mut self) -> Option<u32> {
        self.double_click
    }

    fn check(&mut self, target: Target) -> Found {
        self.looks.push(target);
        match target {
            Target::At { .. } => self.at,
            Target::Keyboard => self.keyboard,
        }
    }

    fn move_to(&mut self, nx: u16, ny: u16) -> bool {
        self.keep(Call::Move { nx, ny });
        self.arrives
    }

    fn button(&mut self, button: Button, down: bool, nx: u16, ny: u16) -> Result<(), Reason> {
        if !down {
            self.let_go(button.bit(), &[]);
            self.keep(Call::Button { button, down, nx, ny });
            return Ok(());
        }
        if !self.failing {
            self.buttons |= button.bit();
        }
        self.act(Call::Button { button, down, nx, ny })
    }

    fn wheel(&mut self, dx: i16, dy: i16, nx: u16, ny: u16) -> Result<(), Reason> {
        self.act(Call::Wheel { dx, dy, nx, ny })
    }

    fn key(&mut self, code: u8, down: bool) -> Result<(), Reason> {
        if !down {
            self.let_go(0, &[code]);
            self.keep(Call::Key { code, down });
            return Ok(());
        }
        if !self.failing && !self.keys.contains(&code) {
            self.keys.push(code);
        }
        self.act(Call::Key { code, down })
    }

    fn key_taps(&mut self, code: u8, count: u8) -> Result<(), Reason> {
        if self.half_taps && !self.failing {
            if !self.keys.contains(&code) {
                self.keys.push(code);
            }
            self.keep(Call::Taps { code, count });
            self.failed();
            return Err(Reason::Failed);
        }
        // A tap ends with its up: a key held before it is held no longer.
        if !self.failing {
            self.let_go(0, &[code]);
        }
        self.act(Call::Taps { code, count })
    }

    fn char_key(&mut self, unit: u16, shift_held: bool, win_held: bool) -> Result<(), Reason> {
        if win_held && self.lock_units.contains(&unit) {
            return Err(Reason::Lock);
        }
        if self.no_key.contains(&unit) {
            return Err(Reason::NoKey);
        }
        self.act(Call::Char { unit, shift_held })
    }

    fn text(&mut self, units: &[u16]) -> Result<(), Reason> {
        self.act(Call::Text(units.to_vec()))
    }

    fn release(&mut self, buttons: u8, keys: &[u8]) {
        self.let_go(buttons, keys);
        self.keep(Call::Release { buttons, keys: keys.to_vec() });
    }

    fn can_read(&mut self) -> Readable {
        self.readable
    }

    fn still_down(&mut self, buttons: u8, keys: &[u8]) -> (u8, Vec<u8>) {
        let (pc_buttons, pc_keys) = &self.held_at_pc;
        let down_buttons = (self.buttons | pc_buttons) & buttons;
        let down_keys = keys.iter().copied().filter(|code| self.keys.contains(code) || pc_keys.contains(code)).collect();
        (down_buttons, down_keys)
    }

    fn set_parts(&mut self, parts: &[u32]) {
        self.parts = parts.to_vec();
    }

    #[cfg(any(feature = "dev", feature = "inject"))]
    fn stand_on(&mut self, to: Desk) -> Result<(), u32> {
        self.keep(Call::Stand(to));
        self.stands
    }

    fn locked(&mut self) -> Option<bool> {
        self.lock_reads += 1;
        self.locked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::keys::{LEFT_CTRL, LEFT_SHIFT};

    #[test]
    fn the_recorder_keeps_each_call_with_what_is_held_after_it() {
        let mut sink = Recorder::default();
        assert!(sink.move_to(100, 200));
        assert_eq!(sink.button(Button::Primary, true, 100, 200), Ok(()));
        assert_eq!(sink.key(LEFT_CTRL, true), Ok(()));
        assert_eq!(sink.key(LEFT_SHIFT, true), Ok(()));
        assert_eq!(sink.key_taps(0x1c, 2), Ok(()));
        assert_eq!(sink.char_key(0x76, true, false), Ok(()));
        assert_eq!(sink.text(&[0x6e, 0xe9]), Ok(()));
        assert_eq!(sink.wheel(0, 120, 100, 200), Ok(()));
        assert_eq!(sink.key(LEFT_CTRL, false), Ok(()));
        assert_eq!(sink.button(Button::Primary, false, 100, 200), Ok(()));
        sink.release(0, &[LEFT_SHIFT]);
        let held: Vec<(u8, Vec<u8>)> = sink.calls.iter().map(|recorded| (recorded.buttons, recorded.keys.clone())).collect();
        let both = vec![LEFT_CTRL, LEFT_SHIFT];
        assert_eq!(
            held,
            [
                (0, vec![]),
                (1, vec![]),
                (1, vec![LEFT_CTRL]),
                (1, both.clone()),
                (1, both.clone()),
                (1, both.clone()),
                (1, both.clone()),
                (1, both),
                (1, vec![LEFT_SHIFT]),
                (0, vec![LEFT_SHIFT]),
                (0, vec![]),
            ]
        );
        assert_eq!(sink.acts()[4], Call::Taps { code: 0x1c, count: 2 });
        assert_eq!(sink.acts()[10], Call::Release { buttons: 0, keys: vec![LEFT_SHIFT] });
        assert_eq!(sink.held(), (0, &[][..]));
        sink.assert_released();
    }

    #[test]
    fn a_release_lets_go_of_what_it_names_only() {
        let mut sink = Recorder::default();
        for button in Button::ALL {
            sink.button(button, true, 0, 0).unwrap();
        }
        sink.key(LEFT_CTRL, true).unwrap();
        sink.key(LEFT_SHIFT, true).unwrap();
        sink.release(Button::Secondary.bit(), &[LEFT_CTRL]);
        assert_eq!(sink.held(), (Button::Primary.bit() | Button::Middle.bit(), &[LEFT_SHIFT][..]));
        assert!(sink.calls.last().unwrap().call.is_up());
    }

    #[test]
    fn the_scripted_answers() {
        let mut sink = Recorder { at: Found::Admin, keyboard: Found::NoWindow, arrives: false, self_check: Err(2), ..Recorder::default() };
        assert_eq!(sink.check(Target::At { x: 1, y: 2 }), Found::Admin);
        assert_eq!(sink.check(Target::Keyboard), Found::NoWindow);
        assert_eq!(sink.looks, [Target::At { x: 1, y: 2 }, Target::Keyboard]);
        assert!(!sink.move_to(5, 5));
        assert_eq!(sink.self_check(1920, 1080), Err(2));
        // The recorder can't say the double-click time unless a test scripts one.
        assert_eq!(sink.double_click(), None);
        sink.double_click = Some(500);
        assert_eq!(sink.double_click(), Some(500));
        // A check and a self-check are reads: no call is kept for them.
        assert_eq!(sink.acts(), [Call::Move { nx: 5, ny: 5 }]);
    }

    #[test]
    fn a_failing_call_is_kept_and_holds_nothing() {
        let mut sink = Recorder { failing: true, ..Recorder::default() };
        assert_eq!(sink.button(Button::Primary, true, 0, 0), Err(Reason::Failed));
        assert_eq!(sink.key(LEFT_CTRL, true), Err(Reason::Failed));
        assert_eq!(sink.key_taps(0x01, 1), Err(Reason::Failed));
        assert_eq!(sink.char_key(0x61, false, false), Err(Reason::Failed));
        assert_eq!(sink.text(&[0x61]), Err(Reason::Failed));
        assert_eq!(sink.wheel(120, 0, 0, 0), Err(Reason::Failed));
        assert_eq!(sink.calls.len(), 6);
        assert!(sink.calls.iter().all(|recorded| recorded.failed));
        assert_eq!(sink.held(), (0, &[][..]));
        // Ups never fail.
        sink.release(0, &[]);
        assert!(!sink.calls[6].failed);
    }

    #[test]
    fn a_tap_lets_go_of_its_key_and_one_that_fails_part_way_leaves_it_down() {
        let mut sink = Recorder::default();
        sink.key(LEFT_CTRL, true).unwrap();
        assert_eq!(sink.key_taps(LEFT_CTRL, 1), Ok(()));
        assert_eq!(sink.held(), (0, &[][..]));
        let mut half = Recorder { half_taps: true, ..Recorder::default() };
        assert_eq!(half.key_taps(0x1c, 3), Err(Reason::Failed));
        assert_eq!(half.held(), (0, &[0x1c][..]));
        assert_eq!(half.acts(), [Call::Taps { code: 0x1c, count: 3 }]);
        assert!(half.calls[0].failed && !sink.calls[1].failed);
    }

    #[test]
    fn a_unit_with_no_key_sends_nothing() {
        let mut sink = Recorder { no_key: vec![0x20ac], ..Recorder::default() };
        assert_eq!(sink.char_key(0x20ac, false, false), Err(Reason::NoKey));
        assert_eq!(sink.char_key(0x61, false, false), Ok(()));
        assert_eq!(sink.acts(), [Call::Char { unit: 0x61, shift_held: false }]);
    }

    #[test]
    fn the_key_at_l_with_win_held_sends_nothing() {
        let mut sink = Recorder { lock_units: vec![0x0434], ..Recorder::default() };
        assert_eq!(sink.char_key(0x0434, false, true), Err(Reason::Lock));
        assert_eq!(sink.char_key(0x0434, false, false), Ok(()));
        assert_eq!(sink.char_key(0x0435, false, true), Ok(()));
        assert_eq!(sink.acts(), [Call::Char { unit: 0x0434, shift_held: false }, Call::Char { unit: 0x0435, shift_held: false }]);
    }

    #[test]
    fn still_down_is_what_it_holds_and_what_the_pc_holds_of_what_is_asked() {
        let mut sink = Recorder { held_at_pc: (Button::Middle.bit(), vec![LEFT_SHIFT]), ..Recorder::default() };
        sink.key(LEFT_CTRL, true).unwrap();
        sink.button(Button::Primary, true, 0, 0).unwrap();
        assert_eq!(sink.still_down(0x07, &[LEFT_CTRL, LEFT_SHIFT, 0x38]), (0x05, vec![LEFT_CTRL, LEFT_SHIFT]));
        assert_eq!(sink.still_down(Button::Secondary.bit(), &[0x38]), (0, vec![]));
        sink.release(0x07, &[LEFT_CTRL, LEFT_SHIFT]);
        assert_eq!(sink.still_down(0x07, &[LEFT_CTRL, LEFT_SHIFT]), (Button::Middle.bit(), vec![LEFT_SHIFT]));
        assert_eq!(sink.can_read(), Readable::Yes);
    }

    #[test]
    #[should_panic(expected = "still held")]
    fn the_guards_check_fails_when_something_is_held() {
        let mut sink = Recorder::default();
        sink.key(LEFT_CTRL, true).unwrap();
        sink.assert_released();
    }

    #[test]
    fn each_call_knows_whether_a_stop_came_before_it() {
        let stop = StopScript::new(2, 9);
        let mut sink = Recorder { stop: Some(stop.clone()), ..Recorder::default() };
        assert_eq!((stop.read(), stop.seen()), (0, false));
        sink.key(LEFT_CTRL, true).unwrap();
        assert_eq!(stop.read(), 0);
        sink.key_taps(0x01, 1).unwrap();
        assert_eq!((stop.read(), stop.seen(), stop.reads()), (9, true, 3));
        assert_eq!(stop.read(), 9);
        sink.key(LEFT_CTRL, false).unwrap();
        let after: Vec<bool> = sink.calls.iter().map(|recorded| recorded.after_stop).collect();
        assert_eq!(after, [false, false, true]);
        assert!(sink.ups_only_after_stop());
        sink.key_taps(0x01, 1).unwrap();
        assert!(!sink.ups_only_after_stop());
    }

    #[test]
    fn each_call_that_acts_needs_a_read_of_its_own() {
        let stop = StopScript::new(u64::MAX, 1);
        let mut sink = Recorder { stop: Some(stop.clone()), ..Recorder::default() };
        stop.read();
        sink.key(LEFT_CTRL, true).unwrap();
        stop.read();
        sink.move_to(1, 1);
        // An up needs no read.
        sink.key(LEFT_CTRL, false).unwrap();
        assert!(sink.a_read_before_each_act());
        let reads: Vec<u64> = sink.calls.iter().map(|recorded| recorded.reads).collect();
        assert_eq!(reads, [1, 2, 2]);
        // A second act with no read between.
        sink.key_taps(0x01, 1).unwrap();
        assert!(!sink.a_read_before_each_act());
        // With no read at all, the first act fails it too.
        let mut unread = Recorder { stop: Some(StopScript::new(u64::MAX, 1)), ..Recorder::default() };
        unread.move_to(1, 1);
        assert!(!unread.a_read_before_each_act());
    }

    #[test]
    fn ups_are_button_ups_key_ups_and_releases() {
        let ups = [
            Call::Button { button: Button::Middle, down: false, nx: 0, ny: 0 },
            Call::Key { code: LEFT_CTRL, down: false },
            Call::Release { buttons: 0, keys: vec![] },
        ];
        let not = [
            Call::Move { nx: 0, ny: 0 },
            Call::Button { button: Button::Middle, down: true, nx: 0, ny: 0 },
            Call::Wheel { dx: 1, dy: 0, nx: 0, ny: 0 },
            Call::Key { code: LEFT_CTRL, down: true },
            Call::Taps { code: 0x01, count: 1 },
            Call::Char { unit: 0x61, shift_held: false },
            Call::Text(vec![0x61]),
        ];
        assert!(ups.iter().all(Call::is_up));
        assert!(!not.iter().any(Call::is_up));
    }
}
