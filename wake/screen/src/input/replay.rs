//! The replay harness and the fuzz: what a finger and a keyboard did, played through a test-only
//! phone that keeps the page's sending rules, over a network that loses, reorders, repeats and
//! delays, into the real gate with the recorder behind it. Half the seeds also give the PC side
//! troubles for a while: admin windows, another desktop, the helper's own window, no window, a
//! read of the keys that can't count, moves that miss and calls that fail.
//! Design: "Fuzzed replays" under "Testing" in
//! docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md, and "The page's sender".
//! Unit tests only: the module is built for the test program and nothing else. No thread, no
//! socket, no clock: time is a number the harness moves, in microseconds. The random numbers come
//! from a small generator of our own, from a fixed seed, so a failure names its seed and runs again
//! exactly.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

use super::gate::{Can, Counters, Discard, Ending, Gate, Outcome, Trigger, SILENCE};
use super::keys::{BACKSPACE, LEFT_ALT, LEFT_CTRL, LEFT_SHIFT, LEFT_WIN};
use super::scale::absolute_place;
use super::sink::{Call, Recorded, Recorder, StopScript};
use super::target::{Found, Reach, Readable};
use super::wire::{
    write_packet, Answer, Button, Event, KeyAction, Packet, Reason, EVENTS_MOST, HELD_MOST, PACKET_MOST, REFUSALS_MOST,
    TAPS_MOST, TEXT_MOST, WHEEL_MOST,
};

/// The key table's Escape, Tab, Enter and Arrow Down.
const ESCAPE: u8 = 0x01;
const TAB: u8 = 0x0f;
const ENTER: u8 = 0x1c;
const ARROW_DOWN: u8 = 0xd0;

/// The phone's room for new input: events and bytes unconfirmed, with the new one.
const ROOM_EVENTS: usize = 48;
const ROOM_BYTES: usize = 900;
/// The sender's times, in microseconds.
const RESEND: u64 = 33_000;
const HEARTBEAT: u64 = 100_000;
const FRAME: u64 = 16_000;
const MOVE_GAP: u64 = 8_000;
const UNANSWERED: u64 = 1_000_000;
const UNANSWERED_EVERY: u64 = 100_000;
const WHEEL_EVERY: u64 = 10_000;
/// Text: 100 UTF-16 units in any 100 ms.
const TEXT_EVERY: u64 = 100_000;
const TEXT_UNITS: u32 = 100;
/// Backspaces: 40 taps in any second.
const BACK_EVERY: u64 = 1_000_000;
const BACK_MOST: u32 = 40;

/// The fuzz's random numbers: splitmix64 spreads the seed, then xorshift64* runs. Ours, so no
/// library.
#[derive(Clone, Debug)]
struct Seeded(u64);

impl Seeded {
    fn new(seed: u64) -> Seeded {
        let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        // Xorshift never leaves 0.
        Seeded(z.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// A number from 0 to `n` - 1; 0 when `n` is 0.
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            return 0;
        }
        self.next() % n
    }

    /// True `percent` times in a hundred.
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    /// A number from `low` to `high`, both included.
    fn between(&mut self, low: u64, high: u64) -> u64 {
        low + self.below(high - low + 1)
    }
}

/// A seed's bad network, the same both ways.
#[derive(Clone, Copy, Debug, Default)]
struct Chaos {
    /// Percent of copies lost: 0 to 30.
    loss: u64,
    /// How far a held-back copy falls behind, in steps of 8 ms: 0 to 8.
    reorder: u64,
    /// Percent of copies held back, when `reorder` is above 0.
    hold: u64,
    /// The most extra copies of one message: 0 to 3.
    repeat: u64,
    /// Percent of messages sent more than once, when `repeat` is above 0.
    again: u64,
    /// Percent of copies that come very late, 200 ms to 1.5 s: late enough to cross an epoch.
    late: u64,
    /// The time on the wire, in microseconds: 1 to 20 ms.
    latency: u64,
    /// How long the helper's `ctl` messages take to reach the phone, reliable and in order: 10 to
    /// 400 ms.
    ctl: u64,
}

impl Chaos {
    fn pick(pick: &mut Seeded) -> Chaos {
        Chaos {
            loss: pick.between(0, 30),
            reorder: pick.between(0, 8),
            hold: pick.between(0, 50),
            repeat: pick.between(0, 3),
            again: pick.between(0, 50),
            late: pick.between(0, 5),
            latency: pick.between(1_000, 20_000),
            ctl: pick.between(10_000, 400_000),
        }
    }
}

/// Messages on the wire one way, each with when it arrives and the order it was put on.
#[derive(Debug)]
struct Way<T> {
    flying: Vec<(u64, u64, T)>,
    sent: u64,
}

impl<T: Clone> Way<T> {
    fn new() -> Way<T> {
        Way { flying: Vec::new(), sent: 0 }
    }

    /// Puts a message on the wire at `now`: lost, held back, repeated or made late as the chaos
    /// says.
    fn send(&mut self, now: u64, message: T, chaos: &Chaos, net: &mut Seeded) {
        let extra = if chaos.repeat > 0 && net.chance(chaos.again) { net.between(1, chaos.repeat) } else { 0 };
        for copy in 0..=extra {
            if net.chance(chaos.loss) {
                continue;
            }
            let mut delay = chaos.latency;
            if chaos.reorder > 0 && net.chance(chaos.hold) {
                delay += net.between(1, chaos.reorder) * 8_000;
            }
            if copy > 0 {
                delay += net.below(30_000);
            }
            if net.chance(chaos.late) {
                delay += net.between(200_000, 1_500_000);
            }
            self.flying.push((now + delay, self.sent, message.clone()));
            self.sent += 1;
        }
    }

    /// When the next message arrives.
    fn next(&self) -> Option<u64> {
        self.flying.iter().map(|&(at, ..)| at).min()
    }

    /// The first message to arrive by `now`, with when it came.
    fn take(&mut self, now: u64) -> Option<(u64, T)> {
        let first = self.flying.iter().enumerate().filter(|(_, flying)| flying.0 <= now).min_by_key(|(_, flying)| (flying.0, flying.1));
        let index = first.map(|(index, _)| index)?;
        let (at, _, message) = self.flying.swap_remove(index);
        Some((at, message))
    }

    fn is_empty(&self) -> bool {
        self.flying.is_empty()
    }
}

/// What a finger or a keyboard did, at one moment. Places are thousandths of the picture, so a
/// recording plays on any size.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Act {
    /// The pointer to a place.
    Move(u16, u16),
    /// A button down at a place.
    Press(Button, u16, u16),
    /// A button up at a place.
    Lift(Button, u16, u16),
    /// A modifier held: locked on the key row, or the first key of a chord.
    Hold(u8),
    /// A modifier let go.
    Free(u8),
    /// A named key tapped `count` times.
    Tap(u8, u8),
    /// The key for a character, for a shortcut.
    Char(char),
    /// Wheel steps at a place, 120 a notch.
    Wheel(i16, i16, u16, u16),
    /// One change of the text box: Backspaces, then text. Enter and Tab in the text go as taps.
    Change(u8, &'static str),
    /// Release all.
    Rel,
}

/// What waits in the queue: a piece of a change waiting for its pace, or something that came
/// behind one, or behind a wheel step, and goes in its turn.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Back(u8),
    Text(String),
    Key(u8),
    /// A button, a key, a character key or a wheel step: issued by the room's rules when its turn
    /// comes.
    Behind(Act),
}

/// A packet as the phone sent it, with its bytes.
#[derive(Debug)]
struct Sent {
    packet: Packet,
    bytes: Vec<u8>,
}

/// An event's size on the wire, its kind byte too.
fn size(event: &Event) -> usize {
    match event {
        Event::Button { .. } => 7,
        Event::Key { .. } => 4,
        Event::Char(_) => 3,
        Event::Wheel { .. } => 9,
        Event::Text(text) => 2 + text.len(),
        Event::Release => 1,
    }
}

/// A text's UTF-16 units.
fn units(text: &str) -> u32 {
    u32::try_from(text.encode_utf16().count()).unwrap()
}

/// When a pace's log has room for `more`: when the oldest entries that must go are gone. 0 when
/// it has room now.
fn when_room(log: &[(u64, u32)], window: u64, most: u32, more: u32) -> u64 {
    let mut used: u32 = log.iter().map(|&(_, count)| count).sum();
    if used + more <= most {
        return 0;
    }
    for &(at, count) in log {
        used -= count;
        if used + more <= most {
            return at + window;
        }
    }
    0
}

/// The phone: "The page's sender" as a test-only model, with what the page issues for each thing
/// a finger or the keyboard did. The page's own sender is `inpSender` in screen-input.js. Times
/// in microseconds.
#[derive(Debug, Default)]
struct Phone {
    epoch: u16,
    w: u32,
    h: u32,
    next: u32,
    pkt: u32,
    /// Every event with no answer yet: its number, the event and its change (0 for none).
    unconfirmed: Vec<(u32, Event, u32)>,
    buttons: u8,
    /// The held keys, in the order pressed.
    keys: Vec<u8>,
    place: Option<(u16, u16)>,
    /// The place changed since the last packet.
    moved: bool,
    /// Events issued since the last packet.
    fresh: bool,
    last_sent: Option<u64>,
    /// When the last packet that went for a move alone went.
    last_move: Option<u64>,
    /// When the first packet with no answer since went.
    waiting: Option<u64>,
    /// The newest answer's number, and its held sets.
    newest: u32,
    told: (u8, Vec<u8>),
    /// Wheel steps not sent yet, at most one event's worth each way, and their place.
    wheel: Option<(i32, i32, u16, u16)>,
    wheel_sent: Option<u64>,
    /// Pieces of changes waiting for their pace, with their change.
    queue: VecDeque<(Piece, u32)>,
    /// Text units and Backspace taps issued, with when, for their paces.
    texts: Vec<(u64, u32)>,
    backs: Vec<(u64, u32)>,
    /// The last change's number.
    changes: u32,
    /// The stream ended: nothing more is sent, nothing more is heard.
    gone: bool,
    /// The last packet sent.
    last: Option<Packet>,
    /// New input the phone refused itself: no room, or no answer for a second.
    refused: u64,
}

impl Phone {
    /// A phone that controls epoch `epoch` of a `w` by `h` picture from the start.
    fn on(epoch: u16, w: u32, h: u32) -> Phone {
        let mut phone = Phone::default();
        phone.control(epoch, w, h);
        phone
    }

    /// The helper's word on control: a new epoch starts clean, and at epoch 0 nothing is sent.
    fn control(&mut self, epoch: u16, w: u32, h: u32) {
        let kept = Phone { gone: self.gone, last: self.last.take(), refused: self.refused, changes: self.changes, ..Phone::default() };
        *self = Phone { epoch, w, h, next: 1, ..kept };
    }

    fn holds(&self) -> bool {
        self.buttons != 0 || !self.keys.is_empty()
    }

    /// A place in thousandths of the picture, in desktop pixels.
    fn pixel(&self, x: u16, y: u16) -> (u16, u16) {
        let along = |milli: u16, size: u32| u16::try_from(u32::from(milli.min(1000)) * size.saturating_sub(1) / 1000).unwrap();
        (along(x, self.w), along(y, self.h))
    }

    /// The pointer to a place in thousandths. Its place in desktop pixels.
    fn point(&mut self, x: u16, y: u16) -> (u16, u16) {
        let place = self.pixel(x, y);
        if self.place != Some(place) {
            self.place = Some(place);
            self.moved = true;
        }
        place
    }

    /// Packets went out for a second and no answer came.
    fn unanswered(&self, now: u64) -> bool {
        self.waiting.is_some_and(|since| now >= since + UNANSWERED)
    }

    /// Whether a new event fits in the room with the unconfirmed ones.
    fn room(&self, event: &Event) -> bool {
        let bytes: usize = self.unconfirmed.iter().map(|(_, event, _)| size(event)).sum();
        self.unconfirmed.len() < ROOM_EVENTS && bytes + size(event) <= ROOM_BYTES
    }

    fn issue(&mut self, event: Event, change: u32) {
        self.unconfirmed.push((self.next, event, change));
        self.next += 1;
        self.fresh = true;
    }

    /// A new down, tap, character, wheel or text: issued only with an answer in the last second
    /// and room. Otherwise refused on the phone.
    fn issue_new(&mut self, now: u64, event: Event, change: u32) -> bool {
        if self.epoch == 0 || self.gone {
            return false;
        }
        if self.unanswered(now) || !self.room(&event) {
            self.refused += 1;
            return false;
        }
        self.issue(event, change);
        true
    }

    /// An up or a `rel`: always issued, but never at epoch 0.
    fn issue_up(&mut self, event: Event) {
        if self.epoch != 0 && !self.gone {
            self.issue(event, 0);
        }
    }

    /// What a finger or the keyboard did at `now`. A place goes at once: it is the pointer's
    /// state. A change is queued for its pace. Anything else that comes while a change's pieces or
    /// a wheel step wait waits behind them, so it is issued in the order it came.
    fn act(&mut self, now: u64, act: &Act) {
        if self.epoch == 0 || self.gone {
            return;
        }
        match *act {
            Act::Move(x, y) => {
                self.point(x, y);
            }
            Act::Change(back, text) => self.queue_change(back, text),
            Act::Rel => self.release_all(),
            _ => {
                if let Act::Press(_, x, y) | Act::Lift(_, x, y) | Act::Wheel(_, _, x, y) = *act {
                    self.point(x, y);
                }
                let waits = !self.queue.is_empty() || (self.wheel.is_some() && !matches!(act, Act::Wheel(..)));
                if waits {
                    self.queue.push_back((Piece::Behind(act.clone()), 0));
                } else {
                    self.issue_act(now, act);
                }
            }
        }
        self.pace(now);
    }

    /// Issues a button, a key, a character key or a wheel step, by the room's rules. An up of
    /// what isn't held does nothing.
    fn issue_act(&mut self, now: u64, act: &Act) {
        match *act {
            Act::Press(button, x, y) => {
                let (x, y) = self.pixel(x, y);
                if self.buttons & button.bit() == 0 && self.issue_new(now, Event::Button { button, down: true, x, y }, 0) {
                    self.buttons |= button.bit();
                }
            }
            Act::Lift(button, x, y) => {
                let (x, y) = self.pixel(x, y);
                if self.buttons & button.bit() != 0 {
                    self.issue_up(Event::Button { button, down: false, x, y });
                    self.buttons &= !button.bit();
                }
            }
            Act::Hold(code) => {
                if !self.keys.contains(&code) && self.issue_new(now, Event::Key { code, action: KeyAction::Down }, 0) {
                    self.keys.push(code);
                }
            }
            Act::Free(code) => {
                if self.keys.contains(&code) {
                    self.issue_up(Event::Key { code, action: KeyAction::Up });
                    self.keys.retain(|&held| held != code);
                }
            }
            Act::Tap(code, count) => {
                self.issue_new(now, Event::Key { code, action: KeyAction::Tap(count) }, 0);
            }
            Act::Char(character) => {
                let unit = u16::try_from(u32::from(character)).expect("a character of one unit");
                self.issue_new(now, Event::Char(unit), 0);
            }
            // Added to the steps not sent yet, kept within one event's worth each way: more than
            // that in 10 ms is dropped, so the PC never scrolls on after the fingers stopped.
            Act::Wheel(dx, dy, x, y) => {
                let (x, y) = self.pixel(x, y);
                let (sum_x, sum_y, ..) = self.wheel.unwrap_or_default();
                let most = i32::from(WHEEL_MOST);
                let sum = |was: i32, more: i16| (was + i32::from(more)).clamp(-most, most);
                self.wheel = Some((sum(sum_x, dx), sum(sum_y, dy), x, y));
            }
            Act::Move(..) | Act::Change(..) | Act::Rel => {}
        }
    }

    /// Release all goes at once, and is a stop: what still waits for a pace, and what waits
    /// behind it, is dropped. One in flight is enough: while the last one is still the newest
    /// unconfirmed event, nothing was pressed since.
    fn release_all(&mut self) {
        self.queue.clear();
        self.wheel = None;
        if !matches!(self.unconfirmed.last(), Some((_, Event::Release, _))) {
            self.issue_up(Event::Release);
        }
        self.buttons = 0;
        self.keys.clear();
    }

    /// Queues a change's pieces: Backspaces, at most 32 an event, then the text, cut so no piece
    /// is over 120 bytes or the pace's 100 units, never inside a character. Enter and Tab are taps.
    fn queue_change(&mut self, back: u8, text: &str) {
        self.changes += 1;
        let change = self.changes;
        let mut back = back;
        while back > 0 {
            let count = back.min(TAPS_MOST);
            self.queue.push_back((Piece::Back(count), change));
            back -= count;
        }
        let mut piece = String::new();
        for character in text.chars() {
            let key = match character {
                '\n' => Some(ENTER),
                '\t' => Some(TAB),
                _ => None,
            };
            let over = piece.len() + character.len_utf8() > TEXT_MOST || units(&piece) + 2 > TEXT_UNITS;
            if (key.is_some() || over) && !piece.is_empty() {
                self.queue.push_back((Piece::Text(std::mem::take(&mut piece)), change));
            }
            match key {
                Some(code) => self.queue.push_back((Piece::Key(code), change)),
                None => piece.push(character),
            }
        }
        if !piece.is_empty() {
            self.queue.push_back((Piece::Text(piece), change));
        }
    }

    /// Drops what is not issued yet of a change: one change, all or stop.
    fn drop_change(&mut self, change: u32) {
        self.queue.retain(|&(_, of)| of != change);
    }

    /// Issues the wheel's step if it is due. Says whether a step still waits.
    fn pace_wheel(&mut self, now: u64) -> bool {
        let wheel_ready = self.wheel_sent.is_none_or(|sent| now >= sent + WHEEL_EVERY);
        if let Some((dx, dy, x, y)) = self.wheel.filter(|_| wheel_ready) {
            self.wheel = None;
            if (dx, dy) != (0, 0) {
                let event = Event::Wheel { dx: i16::try_from(dx).unwrap(), dy: i16::try_from(dy).unwrap(), x, y };
                if self.issue_new(now, event, 0) {
                    self.wheel_sent = Some(now);
                }
            }
        }
        self.wheel.is_some()
    }

    /// Issues, in order, what the paces allow now: the wheel's step, then what waits behind it,
    /// the pieces of changes and what came after them, until one must wait.
    fn pace(&mut self, now: u64) {
        if self.epoch == 0 || self.gone {
            return;
        }
        self.texts.retain(|&(at, _)| now < at + TEXT_EVERY);
        self.backs.retain(|&(at, _)| now < at + BACK_EVERY);
        while !self.pace_wheel(now) {
            let Some((piece, change)) = self.queue.front().cloned() else {
                break;
            };
            let used = |log: &[(u64, u32)]| log.iter().map(|&(_, count)| count).sum::<u32>();
            let paced = match &piece {
                Piece::Back(count) => used(&self.backs) + u32::from(*count) <= BACK_MOST,
                Piece::Text(text) => used(&self.texts) + units(text) <= TEXT_UNITS,
                Piece::Key(_) | Piece::Behind(_) => true,
            };
            if !paced {
                break;
            }
            self.queue.pop_front();
            let event = match &piece {
                Piece::Back(count) => Event::Key { code: BACKSPACE, action: KeyAction::Tap(*count) },
                Piece::Text(text) => Event::Text(text.clone()),
                Piece::Key(code) => Event::Key { code: *code, action: KeyAction::Tap(1) },
                Piece::Behind(act) => {
                    self.issue_act(now, act);
                    continue;
                }
            };
            if !self.issue_new(now, event, change) {
                self.drop_change(change);
                continue;
            }
            match piece {
                Piece::Back(count) => self.backs.push((now, count.into())),
                Piece::Text(text) => self.texts.push((now, units(&text))),
                Piece::Key(_) | Piece::Behind(_) => {}
            }
        }
    }

    /// When the wheel's step, or what is first in the queue, may be issued. What is behind the
    /// wheel waits for it.
    fn pace_due(&self) -> Option<u64> {
        if self.epoch == 0 || self.gone {
            return None;
        }
        if self.wheel.is_some() {
            return Some(self.wheel_sent.map_or(0, |sent| sent + WHEEL_EVERY));
        }
        self.queue.front().map(|(piece, _)| match piece {
            Piece::Back(count) => when_room(&self.backs, BACK_EVERY, BACK_MOST, u32::from(*count)),
            Piece::Text(text) => when_room(&self.texts, TEXT_EVERY, TEXT_UNITS, units(text)),
            Piece::Key(_) | Piece::Behind(_) => 0,
        })
    }

    /// When the next packet goes, by "When it sends".
    fn send_due(&self, now: u64) -> Option<u64> {
        if self.epoch == 0 || self.gone {
            return None;
        }
        let mut wants = Vec::new();
        match self.last_sent {
            None => {
                if self.fresh || self.moved || self.holds() {
                    wants.push(now);
                }
            }
            Some(last) => {
                if self.fresh {
                    wants.push(now);
                }
                if self.moved {
                    wants.push((last + MOVE_GAP).max(self.last_move.map_or(0, |at| at + FRAME)));
                }
                if !self.unconfirmed.is_empty() {
                    wants.push(last + RESEND);
                }
                if self.holds() {
                    wants.push(last + HEARTBEAT);
                }
            }
        }
        // Unanswered: one packet every 100 ms, whatever else wants to go.
        if let Some(since) = self.waiting {
            let slow = since + UNANSWERED;
            wants.retain(|&at| at < slow);
            wants.push(slow.max(self.last_sent.map_or(0, |last| last + UNANSWERED_EVERY)));
        }
        wants.into_iter().min().map(|at| at.max(now))
    }

    /// When the phone next does something by itself.
    fn due(&self, now: u64) -> Option<u64> {
        let pace = self.pace_due().map(|at| at.max(now));
        [pace, self.send_due(now)].into_iter().flatten().min()
    }

    /// Issues what its pace allows, and sends a packet if one is due.
    fn work(&mut self, now: u64) -> Option<Rc<Sent>> {
        self.pace(now);
        if self.send_due(now)? > now {
            return None;
        }
        Some(self.packet(now))
    }

    /// The packet now: every unconfirmed event, the held sets and the place.
    fn packet(&mut self, now: u64) -> Rc<Sent> {
        self.pkt += 1;
        let mut keys = self.keys.clone();
        keys.sort_unstable();
        let events = self.unconfirmed.iter().map(|(_, event, _)| event.clone()).collect();
        let packet = Packet { epoch: self.epoch, pkt: self.pkt, next: self.next, place: self.place, buttons: self.buttons, keys, events };
        let bytes = write_packet(&packet);
        assert!(packet.events.len() <= EVENTS_MOST && bytes.len() <= PACKET_MOST, "the phone's packet is past the wire's limits: {packet:?}");
        if self.moved && !self.fresh {
            self.last_move = Some(now);
        }
        self.moved = false;
        self.fresh = false;
        self.last_sent = Some(now);
        // The second of "unanswered" runs only while something is unconfirmed or held: a last
        // packet with nothing after it to send waits for no answer.
        if self.unconfirmed.is_empty() && !self.holds() {
            self.waiting = None;
        } else {
            self.waiting.get_or_insert(now);
        }
        self.last = Some(packet.clone());
        Rc::new(Sent { packet, bytes })
    }

    /// An answer: forget what it confirms, keep the newest held sets, stop a refused change, and
    /// let go of what the helper let go of once all is confirmed.
    fn hear(&mut self, answer: &Answer) {
        if self.gone || self.epoch == 0 || answer.epoch != self.epoch {
            return;
        }
        self.waiting = None;
        for refusal in &answer.refusals {
            let change = self.unconfirmed.iter().find(|&&(number, ..)| number == refusal.event).map(|&(.., change)| change);
            if let Some(change) = change.filter(|&change| change != 0) {
                self.drop_change(change);
            }
        }
        self.unconfirmed.retain(|&(number, ..)| number > answer.done);
        if answer.ans > self.newest {
            self.newest = answer.ans;
            self.told = (answer.buttons, answer.keys.clone());
        }
        if self.unconfirmed.is_empty() {
            let (buttons, keys) = &self.told;
            self.buttons &= *buttons;
            self.keys.retain(|code| keys.contains(code));
        }
    }
}

/// The fixed phrases of proof 2, the only text a recording holds. The emoji stands for the first
/// one the keyboard offers. The five Backspaces are keys, and Enter is the line's end.
const PHRASES: [&str; 6] = ["The quick brown fox 123 !?", "teh ", "hello world", "\n", "\u{1f600}", "open the pod bay doors"];

/// What the PC side did in a recording: the helper's own changes to control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pc {
    /// A new epoch of the same grant, on a `w` by `h` picture: a new size, or control back after
    /// a suspension.
    Epoch(u32, u32),
    /// Control suspended: a permission prompt, or no signal.
    Suspend,
    /// The grant ends.
    End,
    /// A new grant, and its first epoch.
    Grant(u32, u32),
}

/// One step of a recording.
#[derive(Clone, Debug)]
enum What {
    /// What a finger or the keyboard did, in one touch handler: its events go in one packet.
    Phone(Vec<Act>),
    Pc(Pc),
}

/// A recording, made by code: a timed list of what a finger or a keyboard did, and what the PC
/// did. Control is on from the start, on grant 1 and epoch 1.
#[derive(Debug)]
struct Recording {
    name: &'static str,
    /// The first epoch's picture.
    w: u32,
    h: u32,
    /// Each step with its time in milliseconds from the start, in order.
    steps: Vec<(u64, What)>,
    /// How many grants it holds: the stop's value, so a stop at any moment stops the grant then.
    grants: u64,
}

/// Writes a recording step by step.
struct Script {
    /// The time of the next step, in milliseconds.
    at: u64,
    /// Where the pointer is, in thousandths.
    pointer: (u16, u16),
    steps: Vec<(u64, What)>,
    grants: u64,
}

impl Script {
    fn new() -> Script {
        Script { at: 100, pointer: (500, 500), steps: Vec::new(), grants: 1 }
    }

    fn after(&mut self, ms: u64) -> &mut Script {
        self.at += ms;
        self
    }

    fn phone(&mut self, acts: &[Act]) -> &mut Script {
        self.steps.push((self.at, What::Phone(acts.to_vec())));
        self
    }

    fn pc(&mut self, pc: Pc) -> &mut Script {
        if matches!(pc, Pc::Grant(..)) {
            self.grants += 1;
        }
        self.steps.push((self.at, What::Pc(pc)));
        self
    }

    /// The pointer glides to a place in `count` moves a frame apart.
    fn glide(&mut self, to: (u16, u16), count: u16) -> &mut Script {
        let from = self.pointer;
        for step in 1..=count {
            let along = |a: u16, b: u16| {
                let (a, b, step, count) = (i32::from(a), i32::from(b), i32::from(step), i32::from(count));
                u16::try_from(a + (b - a) * step / count).unwrap()
            };
            self.after(16).phone(&[Act::Move(along(from.0, to.0), along(from.1, to.1))]);
        }
        self.pointer = to;
        self
    }

    fn press(&mut self, button: Button) -> &mut Script {
        let (x, y) = self.pointer;
        self.phone(&[Act::Press(button, x, y)])
    }

    fn lift(&mut self, button: Button) -> &mut Script {
        let (x, y) = self.pointer;
        self.phone(&[Act::Lift(button, x, y)])
    }

    /// A tap of a button where the pointer is: down, 70 ms, up.
    fn click(&mut self, button: Button) -> &mut Script {
        self.press(button).after(70).lift(button)
    }

    /// Typed key by key: one change a character, `every` ms apart.
    fn keys(&mut self, text: &'static str, every: u64) -> &mut Script {
        for (at, character) in text.char_indices() {
            self.phone(&[Act::Change(0, &text[at..at + character.len_utf8()])]).after(every);
        }
        self
    }

    /// Wheel steps where the pointer is, `every` ms apart.
    fn scroll(&mut self, steps: &[(i16, i16)], every: u64) -> &mut Script {
        let (x, y) = self.pointer;
        for &(dx, dy) in steps {
            self.phone(&[Act::Wheel(dx, dy, x, y)]).after(every);
        }
        self
    }

    fn done(&mut self, name: &'static str, w: u32, h: u32) -> Recording {
        Recording { name, w, h, steps: std::mem::take(&mut self.steps), grants: self.grants }
    }
}

/// Taps on the pattern's nine targets, a double tap, a drag, a right and a middle click, and a
/// drag still held when the stream ends.
fn pattern() -> Recording {
    let mut s = Script::new();
    for y in [167, 500, 833] {
        for x in [167, 500, 833] {
            s.glide((x, y), 4).after(30).click(Button::Primary).after(60);
        }
    }
    s.glide((500, 500), 3).click(Button::Primary).after(50).click(Button::Primary).after(150);
    s.glide((200, 200), 4).press(Button::Primary).glide((800, 700), 30).lift(Button::Primary).after(120);
    s.glide((500, 300), 4).click(Button::Secondary).after(120).glide((300, 500), 4).click(Button::Middle).after(120);
    s.glide((400, 600), 3).press(Button::Primary).glide((600, 650), 12);
    s.done("pattern", 1920, 1080)
}

/// The Pad and the wheel: a stroke and a tap, a scroll at the page's pace and a flick faster than
/// it, a sideways scroll, the other buttons, a drag with a long rest in it, a long press, a key
/// row repeat past the cap, and a drag still held when the stream ends.
fn gestures() -> Recording {
    let mut s = Script::new();
    s.glide((700, 600), 25).after(40).click(Button::Primary).after(100);
    let down: Vec<(i16, i16)> = (0..20i16).map(|step| (0, -40 - (step * 7) % 80)).collect();
    s.scroll(&down, 10).after(80);
    let flick: Vec<(i16, i16)> = (0..30i16).map(|step| (0, 300 + step * 30)).collect();
    s.scroll(&flick, 7).after(80);
    s.scroll(&[(-120, 0); 10], 12).after(150);
    s.glide((300, 300), 6).click(Button::Secondary).after(100).click(Button::Middle).after(100);
    s.press(Button::Primary).glide((450, 420), 10).after(700).glide((650, 500), 10).lift(Button::Primary).after(100);
    s.press(Button::Primary).after(600).lift(Button::Primary).after(100);
    // A key held on the key row, repeating at 125 a second for 1.2 s: faster than the presses' cap,
    // so the cap refuses some.
    for _ in 0..150 {
        s.phone(&[Act::Tap(ARROW_DOWN, 1)]).after(8);
    }
    s.after(100).glide((200, 800), 5).press(Button::Primary).glide((500, 850), 8);
    s.done("gestures", 1920, 1080)
}

/// The keyboard: the fixed phrases as typed live, the first again as a Compose line, and
/// shortcuts. What the keyboard put in for "teh " is the probe copy's `·`.
fn phrases() -> Recording {
    let mut s = Script::new();
    s.keys(PHRASES[0], 45).after(200);
    s.keys(PHRASES[1], 60).phone(&[Act::Change(4, "\u{b7}\u{b7}\u{b7}\u{b7}")]).after(200);
    s.phone(&[Act::Change(0, "hello")]).after(350).phone(&[Act::Change(0, " world")]).after(200);
    for _ in 0..5 {
        s.phone(&[Act::Change(1, "")]).after(90);
    }
    s.phone(&[Act::Change(0, PHRASES[3])]).after(150);
    s.phone(&[Act::Change(0, PHRASES[4])]).after(200);
    s.phone(&[Act::Change(0, "open")]).after(300).phone(&[Act::Change(0, " the pod")]).after(300);
    s.phone(&[Act::Change(0, " bay doors")]).after(200);
    s.phone(&[Act::Change(0, PHRASES[0])]).after(250);
    // Shortcuts, each a chord in one packet.
    s.phone(&[Act::Hold(LEFT_CTRL), Act::Char('z'), Act::Free(LEFT_CTRL)]).after(150);
    s.phone(&[Act::Hold(LEFT_CTRL), Act::Hold(LEFT_SHIFT), Act::Tap(ESCAPE, 1), Act::Free(LEFT_SHIFT), Act::Free(LEFT_CTRL)]).after(150);
    s.phone(&[Act::Hold(LEFT_ALT), Act::Tap(TAB, 1)]).after(200).phone(&[Act::Tap(TAB, 1)]).after(200);
    s.phone(&[Act::Free(LEFT_ALT)]).after(150);
    s.phone(&[Act::Hold(LEFT_WIN), Act::Char('e'), Act::Free(LEFT_WIN)]).after(150);
    // Win and l would lock the PC: the helper refuses it.
    s.phone(&[Act::Hold(LEFT_WIN), Act::Char('l'), Act::Free(LEFT_WIN)]).after(150);
    s.phone(&[Act::Hold(LEFT_CTRL), Act::Tap(BACKSPACE, 1), Act::Free(LEFT_CTRL)]).after(150);
    // Shift locked on the key row, then a character and text with it.
    s.phone(&[Act::Hold(LEFT_SHIFT)]).after(120).phone(&[Act::Char('a')]).after(120);
    s.phone(&[Act::Change(0, "hello")]).after(120).phone(&[Act::Free(LEFT_SHIFT)]).after(150);
    // Text with Ctrl locked: the helper refuses it.
    s.phone(&[Act::Hold(LEFT_CTRL)]).after(120).phone(&[Act::Change(3, PHRASES[5])]).after(150);
    s.phone(&[Act::Free(LEFT_CTRL)]).after(150);
    // Ctrl locked when the stream ends.
    s.phone(&[Act::Hold(LEFT_CTRL)]).after(200);
    s.done("phrases", 1920, 1080)
}

/// What the PC side changes: the picture's size in the middle of a drag, a suspension with Shift
/// locked, the size back, a Ctrl click, the grant's end in the middle of a drag and a new grant, a
/// `rel` with Alt and a button held, text, a scroll, and a drag still held when the stream ends.
fn changes() -> Recording {
    let mut s = Script::new();
    s.glide((250, 250), 4).click(Button::Primary).after(100);
    s.press(Button::Primary).glide((500, 450), 8);
    s.pc(Pc::Epoch(1280, 720));
    s.glide((600, 500), 10).lift(Button::Primary).after(150);
    s.phone(&[Act::Hold(LEFT_SHIFT)]).after(100).phone(&[Act::Char('a')]).after(100);
    s.pc(Pc::Suspend).after(300);
    s.pc(Pc::Epoch(1280, 720)).after(250);
    s.phone(&[Act::Char('b')]).after(100).phone(&[Act::Free(LEFT_SHIFT)]).after(100);
    s.pc(Pc::Epoch(1920, 1080)).after(250);
    s.glide((500, 500), 4).phone(&[Act::Hold(LEFT_CTRL), Act::Press(Button::Primary, 500, 500)]).after(100);
    s.phone(&[Act::Lift(Button::Primary, 500, 500), Act::Free(LEFT_CTRL)]).after(150);
    s.glide((300, 600), 4).press(Button::Primary).glide((450, 650), 8);
    s.pc(Pc::End).after(200);
    s.pc(Pc::Grant(1920, 1080));
    s.glide((550, 700), 10).lift(Button::Primary).after(200);
    s.glide((700, 300), 4).phone(&[Act::Hold(LEFT_ALT), Act::Press(Button::Secondary, 700, 300)]).after(100);
    s.phone(&[Act::Rel]).after(100).phone(&[Act::Lift(Button::Secondary, 700, 300), Act::Free(LEFT_ALT)]).after(150);
    s.phone(&[Act::Change(0, PHRASES[5])]).after(200);
    s.scroll(&[(0, 120); 5], 12).after(150);
    s.glide((100, 900), 4).press(Button::Primary).glide((300, 900), 8);
    s.done("changes", 1920, 1080)
}

/// 300 characters of paste: the fixed phrases line by line, over and over, each line ended by a
/// line break.
fn paste() -> &'static str {
    static PASTE: OnceLock<String> = OnceLock::new();
    PASTE.get_or_init(|| {
        let lines = [PHRASES[0], PHRASES[2], PHRASES[5]];
        lines.iter().cycle().flat_map(|line| line.chars().chain(['\n'])).take(300).collect()
    })
}

/// The keyboard of step 3, as the page sends it: Ctrl armed then `z`; Shift locked, a character
/// and a chip's chord that leaves Shift down; Alt locked with Tab, Tab; a paste with line breaks
/// and, while it waits for its pace, a Compose line, its Enter and a chord behind them; Win with
/// `l`; `rel` while a paste waits, twice; and Shift locked when the stream ends.
fn keys() -> Recording {
    let mut s = Script::new();
    // Ctrl armed on the key row, then `z` from the box: one chord in one packet.
    s.phone(&[Act::Hold(LEFT_CTRL), Act::Char('z'), Act::Free(LEFT_CTRL)]).after(200);
    // Shift locked goes down at once, and a character then goes as a character key. The Task
    // Manager chip leaves the locked Shift out of its chord, so Shift stays down after it.
    s.phone(&[Act::Hold(LEFT_SHIFT)]).after(150).phone(&[Act::Char('a')]).after(150);
    s.phone(&[Act::Hold(LEFT_CTRL), Act::Tap(ESCAPE, 1), Act::Free(LEFT_CTRL)]).after(150);
    s.phone(&[Act::Char('b')]).after(150).phone(&[Act::Free(LEFT_SHIFT)]).after(150);
    // Alt locked, then Tab, Tab, then Alt unlocked.
    s.phone(&[Act::Hold(LEFT_ALT)]).after(120).phone(&[Act::Tap(TAB, 1)]).after(200).phone(&[Act::Tap(TAB, 1)]).after(200);
    s.phone(&[Act::Free(LEFT_ALT)]).after(150);
    // A paste of 300 characters goes over 300 ms at the text's pace. A Compose line and its
    // Enter, then a chord, come while it waits, and go behind it.
    s.phone(&[Act::Change(0, paste())]).after(60);
    s.phone(&[Act::Change(0, PHRASES[5]), Act::Tap(ENTER, 1)]).after(40);
    s.phone(&[Act::Hold(LEFT_CTRL), Act::Char('s'), Act::Free(LEFT_CTRL)]).after(600);
    // Win with l would lock the PC: the helper refuses it.
    s.phone(&[Act::Hold(LEFT_WIN), Act::Char('l'), Act::Free(LEFT_WIN)]).after(200);
    // Shift locked, a paste, and release all while the paste waits: the rest is dropped. A second
    // one soon after is not issued while the first is unconfirmed.
    s.phone(&[Act::Hold(LEFT_SHIFT)]).after(100).phone(&[Act::Change(0, paste())]).after(50);
    s.phone(&[Act::Rel]).after(20).phone(&[Act::Rel]).after(300);
    // Shift locked when the stream ends.
    s.phone(&[Act::Hold(LEFT_SHIFT)]).after(200);
    s.done("keys", 1920, 1080)
}

fn recordings() -> [Recording; 5] {
    [pattern(), gestures(), phrases(), changes(), keys()]
}

/// Seeds a recording is played with.
const SEEDS: u64 = 500;
/// The share of seeds that also place a stop, in percent.
const STOPS: u64 = 33;
/// After the last step the phone goes on by its rules this long, then the stream ends.
const SETTLE: u64 = 1_200_000;
/// A run still busy this long after the stream ended has a fault.
const QUIET_BY: u64 = 10_000_000;
/// The gate's timers are looked at this often while control is on, as the input thread does.
const TICK_EVERY: u64 = 50_000;
/// The share of seeds whose PC side has troubles, in percent.
const TROUBLED: u64 = 50;
/// Troubles are over this long after the last step, before the stream ends.
const TROUBLES_END: u64 = 1_000_000;
/// "Release all": an up is read back 50 ms later, and the owed list is tried every 250 ms.
/// Written out again here so the check does not lean on the gate's own numbers.
const READ_BACK: u64 = 50_000;
const OWED_EVERY: u64 = 250_000;
/// "The quieter stuck-key note": an owed release says nothing for 2 s on the normal desktop.
const OWED_QUIET: u64 = 2_000_000;

/// What the PC side answers otherwise for a while: the recorder's scripted checks and reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Upset {
    /// What the check finds at any place.
    At(Found),
    /// What the check finds at the keyboard.
    Keyboard(Found),
    /// Whether a read of the keys can be believed.
    Readable(Readable),
    /// Moves don't arrive where they were sent.
    Misses,
    /// Every call that presses, taps, types or scrolls fails.
    Failing,
}

/// One trouble: an upset from one time to another, in microseconds.
#[derive(Clone, Copy, Debug)]
struct Trouble {
    from: u64,
    to: u64,
    upset: Upset,
}

/// What the check can find that isn't an ordinary window. The secure desktop the input thread
/// stands on is last: the runs under normal reach never pick it, so they play as in stage 2.
const FOUND: [Found; 6] = [Found::Admin, Found::Unknown, Found::Own, Found::OtherDesktop, Found::NoWindow, Found::Secure];

/// A seed's troubles: none for half the seeds, else one to four, each 30 ms to 1.5 s long,
/// starting before the recording's last step at `last` and over by `TROUBLES_END` after it. Under
/// full reach the secure desktop the thread stands on is among them too.
fn troubles(pick: &mut Seeded, last: u64, reach: Reach) -> Vec<Trouble> {
    if !pick.chance(TROUBLED) {
        return Vec::new();
    }
    let count = pick.between(1, 4);
    let kinds = match reach {
        Reach::Normal => 5,
        Reach::Full => 6,
    };
    (0..count)
        .map(|_| {
            let from = pick.below(last);
            let to = (from + pick.between(30_000, 1_500_000)).min(last + TROUBLES_END);
            let found = FOUND[usize::try_from(pick.below(kinds)).unwrap()];
            let readable = match (pick.chance(50), reach) {
                (true, _) => Readable::Admin,
                (false, Reach::Full) if pick.chance(50) => Readable::Secure,
                (false, _) => Readable::OtherDesktop,
            };
            let upset = match pick.below(5) {
                0 => Upset::At(found),
                1 => Upset::Keyboard(found),
                2 => Upset::Readable(readable),
                3 => Upset::Misses,
                _ => Upset::Failing,
            };
            Trouble { from, to, upset }
        })
        .collect()
}

/// The target check as "What is checked before a click or a key" gives it: the refusal, if any,
/// and what it does to the blocked flag. Written out again here so the check does not lean on the
/// gate's own code. Under full reach ("Reach: what the gate lets through" in the full access
/// design) no level is checked and the desktop the thread stands on passes.
fn verdict(found: Found, at_place: bool, reach: Reach) -> (Option<Reason>, Option<bool>) {
    match (found, reach) {
        (Found::Normal, _) => (None, Some(false)),
        (Found::Own, _) => (Some(Reason::Own), None),
        (Found::OtherDesktop, _) | (Found::Secure, Reach::Normal) => (Some(Reason::Desktop), Some(true)),
        (Found::NoWindow, _) if !at_place => (Some(Reason::NoFocus), None),
        (Found::Admin | Found::Unknown | Found::NoWindow, Reach::Normal) => (Some(Reason::Admin), Some(true)),
        (Found::Admin | Found::Unknown | Found::NoWindow | Found::Secure, Reach::Full) => (None, Some(false)),
    }
}

/// Whether a read of the keys counts, from the recorder's answer, under `reach`: under full a read
/// counts wherever the thread stands, under normal the secure desktop is another desktop.
fn counts(readable: Readable, reach: Reach) -> Readable {
    match (readable, reach) {
        (Readable::Admin | Readable::Secure, Reach::Full) => Readable::Yes,
        (Readable::Secure, Reach::Normal) => Readable::OtherDesktop,
        (readable, _) => readable,
    }
}

/// The caps as the check keeps them, by index into `TABLE`.
const PACKETS: usize = 0;
const MOVES: usize = 1;
const PRESSES: usize = 2;
const WHEEL: usize = 3;
const TEXT: usize = 4;
const CTRL_ALT: usize = 5;
/// "Rate caps": tokens a second and the bucket's size, and the full access design's Ctrl and Alt
/// cap. Written out again here so the check does not lean on the caps' own code.
const TABLE: [(u32, u32); 6] = [(500, 500), (240, 60), (60, 60), (120, 30), (2_000, 2_000), (6, 6)];
const BILLION: u128 = 1_000_000_000;

fn micros(time: Duration) -> u64 {
    u64::try_from(time.as_micros()).unwrap()
}

/// A bucket of tokens as "Rate caps" says: full at the start, filling at its rate up to its size,
/// kept in billionths of a token. The check's own, beside the gate's.
#[derive(Clone, Debug)]
struct Tokens {
    rate: u128,
    size: u128,
    level: u128,
    filled: u64,
}

impl Tokens {
    fn full((rate, size): (u32, u32)) -> Tokens {
        let size = u128::from(size) * BILLION;
        Tokens { rate: rate.into(), size, level: size, filled: 0 }
    }

    /// Takes `count` tokens at `now`, in microseconds, if there are that many.
    fn take(&mut self, count: u32, now: u64) -> bool {
        if !self.has(count, now) {
            return false;
        }
        self.level -= u128::from(count) * BILLION;
        true
    }

    /// Whether `count` tokens are there at `now`, taking none.
    fn has(&mut self, count: u32, now: u64) -> bool {
        let passed = u128::from(now.saturating_sub(self.filled)) * 1_000;
        self.level = (self.level + passed * self.rate).min(self.size);
        self.filled = self.filled.max(now);
        u128::from(count) * BILLION <= self.level
    }
}

/// One grant's ups on the owed list, as the check works it out: when they were first owed, and
/// what.
#[derive(Clone, Debug)]
struct Owing {
    grant: u64,
    since: u64,
    buttons: u8,
    keys: Vec<u8>,
}

/// What the check expects Windows to hold, and the gate's last place.
#[derive(Clone, Debug, Default)]
struct Model {
    buttons: u8,
    /// In the order pressed.
    keys: Vec<u8>,
    place: Option<(u16, u16)>,
}

impl Model {
    fn holds(&self) -> bool {
        self.buttons != 0 || !self.keys.is_empty()
    }

    /// Release all, as one call: every button, then the keys, newest press first.
    fn release_all(&self) -> Vec<Call> {
        if !self.holds() {
            return Vec::new();
        }
        vec![Call::Release { buttons: self.buttons, keys: self.keys.iter().rev().copied().collect() }]
    }
}

/// What the runs of a recording saw, added up.
#[derive(Debug, Default)]
struct Tally {
    runs: u64,
    /// Runs with a stop in them.
    stops: u64,
    /// Where the stop was read: while a packet was handled, or by a tick between packets.
    stop_in_packet: u64,
    stop_at_tick: u64,
    /// Runs whose last packet was handled, so every event was handled exactly once.
    whole: u64,
    handled: u64,
    stale: u64,
    off: u64,
    flood: u64,
    /// Silence releases that let go of something.
    silence: u64,
    cap: u64,
    mods: u64,
    lock: u64,
    moves_skipped: u64,
    /// New input the phone refused itself.
    phone_refused: u64,
    /// Runs whose PC side had troubles.
    troubled: u64,
    /// Refusals for the troubles, by reason.
    admin: u64,
    desktop: u64,
    own: u64,
    nofocus: u64,
    aim: u64,
    failed: u64,
    /// Answers that said a key may be stuck: something was owed.
    owing: u64,
    /// Refusals while a release was owed, under full reach.
    owed: u64,
    /// Moves and clicks that missed.
    aim_off: u64,
}

impl Tally {
    fn add(&mut self, run: &Tally) {
        self.troubled += run.troubled;
        self.admin += run.admin;
        self.desktop += run.desktop;
        self.own += run.own;
        self.nofocus += run.nofocus;
        self.aim += run.aim;
        self.failed += run.failed;
        self.owing += run.owing;
        self.owed += run.owed;
        self.aim_off += run.aim_off;
        self.runs += run.runs;
        self.stops += run.stops;
        self.stop_in_packet += run.stop_in_packet;
        self.stop_at_tick += run.stop_at_tick;
        self.whole += run.whole;
        self.handled += run.handled;
        self.stale += run.stale;
        self.off += run.off;
        self.flood += run.flood;
        self.silence += run.silence;
        self.cap += run.cap;
        self.mods += run.mods;
        self.lock += run.lock;
        self.moves_skipped += run.moves_skipped;
        self.phone_refused += run.phone_refused;
    }
}

/// What one run left: its tally, how many times the gate read the stopped mark, and every call
/// the recorder kept.
#[derive(Debug)]
struct Played {
    tally: Tally,
    reads: u64,
    calls: Vec<Recorded>,
}

/// Fails the run with its recording, its seed and its stop named, so it can be run again exactly.
macro_rules! check {
    ($run:expr, $holds:expr, $($why:tt)+) => {
        if !$holds {
            panic!("{}: {}", $run.name(), format!($($why)+));
        }
    };
}

type Reader = Box<dyn FnMut() -> u64>;
type Clock = Box<dyn FnMut() -> Duration>;

/// One run of a recording with one seed: the phone, the two ways, the real gate on the recorder,
/// and what the check knows of the gate's side, kept from the gate's answers alone.
struct Run<'a> {
    recording: &'a Recording,
    seed: u64,
    stop_at: Option<u64>,
    chaos: Chaos,
    net: Seeded,
    time: Rc<Cell<Duration>>,
    stop: Rc<StopScript>,
    gate: Gate<Recorder, Reader, Clock>,
    phone: Phone,
    packets: Way<Rc<Sent>>,
    answers: Way<Answer>,
    /// The helper's word on control, on its way to the phone: when it arrives, the epoch, the
    /// picture.
    ctl: VecDeque<(u64, u16, u32, u32)>,
    /// The next step of the recording.
    step: usize,
    /// The stream ended: the phone is gone.
    ended: bool,
    grant: u64,
    epoch: u16,
    w: u32,
    h: u32,
    /// The gate's `done` and `pkt`, from its last answer of this epoch.
    done: u32,
    pkt: u32,
    /// The gate's last place, as the check works it out.
    place: Option<(u16, u16)>,
    /// When the gate last heard a good packet, or began the epoch.
    heard: u64,
    /// What the phone held in the packets handled in this epoch, by its held sets or a down.
    allowed: (u8, Vec<u8>),
    caps: [Tokens; 6],
    last_tick: u64,
    /// The packets answered, by epoch and number, with the answer's `done`.
    answered: HashMap<(u16, u32), u32>,
    tally: Tally,
    /// The PC side's troubles.
    troubles: Vec<Trouble>,
    /// What the check works out of the gate's side from the design's rules: what is owed, by
    /// grant, when the owed list is next tried, the read-backs still to come with their grant, the
    /// blocked flag, and the moves and clicks that missed.
    owed: Vec<Owing>,
    owed_next: u64,
    read_backs: Vec<(u64, u8, Vec<u8>, u64)>,
    blocked: bool,
    aim_off: u64,
    /// What the gate lets through in every epoch of the run.
    reach: Reach,
}

impl<'a> Run<'a> {
    /// Control on from the start: grant 1, epoch 1, and the phone knows it. With `stop_at`, the
    /// mark reads raised from that read on. Normal reach, as stage 2.
    fn new(recording: &'a Recording, seed: u64, chaos: Chaos, troubles: Vec<Trouble>, stop_at: Option<u64>) -> Run<'a> {
        Run::at(recording, seed, chaos, troubles, stop_at, Reach::Normal)
    }

    /// As `new`, at `reach`.
    fn at(recording: &'a Recording, seed: u64, chaos: Chaos, troubles: Vec<Trouble>, stop_at: Option<u64>, reach: Reach) -> Run<'a> {
        let time = Rc::new(Cell::new(Duration::ZERO));
        let stop = StopScript::new(stop_at.unwrap_or(u64::MAX), recording.grants);
        let reading = stop.clone();
        let reader: Reader = Box::new(move || reading.read());
        let ticking = time.clone();
        let clock: Clock = Box::new(move || ticking.get());
        let mut sink = Recorder::default();
        sink.stop = Some(stop.clone());
        let mut gate = Gate::new(sink, reader, clock);
        gate.set_reach(reach);
        gate.begin(1, Can::ALL, 1, recording.w, recording.h).expect("the recorder's self-check passes");
        Run {
            recording,
            seed,
            stop_at,
            chaos,
            net: Seeded::new(seed),
            time,
            stop,
            gate,
            phone: Phone::on(1, recording.w, recording.h),
            packets: Way::new(),
            answers: Way::new(),
            ctl: VecDeque::new(),
            step: 0,
            ended: false,
            grant: 1,
            epoch: 1,
            w: recording.w,
            h: recording.h,
            done: 0,
            pkt: 0,
            place: None,
            heard: 0,
            allowed: (0, Vec::new()),
            caps: TABLE.map(Tokens::full),
            last_tick: 0,
            answered: HashMap::new(),
            tally: Tally { troubled: u64::from(!troubles.is_empty()), ..Tally::default() },
            troubles,
            owed: Vec::new(),
            owed_next: 0,
            read_backs: Vec::new(),
            blocked: false,
            aim_off: 0,
            reach,
        }
    }

    fn name(&self) -> String {
        let stop = self.stop_at.map_or(String::new(), |at| format!(", stop at read {at}"));
        format!("{} seed {}{stop}", self.recording.name, self.seed)
    }

    /// Plays the recording to its end, checking as it goes, then lets the silence time pass.
    fn play(mut self) -> Played {
        let end = self.recording.steps.last().map_or(0, |&(at, _)| at * 1_000) + SETTLE;
        let mut now = 0;
        let mut turns = 0u64;
        while let Some(at) = self.next_moment(now, end) {
            turns += 1;
            check!(self, at <= end + QUIET_BY && turns < 1_000_000, "still busy at {at} us, turn {turns}");
            now = at;
            self.time.set(Duration::from_micros(now));
            self.moment(now, end);
        }
        self.finish(now.max(end))
    }

    /// When anything next happens.
    fn next_moment(&self, now: u64, end: u64) -> Option<u64> {
        let step = self.recording.steps.get(self.step).map(|&(at, _)| at * 1_000);
        let ends = (!self.ended).then_some(end);
        let ctl = self.ctl.front().map(|&(at, ..)| at);
        let moments = [ctl, self.answers.next(), ends, step, self.phone.due(now), self.packets.next(), self.gate_due()];
        moments.into_iter().flatten().min().map(|at| at.max(now))
    }

    /// When the gate's timers want a tick: its own next time, and every 50 ms while control is on
    /// and anything may still come.
    fn gate_due(&self) -> Option<u64> {
        let timers = self.gate.next_tick().map(micros);
        let busy = !self.ended || !self.packets.is_empty() || !self.answers.is_empty() || !self.ctl.is_empty();
        let polled = (self.gate.is_on() && busy).then_some(self.last_tick + TICK_EVERY);
        [timers, polled].into_iter().flatten().min()
    }

    /// Everything that happens at `now`, in a fixed order.
    fn moment(&mut self, now: u64, end: u64) {
        self.upset(now);
        while let Some(&(at, epoch, w, h)) = self.ctl.front() {
            if at > now {
                break;
            }
            self.ctl.pop_front();
            self.phone.control(epoch, w, h);
        }
        while let Some((_, answer)) = self.answers.take(now) {
            self.phone.hear(&answer);
        }
        if !self.ended && now >= end {
            self.ended = true;
            self.phone.gone = true;
        }
        let recording = self.recording;
        while let Some((at, what)) = recording.steps.get(self.step) {
            if at * 1_000 > now {
                break;
            }
            self.step += 1;
            match what {
                What::Phone(acts) => {
                    for act in acts {
                        self.phone.act(now, act);
                    }
                    self.phone_sends(now);
                }
                What::Pc(pc) => self.pc(now, *pc),
            }
        }
        self.phone_sends(now);
        while let Some((at, sent)) = self.packets.take(now) {
            self.deliver(at, &sent);
        }
        if self.gate_due().is_some_and(|at| at <= now) {
            self.tick(now);
        }
    }

    /// The recorder's checks and reads as the troubles under way at `now` make them; a later
    /// trouble wins over an earlier one.
    fn upset(&mut self, now: u64) {
        let mut answers = (Found::Normal, Found::Normal, Readable::Yes, true, false);
        for trouble in self.troubles.iter().filter(|trouble| trouble.from <= now && now < trouble.to) {
            match trouble.upset {
                Upset::At(found) => answers.0 = found,
                Upset::Keyboard(found) => answers.1 = found,
                Upset::Readable(readable) => answers.2 = readable,
                Upset::Misses => answers.3 = false,
                Upset::Failing => answers.4 = true,
            }
        }
        let sink = self.gate.sink_mut();
        (sink.at, sink.keyboard, sink.readable, sink.arrives, sink.failing) = answers;
    }

    /// Whether anything is owed, as the check works it out.
    fn owes(&self) -> bool {
        !self.owed.is_empty()
    }

    /// Everything owed, under any grant: the buttons, and the keys, the oldest grant's first.
    fn owed_all(&self) -> (u8, Vec<u8>) {
        let buttons = self.owed.iter().fold(0, |bits, owing| bits | owing.buttons);
        (buttons, self.owed.iter().flat_map(|owing| owing.keys.iter().copied()).collect())
    }

    /// Whether a read of the keys counts now, under the run's reach.
    fn read_counts(&self) -> bool {
        counts(self.gate.sink().readable, self.reach) == Readable::Yes
    }

    /// The answers' stuck flag, from "The quieter stuck-key note": something owed for 2 s, or owed
    /// while the desktop is not the normal one. No key is ever read down twice here.
    fn stuck(&self, now: u64) -> bool {
        let off_desktop = matches!(self.gate.sink().readable, Readable::OtherDesktop | Readable::Secure);
        self.owes() && (off_desktop || self.owed.iter().any(|owing| now >= owing.since + OWED_QUIET))
    }

    /// The reason for what waits while something is owed: `owed` under full, `admin` under normal.
    fn owed_reason(&self) -> Reason {
        match self.reach {
            Reach::Normal => Reason::Admin,
            Reach::Full => Reason::Owed,
        }
    }

    /// Every up: read back later when a read can count now, owed at once when it can't.
    fn after_up(&mut self, buttons: u8, keys: &[u8], now: u64) {
        if self.read_counts() {
            self.read_backs.push((now + READ_BACK, buttons, keys.to_vec(), self.grant));
        } else {
            self.owe(buttons, keys, self.grant, now);
        }
    }

    /// A release of everything `held` held.
    fn released(&mut self, held: &Model, now: u64) {
        if held.holds() {
            let keys: Vec<u8> = held.keys.iter().rev().copied().collect();
            self.after_up(held.buttons, &keys, now);
        }
    }

    /// Ups that couldn't be read back go on the owed list under the grant they were let go under,
    /// in that grant's entry, which keeps the time it was first made. One owed already stays.
    fn owe(&mut self, buttons: u8, keys: &[u8], grant: u64, now: u64) {
        if !self.owes() {
            self.owed_next = now + OWED_EVERY;
        }
        let (owed_buttons, owed_keys) = self.owed_all();
        let buttons = buttons & !owed_buttons;
        let mut fresh = Vec::new();
        for &code in keys {
            if !owed_keys.contains(&code) && !fresh.contains(&code) {
                fresh.push(code);
            }
        }
        if buttons == 0 && fresh.is_empty() {
            return;
        }
        let at = match self.owed.iter().position(|owing| owing.grant == grant) {
            Some(at) => at,
            None => {
                self.owed.push(Owing { grant, since: now, buttons: 0, keys: Vec::new() });
                self.owed.len() - 1
            }
        };
        self.owed[at].buttons |= buttons;
        self.owed[at].keys.extend(fresh);
    }

    /// Pressed again: no longer owed. An entry left empty goes.
    fn not_owed(&mut self, buttons: u8, code: Option<u8>) {
        for owing in &mut self.owed {
            owing.buttons &= !buttons;
            owing.keys.retain(|&owed| Some(owed) != code);
        }
        self.owed.retain(|owing| owing.buttons != 0 || !owing.keys.is_empty());
    }

    /// A try of the owed list. A read that counts finds nothing down, as the recorder took every
    /// up, so the list empties and nothing is sent.
    fn try_owed(&mut self, now: u64) {
        if !self.owes() {
            return;
        }
        self.owed_next = now + OWED_EVERY;
        if self.read_counts() {
            self.owed.clear();
        }
    }

    /// The read-backs due at a tick. What the gate holds again is left; a read that can't count
    /// puts the rest on the owed list, under the grant of the up.
    fn read_back(&mut self, now: u64) {
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.read_backs).into_iter().partition(|&(at, ..)| at <= now);
        self.read_backs = later;
        let held = self.model();
        for (_, buttons, keys, grant) in due {
            let buttons = buttons & !held.buttons;
            let keys: Vec<u8> = keys.into_iter().filter(|code| !held.keys.contains(code)).collect();
            if (buttons != 0 || !keys.is_empty()) && !self.read_counts() {
                self.owe(buttons, &keys, grant, now);
            }
        }
    }

    /// The target check before an event that presses, taps, types or scrolls, then a try of the
    /// owed list: the refusal, if any. Keys and text also wait while anything is still owed.
    fn checked(&mut self, keyboard: bool, now: u64) -> Option<Reason> {
        let found = if keyboard { self.gate.sink().keyboard } else { self.gate.sink().at };
        let (refused, blocked) = verdict(found, !keyboard, self.reach);
        if let Some(blocked) = blocked {
            self.blocked = blocked;
        }
        if refused.is_some() {
            return refused;
        }
        self.try_owed(now);
        (keyboard && self.owes()).then_some(self.owed_reason())
    }

    /// The presses' cap for `count` downs of `code`: under full a down or tap of Left Ctrl or Left
    /// Alt also needs the Ctrl and Alt cap's tokens, looked at first and taken last.
    fn spend_presses(&mut self, code: u8, count: u32, now: u64, take: bool) -> bool {
        let ctrl_alt = take && self.reach == Reach::Full && (code == LEFT_CTRL || code == LEFT_ALT);
        if ctrl_alt && !self.caps[CTRL_ALT].has(count, now) {
            return false;
        }
        if !self.spend(PRESSES, count, now, take) {
            return false;
        }
        if ctrl_alt {
            self.caps[CTRL_ALT].take(count, now);
        }
        true
    }

    fn phone_sends(&mut self, now: u64) {
        if let Some(sent) = self.phone.work(now) {
            self.packets.send(now, sent, &self.chaos, &mut self.net);
        }
    }

    /// An answer to the phone: this epoch's, and, until a stop, with the flags the check expects.
    fn send_answer(&mut self, now: u64, answer: Answer) {
        check!(self, answer.epoch == self.epoch, "an answer that is not this epoch's: {answer:?}");
        let flags = (self.stuck(now), self.blocked);
        check!(self, self.stop.seen() || (answer.stuck, answer.blocked) == flags, "the answer's flags: {answer:?}, expected stuck and blocked {flags:?}");
        self.tally.owing += u64::from(answer.stuck);
        self.answers.send(now, answer, &self.chaos, &mut self.net);
    }

    /// The helper's word on control, reliable and in order, reaches the phone later.
    fn tell(&mut self, now: u64, epoch: u16, w: u32, h: u32) {
        let at = (now + self.chaos.ctl).max(self.ctl.back().map_or(0, |&(at, ..)| at));
        self.ctl.push_back((at, epoch, w, h));
    }

    /// What Windows holds now, as the recorder kept it, and the gate's last place.
    fn model(&self) -> Model {
        let (buttons, keys) = self.gate.sink().held();
        Model { buttons, keys: keys.to_vec(), place: self.place }
    }

    /// The calls the recorder kept from `from` on.
    fn calls_from(&self, from: usize) -> Vec<Recorded> {
        self.gate.sink().calls[from..].to_vec()
    }

    /// The gate's held sets are the recorder's, and the recorder holds nothing the phone didn't
    /// hold in a packet the gate handled in this epoch.
    fn held_checks(&self) {
        let (buttons, keys) = self.gate.sink().held();
        check!(self, self.gate.held() == (buttons, keys), "the gate and the recorder hold different things: {:?} and {:?}", self.gate.held(), (buttons, keys));
        let (allowed_buttons, allowed_keys) = &self.allowed;
        let made_up = buttons & !allowed_buttons != 0 || keys.iter().any(|code| !allowed_keys.contains(code));
        check!(self, !made_up, "the recorder holds {buttons:#04x} {keys:?}, but the phone held only {:#04x} {allowed_keys:?}", allowed_buttons);
        // The owed list, until a stop: after one, nothing more is pressed, and the end checks that
        // the list empties.
        let sorted = |(buttons, mut keys): (u8, Vec<u8>)| {
            keys.sort_unstable();
            (buttons, keys)
        };
        let (owed, expected) = (sorted(self.gate.owed()), sorted(self.owed_all()));
        check!(self, self.stop.seen() || owed == expected, "the owed list: {owed:?}, expected {expected:?}");
    }

    /// One packet reaches the gate.
    fn deliver(&mut self, now: u64, sent: &Sent) {
        let packet = &sent.packet;
        let on = self.gate.is_on();
        let start = self.model();
        let from = self.gate.sink().calls.len();
        let counted = self.gate.counters().clone();
        let outcome = self.gate.handle(&sent.bytes, Duration::from_micros(now));
        let calls = self.calls_from(from);
        let token = self.caps[PACKETS].take(1, now);
        let flood = matches!(outcome, Outcome::Discarded(Discard::Flood));
        check!(self, token != flood, "the packets' cap: {outcome:?} with a token {token}");
        let same = packet.epoch == self.epoch;
        match outcome {
            Outcome::Discarded(discard) => {
                check!(self, calls.is_empty(), "a dropped packet made calls: {calls:?}");
                match discard {
                    Discard::Flood => self.tally.flood += 1,
                    Discard::Stale => {
                        check!(self, !same, "packet {} of this epoch was stale", packet.pkt);
                        self.tally.stale += 1;
                    }
                    Discard::Off => {
                        check!(self, same && !on, "packet {} was dropped as off while control was on", packet.pkt);
                        self.tally.off += 1;
                    }
                    Discard::Bad(fault) => check!(self, false, "the phone's packet was bad: {fault:?}"),
                }
            }
            Outcome::Answered(answer) => {
                check!(self, same && on, "packet {} of epoch {} was handled in epoch {}", packet.pkt, packet.epoch, self.epoch);
                self.handled(now, packet, &answer, &start, &calls, &counted, false);
                self.answered.insert((packet.epoch, packet.pkt), answer.done);
                self.send_answer(now, answer);
            }
            Outcome::Ends(Ending::Stopped, Some(answer)) => {
                check!(self, same && on && self.stop.seen(), "control ended as stopped with no stop read");
                self.tally.stop_in_packet += 1;
                self.handled(now, packet, &answer, &start, &calls, &counted, true);
                self.send_answer(now, answer);
                self.tell(now, 0, 0, 0);
            }
            Outcome::Ends(ending, answer) => check!(self, false, "control ended for no stop: {ending:?} {answer:?}"),
        }
        self.held_checks();
    }

    /// A packet the gate handled: its events and its state against what the check expects.
    #[allow(clippy::too_many_arguments)]
    fn handled(&mut self, now: u64, packet: &Packet, answer: &Answer, start: &Model, calls: &[Recorded], counted: &Counters, stopped: bool) {
        let (done, pkt) = (self.done, self.pkt);
        let last = packet.next - 1;
        check!(self, answer.epoch == self.epoch && answer.pkt == pkt.max(packet.pkt), "the answer's epoch or pkt: {answer:?}");
        check!(self, answer.done >= done, "done went back from {done} to {}", answer.done);
        // The phone forgets only what an answer confirmed, so its packets never leave a gap.
        check!(self, last <= done || packet.first() <= done + 1, "a gap: packet {} starts at {} after {done}", packet.pkt, packet.first());
        check!(self, stopped || answer.done == done.max(last), "packet {} ends at {last}, but done is {}", packet.pkt, answer.done);
        for (_, event) in packet.numbered() {
            match *event {
                Event::Button { button, down: true, .. } => self.allowed.0 |= button.bit(),
                Event::Key { code, action: KeyAction::Down } => self.allowed.1.push(code),
                _ => {}
            }
        }
        self.allowed.0 |= packet.buttons;
        self.allowed.1.extend_from_slice(&packet.keys);

        let mut model = start.clone();
        let mut want = Vec::new();
        let mut refusals = Vec::new();
        let mut complete = 0;
        for (number, event) in packet.numbered() {
            if number <= done {
                continue;
            }
            if number > answer.done {
                // The event the stop came in: what it would do, without its tokens.
                if stopped {
                    self.expect(&mut model, number, event, now, &mut want, &mut refusals, false);
                }
                break;
            }
            self.expect(&mut model, number, event, now, &mut want, &mut refusals, true);
            complete = want.len();
        }
        let mut skipped = 0;
        if packet.pkt > pkt && answer.done == last {
            skipped = self.state(&mut model, packet, now, &mut want, !stopped);
        }
        self.done = answer.done;
        self.pkt = answer.pkt;
        self.heard = now;
        self.tally.handled += 1;
        if stopped {
            let split = calls.iter().position(|recorded| recorded.after_stop).unwrap_or(calls.len());
            let before: Vec<Call> = calls[..split].iter().map(|recorded| recorded.call.clone()).collect();
            check!(self, before.len() >= complete && want.starts_with(&before), "before the stop: {before:?}, not a start of {want:?}");
            let held = match split {
                0 => start.clone(),
                _ => Model { buttons: calls[split - 1].buttons, keys: calls[split - 1].keys.clone(), place: None },
            };
            let after: Vec<Call> = calls[split..].iter().map(|recorded| recorded.call.clone()).collect();
            check!(self, after == held.release_all(), "after the stop: {after:?}, not one release of {held:?}");
            check!(self, answer.buttons == 0 && answer.keys.is_empty(), "the stop's answer holds something: {answer:?}");
            return;
        }
        let got: Vec<Call> = calls.iter().map(|recorded| recorded.call.clone()).collect();
        check!(self, got == want, "packet {} (events {}..={}): the calls {got:?}, expected {want:?}", packet.pkt, done + 1, answer.done);
        let mut keys = model.keys.clone();
        keys.sort_unstable();
        check!(self, answer.buttons == model.buttons && answer.keys == keys, "the answer's held sets: {answer:?}, expected {model:?}");
        self.place = model.place;
        let fresh: Vec<(u32, Reason)> =
            answer.refusals.iter().filter(|refusal| refusal.event > done && refusal.event <= answer.done).map(|refusal| (refusal.event, refusal.reason)).collect();
        check!(self, fresh.iter().all(|refusal| refusals.contains(refusal)), "refusals {fresh:?}, expected {refusals:?}");
        check!(self, refusals.len() > REFUSALS_MOST || refusals.iter().all(|refusal| fresh.contains(refusal)), "refusals {fresh:?}, expected {refusals:?}");
        let counters = self.gate.counters();
        for reason in Reason::ALL {
            let expected = refusals.iter().filter(|&&(_, why)| why == reason).count() as u64;
            check!(self, counters.refused(reason) - counted.refused(reason) == expected, "{reason:?} refusals counted against {expected} expected");
        }
        check!(self, counters.moves_skipped - counted.moves_skipped == skipped, "moves skipped");
        let count = |reason: Reason| refusals.iter().filter(|&&(_, why)| why == reason).count() as u64;
        self.tally.cap += count(Reason::Cap);
        self.tally.mods += count(Reason::Mods);
        self.tally.lock += count(Reason::Lock);
        self.tally.admin += count(Reason::Admin);
        self.tally.desktop += count(Reason::Desktop);
        self.tally.own += count(Reason::Own);
        self.tally.nofocus += count(Reason::NoFocus);
        self.tally.aim += count(Reason::Aim);
        self.tally.failed += count(Reason::Failed);
        self.tally.owed += count(Reason::Owed);
        self.tally.moves_skipped += skipped;
    }

    /// Takes tokens from the check's own bucket, unless `take` is off.
    fn spend(&mut self, cap: usize, count: u32, now: u64, take: bool) -> bool {
        !take || self.caps[cap].take(count, now)
    }

    /// A place on the picture, on Windows' scale.
    fn scaled(&self, x: u16, y: u16) -> (u16, u16) {
        absolute_place(x.into(), y.into(), self.w, self.h).expect("a place on the picture")
    }

    /// The calls one event makes, by the design's rules, and what it leaves held. A refusal is
    /// noted instead of calls. In order: the target check and the owed list's try, the owed rules,
    /// the cap, the aim, then the call, which may fail.
    #[allow(clippy::too_many_arguments)]
    fn expect(&mut self, model: &mut Model, number: u32, event: &Event, now: u64, want: &mut Vec<Call>, refusals: &mut Vec<(u32, Reason)>, take: bool) {
        let mut refuse = |reason| refusals.push((number, reason));
        let failing = self.gate.sink().failing;
        match *event {
            Event::Release => {
                want.extend(model.release_all());
                self.released(model, now);
                model.buttons = 0;
                model.keys.clear();
            }
            Event::Button { button, down: false, x, y } => {
                if model.buttons & button.bit() != 0 {
                    let (nx, ny) = self.scaled(x, y);
                    want.push(Call::Button { button, down: false, nx, ny });
                    model.buttons &= !button.bit();
                    model.place = Some((x, y));
                    self.after_up(button.bit(), &[], now);
                }
            }
            Event::Key { code, action: KeyAction::Up } => {
                if model.keys.contains(&code) {
                    want.push(Call::Key { code, down: false });
                    model.keys.retain(|&held| held != code);
                    self.after_up(0, &[code], now);
                }
            }
            Event::Button { button, down: true, x, y } => {
                if model.buttons & button.bit() != 0 {
                    return;
                }
                if let Some(reason) = self.checked(false, now) {
                    return refuse(reason);
                }
                // Only the primary button passes while anything is owed.
                if self.owes() && button != Button::Primary {
                    return refuse(self.owed_reason());
                }
                if !self.spend(PRESSES, 1, now, take) {
                    return refuse(Reason::Cap);
                }
                let Some((nx, ny)) = self.aimed(model, x, y, want) else {
                    return refuse(Reason::Aim);
                };
                want.push(Call::Button { button, down: true, nx, ny });
                if failing {
                    return refuse(Reason::Failed);
                }
                model.buttons |= button.bit();
                self.not_owed(button.bit(), None);
            }
            Event::Wheel { dx, dy, x, y } => {
                if let Some(reason) = self.checked(false, now) {
                    return refuse(reason);
                }
                if self.owes() {
                    return refuse(self.owed_reason());
                }
                if !self.spend(WHEEL, 1, now, take) {
                    return refuse(Reason::Cap);
                }
                let Some((nx, ny)) = self.aimed(model, x, y, want) else {
                    return refuse(Reason::Aim);
                };
                want.push(Call::Wheel { dx, dy, nx, ny });
                if failing {
                    refuse(Reason::Failed);
                }
            }
            Event::Key { code, action: KeyAction::Down } => {
                if model.keys.contains(&code) {
                    return;
                }
                check!(self, model.keys.len() < HELD_MOST, "more keys held than the wire allows");
                if let Some(reason) = self.checked(true, now) {
                    return refuse(reason);
                }
                if !self.spend_presses(code, 1, now, take) {
                    return refuse(Reason::Cap);
                }
                want.push(Call::Key { code, down: true });
                if failing {
                    return refuse(Reason::Failed);
                }
                model.keys.push(code);
                self.not_owed(0, Some(code));
            }
            Event::Key { code, action: KeyAction::Tap(count) } => {
                if let Some(reason) = self.checked(true, now) {
                    return refuse(reason);
                }
                if !self.spend_presses(code, count.into(), now, take) {
                    return refuse(Reason::Cap);
                }
                want.push(Call::Taps { code, count });
                let held = model.keys.contains(&code);
                if failing {
                    // Windows may have taken a down: a key not held is read back, or owed.
                    refuse(Reason::Failed);
                    if !held {
                        self.after_up(0, &[code], now);
                    }
                } else if held {
                    // A tap of a held modifier lets go of it with its last up.
                    model.keys.retain(|&key| key != code);
                    self.after_up(0, &[code], now);
                }
            }
            Event::Char(unit) => {
                if model.keys.contains(&LEFT_WIN) && (unit == u16::from(b'l') || unit == u16::from(b'L')) {
                    return refuse(Reason::Lock);
                }
                if let Some(reason) = self.checked(true, now) {
                    return refuse(reason);
                }
                if !self.spend(PRESSES, 1, now, take) {
                    return refuse(Reason::Cap);
                }
                want.push(Call::Char { unit, shift_held: model.keys.contains(&LEFT_SHIFT) });
                if failing {
                    refuse(Reason::Failed);
                }
            }
            Event::Text(ref text) => {
                if [LEFT_CTRL, LEFT_ALT, LEFT_WIN].iter().any(|code| model.keys.contains(code)) {
                    return refuse(Reason::Mods);
                }
                if let Some(reason) = self.checked(true, now) {
                    return refuse(reason);
                }
                let units: Vec<u16> = text.encode_utf16().collect();
                if !self.spend(TEXT, u32::try_from(units.len()).unwrap(), now, take) {
                    return refuse(Reason::Cap);
                }
                want.push(Call::Text(units));
                if failing {
                    refuse(Reason::Failed);
                }
            }
        }
    }

    /// The pointer to a click's or a wheel step's place. Its place on Windows' scale, or None when
    /// the move missed.
    fn aimed(&mut self, model: &mut Model, x: u16, y: u16, want: &mut Vec<Call>) -> Option<(u16, u16)> {
        let (nx, ny) = self.scaled(x, y);
        want.push(Call::Move { nx, ny });
        model.place = Some((x, y));
        if self.gate.sink().arrives {
            return Some((nx, ny));
        }
        self.aim_off += 1;
        None
    }

    /// Step 8 as the design gives it: the held sets matched one way, then the pointer. Says how
    /// many moves the cap skipped.
    fn state(&mut self, model: &mut Model, packet: &Packet, now: u64, want: &mut Vec<Call>, take: bool) -> u64 {
        let buttons = model.buttons & !packet.buttons;
        let keys: Vec<u8> = model.keys.iter().rev().copied().filter(|code| !packet.keys.contains(code)).collect();
        if buttons != 0 || !keys.is_empty() {
            model.buttons &= !buttons;
            model.keys.retain(|code| !keys.contains(code));
            self.after_up(buttons, &keys, now);
            want.push(Call::Release { buttons, keys });
        }
        let Some((x, y)) = packet.place else {
            return 0;
        };
        if model.place == Some((x, y)) {
            return 0;
        }
        if !self.spend(MOVES, 1, now, take) {
            return 1;
        }
        let (nx, ny) = self.scaled(x, y);
        want.push(Call::Move { nx, ny });
        model.place = Some((x, y));
        if !self.gate.sink().arrives {
            // A missed move is never refused: it is counted, and both windows are looked at for
            // the blocked flag.
            self.aim_off += 1;
            let found = [verdict(self.gate.sink().at, true, self.reach).1, verdict(self.gate.sink().keyboard, false, self.reach).1];
            if found.contains(&Some(true)) {
                self.blocked = true;
            } else if found.contains(&Some(false)) {
                self.blocked = false;
            }
        }
        0
    }

    /// The gate's timers: nothing, or one release of everything, for silence or a stop. Then the
    /// read-backs that are due, and the owed list's timed try. Neither sends anything here: the
    /// recorder took every up, so no read finds one down.
    fn tick(&mut self, now: u64) {
        self.last_tick = now;
        let on = self.gate.is_on();
        let start = self.model();
        let from = self.gate.sink().calls.len();
        let ticked = self.gate.tick();
        let calls: Vec<Call> = self.calls_from(from).into_iter().map(|recorded| recorded.call).collect();
        check!(self, ticked.given_up.is_none(), "the owed list was given up: {:?}", ticked.given_up);
        match ticked.ending {
            Some(ending) => {
                check!(self, ending == Ending::Stopped && on && self.stop.seen(), "a tick ended control: {ending:?}");
                check!(self, calls == start.release_all(), "the stop's release: {calls:?}");
                self.released(&start, now);
                self.tally.stop_at_tick += 1;
                self.tell(now, 0, 0, 0);
            }
            None => {
                let silent = on && start.holds() && now >= self.heard + micros(SILENCE);
                let release = if silent { start.release_all() } else { Vec::new() };
                check!(self, calls == release, "a tick at {now} us, heard at {}: {calls:?}, expected {release:?}", self.heard);
                if silent {
                    self.released(&start, now);
                }
                self.tally.silence += u64::from(silent);
            }
        }
        self.read_back(now);
        if self.owes() && now >= self.owed_next {
            self.try_owed(now);
        }
        if let Some(answer) = ticked.answer {
            check!(self, answer.done == self.done, "a tick's answer: {answer:?}");
            self.send_answer(now, answer);
        }
        self.held_checks();
    }

    /// A step of the PC side. After a stop nobody gives control back in a recording.
    fn pc(&mut self, now: u64, pc: Pc) {
        if self.stop.seen() {
            return;
        }
        let start = self.model();
        let from = self.gate.sink().calls.len();
        match pc {
            Pc::Suspend | Pc::End | Pc::Epoch(..) if !self.gate.is_live() => return,
            Pc::Suspend => {
                let answer = self.gate.suspend(Trigger::NotLive).expect("an answer while a grant stands");
                self.released(&start, now);
                self.send_answer(now, answer);
                self.tell(now, 0, 0, 0);
            }
            Pc::End => {
                let answer = self.gate.end(Trigger::Ended).expect("an answer while a grant stands");
                self.released(&start, now);
                self.send_answer(now, answer);
                self.tell(now, 0, 0, 0);
            }
            Pc::Epoch(w, h) => self.begin(now, self.grant, w, h),
            Pc::Grant(w, h) => self.begin(now, self.grant + 1, w, h),
        }
        let calls: Vec<Call> = self.calls_from(from).into_iter().map(|recorded| recorded.call).collect();
        check!(self, calls.is_empty() || calls == start.release_all(), "{pc:?} did more than let go of everything: {calls:?}");
        self.held_checks();
    }

    /// A new epoch: the gate releases all, begins it and tries the owed list, and the phone hears
    /// of it later. A new grant clears the blocked flag.
    fn begin(&mut self, now: u64, grant: u64, w: u32, h: u32) {
        let start = self.model();
        self.epoch += 1;
        // What was held is let go of under the grant before, as the gate releases all first.
        self.released(&start, now);
        if grant != self.grant {
            self.blocked = false;
        }
        self.grant = grant;
        (self.w, self.h) = (w, h);
        self.gate.begin(grant, Can::ALL, self.epoch, w, h).expect("the recorder's self-check passes");
        self.try_owed(now);
        self.done = 0;
        self.pkt = 0;
        self.place = None;
        self.heard = now;
        self.allowed = (0, Vec::new());
        self.tell(now, self.epoch, w, h);
    }

    /// After the stream: the silence time passes, and nothing may be held, nothing done twice,
    /// nothing but ups after a stop. With the last packet handled, every event was handled once.
    fn finish(mut self, end: u64) -> Played {
        let later = end + micros(SILENCE) + TICK_EVERY;
        self.time.set(Duration::from_micros(later));
        self.tick(later);
        let (buttons, keys) = self.gate.sink().held();
        check!(self, buttons == 0 && keys.is_empty(), "still held after the silence time: {buttons:#04x} {keys:?}");
        check!(self, self.gate.sink().ups_only_after_stop(), "a call after the stop that was not an up");
        check!(self, self.gate.sink().a_read_before_each_act(), "a call that acts with no read of the mark since the one before it");
        self.walk();
        // The troubles are over and a read counts again: nothing is owed any more.
        check!(self, self.gate.owed() == (0, Vec::new()), "still owed at the end: {:?}", self.gate.owed());
        let counters = self.gate.counters();
        check!(self, counters.bad == 0 && counters.gap == 0 && counters.stuck == 0, "{counters:?}");
        check!(self, self.stop.seen() || counters.aim_off == self.aim_off, "aim_off {}, expected {}", counters.aim_off, self.aim_off);
        self.tally.aim_off += counters.aim_off;
        if let Some(last) = &self.phone.last {
            if let Some(&done) = self.answered.get(&(last.epoch, last.pkt)) {
                check!(self, done == last.next - 1, "the last packet ends at {}, but done is {done}", last.next - 1);
                self.tally.whole += 1;
            }
        }
        self.tally.runs += 1;
        self.tally.stops += u64::from(self.stop.seen());
        self.tally.phone_refused += self.phone.refused;
        let reads = self.stop.reads();
        let calls = std::mem::take(&mut self.gate.sink_mut().calls);
        Played { tally: self.tally, reads, calls }
    }

    /// Every call in order: never a down of what is held, never an up or a release of what is
    /// not, and the recorder's held sets after each call as the calls make them. Ups never fail.
    fn walk(&self) {
        let mut buttons = 0u8;
        let mut keys: Vec<u8> = Vec::new();
        for (index, recorded) in self.gate.sink().calls.iter().enumerate() {
            match recorded.call {
                // A down that failed holds nothing; the troubles make some.
                Call::Button { button, down: true, .. } => {
                    check!(self, buttons & button.bit() == 0, "call {index}: a down of a button held");
                    if !recorded.failed {
                        buttons |= button.bit();
                    }
                }
                Call::Button { button, down: false, .. } => {
                    check!(self, buttons & button.bit() != 0, "call {index}: an up of a button not held");
                    buttons &= !button.bit();
                }
                Call::Key { code, down: true } => {
                    check!(self, !keys.contains(&code), "call {index}: a down of a key held");
                    if !recorded.failed {
                        keys.push(code);
                    }
                }
                Call::Key { code, down: false } => {
                    check!(self, keys.contains(&code), "call {index}: an up of a key not held");
                    keys.retain(|&held| held != code);
                }
                Call::Release { buttons: up, keys: ref free } => {
                    let held = up & !buttons == 0 && free.iter().all(|code| keys.contains(code));
                    check!(self, held && (up != 0 || !free.is_empty()), "call {index}: a release of what was not held");
                    buttons &= !up;
                    keys.retain(|code| !free.contains(code));
                }
                // A tap ends with its up, unless it failed.
                Call::Taps { code, .. } if !recorded.failed => keys.retain(|&held| held != code),
                _ => {}
            }
            check!(self, recorded.buttons == buttons && recorded.keys == keys, "call {index}: the recorder's held sets");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::input::caps::Cap;
    use crate::input::sink::InputSink;
    use crate::input::wire::Refusal;

    fn answer(epoch: u16, ans: u32, done: u32) -> Answer {
        Answer { epoch, ans, done, ..Answer::default() }
    }

    /// The phone's events, oldest first.
    fn events(phone: &Phone) -> Vec<Event> {
        phone.unconfirmed.iter().map(|(_, event, _)| event.clone()).collect()
    }

    fn tap(code: u8, count: u8) -> Event {
        Event::Key { code, action: KeyAction::Tap(count) }
    }

    #[test]
    fn the_seeded_numbers_repeat_for_a_seed_and_differ_between_seeds() {
        let take = |seed| {
            let mut numbers = Seeded::new(seed);
            (0..100).map(|_| numbers.next()).collect::<Vec<u64>>()
        };
        assert_eq!(take(7), take(7));
        assert_ne!(take(7), take(8));
        assert_ne!(Seeded::new(0).next(), 0);
        let mut numbers = Seeded::new(1);
        let mut seen = [0u32; 10];
        for _ in 0..10_000 {
            seen[usize::try_from(numbers.below(10)).unwrap()] += 1;
        }
        assert!(seen.iter().all(|&count| (800..1200).contains(&count)), "{seen:?}");
        assert!((0..1000).all(|_| !numbers.chance(0) && numbers.chance(100)));
        assert!((0..1000).all(|_| (3..=5).contains(&numbers.between(3, 5))));
    }

    #[test]
    fn a_calm_way_brings_each_message_once_in_order_after_its_latency() {
        let calm = Chaos { latency: 5_000, ..Chaos::default() };
        let mut net = Seeded::new(1);
        let mut way = Way::new();
        for n in 0..20u64 {
            way.send(n * 1_000, n, &calm, &mut net);
        }
        assert!(way.take(5_999).is_some_and(|(at, n)| (at, n) == (5_000, 0)));
        assert!(way.take(5_999).is_none());
        let mut got = Vec::new();
        while let Some(at) = way.next() {
            got.push(way.take(at).unwrap());
        }
        assert_eq!(got, (1..20).map(|n| (n * 1_000 + 5_000, n)).collect::<Vec<_>>());
        assert!(way.is_empty());
    }

    #[test]
    fn a_bad_way_loses_repeats_holds_back_and_delays_as_its_chaos_says() {
        let bad = Chaos { loss: 30, reorder: 8, hold: 50, repeat: 3, again: 50, late: 5, latency: 2_000, ctl: 0 };
        let mut net = Seeded::new(3);
        let mut way = Way::new();
        for n in 0..2_000u64 {
            way.send(n * 10_000, n, &bad, &mut net);
        }
        let mut got = Vec::new();
        while let Some(at) = way.next() {
            got.push(way.take(at).unwrap());
        }
        let distinct: BTreeSet<u64> = got.iter().map(|&(_, n)| n).collect();
        // A message is lost when every copy is: 30 % of those sent once, fewer of the others.
        assert!(distinct.len() > 1_500 && distinct.len() < 1_800, "{}", distinct.len());
        assert!(got.len() > distinct.len(), "some came more than once");
        assert!(got.windows(2).any(|pair| pair[1].1 < pair[0].1), "some were passed");
        let late = |at: u64, n: u64| at >= n * 10_000 + 200_000;
        assert!(got.iter().any(|&(at, n)| late(at, n)), "some came late");
        // Held back by at most 8 steps of 8 ms, and a repeat by under 30 ms more, unless late.
        assert!(got.iter().filter(|&&(at, n)| !late(at, n)).all(|&(at, n)| at < n * 10_000 + 2_000 + 64_000 + 30_000));
    }

    #[test]
    fn a_press_goes_at_once_and_again_every_33_ms_until_answered_then_the_heartbeat_holds_it() {
        let mut phone = Phone::on(1, 1920, 1080);
        phone.act(0, &Act::Press(Button::Primary, 500, 500));
        let first = phone.work(0).expect("at once");
        let press = Event::Button { button: Button::Primary, down: true, x: 959, y: 539 };
        assert_eq!(first.packet.events, [press.clone()]);
        assert_eq!((first.packet.pkt, first.packet.next, first.packet.buttons, first.packet.place), (1, 2, 1, Some((959, 539))));
        assert_eq!(first.bytes, write_packet(&first.packet));
        assert_eq!(phone.due(1), Some(33_000));
        assert!(phone.work(32_999).is_none());
        let again = phone.work(33_000).expect("again");
        assert_eq!((again.packet.pkt, again.packet.events.clone()), (2, vec![press]));
        phone.hear(&Answer { buttons: 1, ..answer(1, 1, 1) });
        assert!(phone.unconfirmed.is_empty());
        assert_eq!(phone.due(33_001), Some(133_000));
        let beat = phone.work(133_000).expect("a heartbeat");
        assert!(beat.packet.events.is_empty());
        assert_eq!(beat.packet.buttons, 1);
    }

    #[test]
    fn new_input_stays_within_48_events_and_900_bytes_and_ups_always_go() {
        let mut phone = Phone::on(1, 1920, 1080);
        phone.act(0, &Act::Press(Button::Primary, 10, 10));
        for _ in 0..60 {
            phone.act(0, &Act::Tap(ENTER, 1));
        }
        assert_eq!((phone.unconfirmed.len(), phone.refused), (48, 13));
        phone.act(0, &Act::Lift(Button::Primary, 10, 10));
        phone.act(0, &Act::Rel);
        assert_eq!(phone.unconfirmed.len(), 50);
        let sent = phone.work(0).expect("at once");
        assert_eq!(sent.packet.events.len(), 50);

        let mut bytes = Phone::on(1, 1920, 1080);
        for _ in 0..8 {
            bytes.issue(Event::Text("x".repeat(110)), 0);
        }
        // 8 events of 112 bytes: 896.
        assert!(bytes.room(&Event::Char(0x61)));
        assert!(!bytes.room(&Event::Wheel { dx: 0, dy: 120, x: 0, y: 0 }));
    }

    #[test]
    fn after_a_second_with_no_answer_one_packet_goes_every_100_ms_and_new_input_is_refused() {
        let mut phone = Phone::on(1, 1920, 1080);
        phone.act(0, &Act::Hold(LEFT_SHIFT));
        let mut sent = Vec::new();
        let mut now = 0;
        while now <= 1_500_000 {
            if phone.work(now).is_some() {
                sent.push(now);
            }
            now = phone.due(now + 1).expect("something to send");
        }
        assert_eq!(sent[..3], [0, 33_000, 66_000]);
        for pair in sent.windows(2) {
            let gap = if pair[0] + RESEND < UNANSWERED { RESEND } else { UNANSWERED_EVERY };
            assert_eq!(pair[1] - pair[0], gap, "{sent:?}");
        }
        phone.act(1_500_000, &Act::Tap(ENTER, 1));
        assert_eq!(phone.refused, 1);
        phone.act(1_500_000, &Act::Free(LEFT_SHIFT));
        assert_eq!(events(&phone).len(), 2);
        phone.hear(&answer(1, 1, 0));
        assert!(!phone.unanswered(1_500_000));
        phone.act(1_500_000, &Act::Tap(ENTER, 1));
        assert_eq!(events(&phone).len(), 3);
    }

    #[test]
    fn a_last_packet_with_nothing_after_it_whose_answer_is_lost_makes_nothing_unanswered() {
        // The end of a Pad stroke: a move alone, nothing held, nothing unconfirmed.
        let mut phone = Phone::on(1, 1920, 1080);
        phone.act(0, &Act::Move(500, 500));
        assert!(phone.work(0).is_some());
        assert_eq!(phone.due(1), None, "no packet goes to ask");
        assert!(!phone.unanswered(2_000_000));
        phone.act(2_000_000, &Act::Tap(ENTER, 1));
        assert_eq!(phone.refused, 0);
    }

    #[test]
    fn when_all_is_confirmed_the_phone_lets_go_of_what_the_newest_answer_lacks() {
        let mut phone = Phone::on(1, 1920, 1080);
        phone.act(0, &Act::Hold(LEFT_CTRL));
        phone.act(0, &Act::Press(Button::Primary, 1, 1));
        phone.work(0);
        // The newest answer holds nothing: the helper let go itself. An older one comes late.
        phone.hear(&answer(1, 3, 2));
        phone.hear(&Answer { buttons: 1, keys: vec![LEFT_CTRL], ..answer(1, 2, 2) });
        assert!(!phone.holds() && phone.unconfirmed.is_empty());
        // Not all confirmed: nothing is let go.
        phone.act(10, &Act::Hold(LEFT_ALT));
        phone.act(10, &Act::Hold(LEFT_CTRL));
        phone.hear(&answer(1, 4, 3));
        assert_eq!(phone.keys, [LEFT_ALT, LEFT_CTRL]);
        // Another epoch's answer changes nothing.
        phone.hear(&answer(2, 9, 9));
        assert_eq!(events(&phone).len(), 1);
    }

    #[test]
    fn a_new_epoch_starts_clean_and_epoch_0_sends_nothing() {
        let mut phone = Phone::on(1, 1920, 1080);
        phone.act(0, &Act::Press(Button::Primary, 1, 1));
        phone.work(0);
        phone.control(0, 0, 0);
        phone.act(5, &Act::Lift(Button::Primary, 1, 1));
        phone.act(5, &Act::Rel);
        assert!(phone.work(5).is_none() && phone.due(5).is_none());
        phone.control(2, 1280, 720);
        assert_eq!((phone.next, phone.pkt, phone.holds(), phone.unconfirmed.len()), (1, 0, false, 0));
        phone.act(10, &Act::Move(1000, 1000));
        let sent = phone.work(10).expect("the move");
        assert_eq!((sent.packet.epoch, sent.packet.pkt, sent.packet.place), (2, 1, Some((1279, 719))));
        assert!(sent.packet.events.is_empty());
    }

    #[test]
    fn the_wheel_goes_at_most_every_10_ms_and_adds_up_the_steps_between() {
        let mut phone = Phone::on(1, 1920, 1080);
        for (at, dy) in [(0, 100), (3_000, 200), (6_000, 300), (9_000, 500)] {
            phone.act(at, &Act::Wheel(0, dy, 500, 500));
            phone.work(at);
        }
        assert_eq!(phone.due(9_001), Some(10_000));
        phone.work(10_000);
        phone.act(12_000, &Act::Wheel(0, 50, 500, 500));
        assert_eq!(phone.due(12_001), Some(20_000));
        phone.work(20_000);
        let steps: Vec<i16> = events(&phone).iter().map(|event| if let Event::Wheel { dy, .. } = event { *dy } else { 0 }).collect();
        assert_eq!(steps, [100, 1000, 50]);
    }

    #[test]
    fn the_wheel_carries_one_events_worth_at_most_and_drops_the_rest() {
        let mut phone = Phone::on(1, 1920, 1080);
        // A flick faster than the pace: 4,500 down in the 10 ms after a step went.
        phone.act(0, &Act::Wheel(0, 300, 500, 500));
        for at in [1_000, 2_000, 3_000, 4_000, 5_000] {
            phone.act(at, &Act::Wheel(0, 900, 500, 500));
        }
        phone.work(10_000);
        // The fingers stopped: nothing scrolls on.
        assert!(phone.wheel.is_none() && phone.pace_due().is_none(), "{:?}", phone.wheel);
        // Each way on its own, and both signs.
        phone.act(20_000, &Act::Wheel(-1_000, 100, 500, 500));
        phone.act(21_000, &Act::Wheel(-1_000, -50, 500, 500));
        phone.act(22_000, &Act::Wheel(-1_000, 0, 500, 500));
        phone.work(30_000);
        assert!(phone.wheel.is_none(), "{:?}", phone.wheel);
        let steps: Vec<(i16, i16)> = events(&phone).iter().filter_map(|event| if let Event::Wheel { dx, dy, .. } = event { Some((*dx, *dy)) } else { None }).collect();
        assert_eq!(steps, [(0, 300), (0, 1200), (-1000, 100), (-1200, -50)]);
    }

    #[test]
    fn release_all_drops_what_waits_and_is_not_issued_again_while_unconfirmed() {
        let mut phone = Phone::on(1, 1920, 1080);
        // Shift locked, a long change waiting for its pace, and Enter behind it.
        phone.act(0, &Act::Hold(LEFT_SHIFT));
        phone.act(0, &Act::Change(0, String::leak("\u{b7}".repeat(250))));
        phone.act(0, &Act::Tap(ENTER, 1));
        phone.act(50_000, &Act::Rel);
        // A second one while the first is still the newest unconfirmed event: not issued.
        phone.act(60_000, &Act::Rel);
        let shift = |action| Event::Key { code: LEFT_SHIFT, action };
        let issued = [shift(KeyAction::Down), Event::Text("\u{b7}".repeat(60)), Event::Release];
        assert_eq!(events(&phone), issued);
        assert!(phone.queue.is_empty() && !phone.holds());
        // Nothing that waited goes later.
        for at in [100_000, 200_000, 300_000] {
            phone.work(at);
        }
        assert_eq!(events(&phone), issued);

        // A wheel step waiting for its pace is dropped too.
        let mut wheel = Phone::on(1, 1920, 1080);
        wheel.act(0, &Act::Wheel(0, 120, 500, 500));
        wheel.act(3_000, &Act::Wheel(0, 240, 500, 500));
        wheel.act(4_000, &Act::Rel);
        wheel.work(10_000);
        assert_eq!(events(&wheel), [Event::Wheel { dx: 0, dy: 120, x: 959, y: 539 }, Event::Release]);
        // Once it is confirmed, or anything is issued after it, a new one goes.
        wheel.hear(&answer(1, 1, 2));
        for act in [Act::Rel, Act::Tap(ENTER, 1), Act::Rel, Act::Rel] {
            wheel.act(20_000, &act);
        }
        assert_eq!(events(&wheel), [Event::Release, tap(ENTER, 1), Event::Release]);
    }

    #[test]
    fn backspaces_then_text_keep_their_paces_and_enter_and_tab_are_taps() {
        let mut phone = Phone::on(1, 1920, 1080);
        phone.act(0, &Act::Change(70, "open\tthe\npod"));
        phone.work(0);
        assert_eq!(events(&phone), [tap(BACKSPACE, 32)]);
        phone.hear(&answer(1, 1, 1));
        assert_eq!(phone.due(1), Some(BACK_EVERY));
        phone.work(BACK_EVERY);
        let text = |text: &str| Event::Text(text.to_string());
        assert_eq!(events(&phone), [tap(BACKSPACE, 32), tap(BACKSPACE, 6), text("open"), tap(TAB, 1), text("the"), tap(ENTER, 1), text("pod")]);

        // 250 two-byte characters: 60 to an event for the 120 bytes, and 100 units in any 100 ms.
        let mut long = Phone::on(1, 1920, 1080);
        long.act(0, &Act::Change(0, String::leak("\u{b7}".repeat(250))));
        let mut times = Vec::new();
        let mut now = 0;
        while now < 500_000 {
            long.work(now);
            times.extend(std::iter::repeat_n(now, long.unconfirmed.len() - times.len()));
            now = long.due(now + 1).unwrap();
        }
        let lengths: Vec<usize> = events(&long).iter().map(|event| if let Event::Text(text) = event { text.chars().count() } else { 0 }).collect();
        assert_eq!(lengths, [60, 60, 60, 60, 10]);
        assert_eq!(times, [0, 100_000, 200_000, 300_000, 300_000]);
    }

    #[test]
    fn a_refusal_stops_what_is_left_of_its_change() {
        let mut phone = Phone::on(1, 1920, 1080);
        phone.act(0, &Act::Change(70, "hello world"));
        phone.work(0);
        phone.hear(&Answer { refusals: vec![Refusal { event: 1, reason: Reason::Cap }], ..answer(1, 1, 1) });
        assert!(phone.queue.is_empty());
        assert_eq!(phone.due(1), None);
        // Another change goes on.
        phone.act(10, &Act::Change(0, "hello"));
        assert_eq!(events(&phone), [Event::Text("hello".to_string())]);
    }

    #[test]
    fn move_only_packets_go_at_most_once_a_frame() {
        let mut phone = Phone::on(1, 1920, 1080);
        let mut sent = Vec::new();
        for step in 0..40u64 {
            let at = step * 4_000;
            phone.act(at, &Act::Move(u16::try_from(step * 10).unwrap(), 500));
            if phone.work(at).is_some() {
                sent.push(at);
            }
        }
        assert_eq!(sent, (0..10).map(|n| n * FRAME).collect::<Vec<_>>());
    }

    #[test]
    fn a_chord_goes_in_one_packet_downs_then_the_key_then_ups() {
        let mut phone = Phone::on(1, 1920, 1080);
        for act in [Act::Hold(LEFT_CTRL), Act::Char('z'), Act::Free(LEFT_CTRL)] {
            phone.act(0, &act);
        }
        let sent = phone.work(0).expect("at once");
        let ctrl = |action| Event::Key { code: LEFT_CTRL, action };
        assert_eq!(sent.packet.events, [ctrl(KeyAction::Down), Event::Char(0x7a), ctrl(KeyAction::Up)]);
        assert!(sent.packet.keys.is_empty());
        assert!(phone.work(0).is_none());
    }

    #[test]
    fn a_key_or_a_click_waits_behind_text_waiting_for_its_pace() {
        let mut phone = Phone::on(1, 1920, 1080);
        // 250 two-byte characters: 60 go now, the rest wait for their pace. A click, Enter and a
        // chord come in the same handler, and wait behind them.
        phone.act(0, &Act::Change(0, String::leak("\u{b7}".repeat(250))));
        let behind = [
            Act::Press(Button::Primary, 500, 500),
            Act::Lift(Button::Primary, 500, 500),
            Act::Tap(ENTER, 1),
            Act::Hold(LEFT_CTRL),
            Act::Char('z'),
            Act::Free(LEFT_CTRL),
        ];
        for act in &behind {
            phone.act(0, act);
        }
        let text = |count: usize| Event::Text("\u{b7}".repeat(count));
        let first = phone.work(0).expect("at once");
        assert_eq!(first.packet.events, [text(60)]);
        // The place is the pointer's state and goes at once. A button counts as held only once its
        // down is issued.
        assert_eq!((first.packet.place, first.packet.buttons), (Some((959, 539)), 0));
        assert_eq!(phone.pace_due(), Some(100_000));
        for at in [100_000, 200_000] {
            phone.work(at);
            assert_eq!(events(&phone).last(), Some(&text(60)), "at {at} us only text goes");
        }
        phone.work(300_000);
        let press = |down| Event::Button { button: Button::Primary, down, x: 959, y: 539 };
        let ctrl = |action| Event::Key { code: LEFT_CTRL, action };
        let issued = [text(60), text(60), text(60), text(60), text(10), press(true), press(false), tap(ENTER, 1), ctrl(KeyAction::Down), Event::Char(0x7a), ctrl(KeyAction::Up)];
        assert_eq!(events(&phone), issued);
        assert!(phone.queue.is_empty() && !phone.holds());

        // A key that comes while a wheel step waits for its pace waits behind it too.
        let mut wheel = Phone::on(1, 1920, 1080);
        wheel.act(0, &Act::Wheel(0, 120, 500, 500));
        wheel.act(3_000, &Act::Wheel(0, 240, 500, 500));
        wheel.act(4_000, &Act::Tap(ENTER, 1));
        assert_eq!(events(&wheel).len(), 1);
        wheel.work(10_000);
        let step = |dy| Event::Wheel { dx: 0, dy, x: 959, y: 539 };
        assert_eq!(events(&wheel), [step(120), step(240), tap(ENTER, 1)]);
    }

    #[test]
    fn each_seeds_chaos_stays_in_the_designs_ranges() {
        let mut pick = Seeded::new(11);
        for _ in 0..1_000 {
            let chaos = Chaos::pick(&mut pick);
            assert!(chaos.loss <= 30 && chaos.reorder <= 8 && chaos.repeat <= 3, "{chaos:?}");
            assert!(chaos.hold <= 50 && chaos.again <= 50 && chaos.late <= 5, "{chaos:?}");
            assert!((1_000..=20_000).contains(&chaos.latency) && (10_000..=400_000).contains(&chaos.ctl), "{chaos:?}");
        }
    }

    #[test]
    fn the_recordings_hold_only_the_fixed_phrases_and_places_on_the_picture() {
        let mut typed = String::new();
        let mut backspaces = 0;
        for recording in recordings() {
            assert!(recording.steps.windows(2).all(|pair| pair[0].0 <= pair[1].0), "{} is in order", recording.name);
            assert!(recording.steps.last().is_some_and(|&(at, _)| at < 8_000), "{} is short", recording.name);
            for (_, what) in &recording.steps {
                let What::Phone(acts) = what else { continue };
                for act in acts {
                    match *act {
                        Act::Move(x, y) | Act::Press(_, x, y) | Act::Lift(_, x, y) | Act::Wheel(_, _, x, y) => {
                            assert!(x <= 1000 && y <= 1000, "{} places {act:?}", recording.name);
                        }
                        Act::Change(back, text) => {
                            let copied = text.chars().all(|character| character == '\u{b7}');
                            // A paste is the fixed phrases line by line.
                            let fixed = text.split('\n').all(|line| PHRASES.iter().any(|phrase| phrase.contains(line)));
                            assert!(copied || fixed, "{text:?} is not of the fixed phrases");
                            if recording.name == "phrases" {
                                typed.push_str(text);
                                backspaces += u32::from(back == 1 && text.is_empty());
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        for phrase in PHRASES {
            assert!(typed.contains(phrase), "{phrase:?} is typed whole");
        }
        assert_eq!(backspaces, 5);
    }

    /// The time of a recording's last step, in microseconds.
    fn last_step(recording: &Recording) -> u64 {
        recording.steps.last().map_or(0, |&(at, _)| at * 1_000)
    }

    /// Plays a recording with every seed and checks what the runs saw in all.
    fn fuzz(recording: &Recording) -> Tally {
        fuzz_at(recording, Reach::Normal)
    }

    /// As `fuzz`, with every epoch at `reach`.
    fn fuzz_at(recording: &Recording, reach: Reach) -> Tally {
        let mut tally = Tally::default();
        for seed in 1..=SEEDS {
            let mut pick = Seeded::new(seed ^ 0x5eed_c4a0_5000_0000);
            let chaos = Chaos::pick(&mut pick);
            let troubles = troubles(&mut pick, last_step(recording), reach);
            let free = Run::at(recording, seed, chaos, troubles.clone(), None, reach).play();
            tally.add(&free.tally);
            if free.reads > 0 && pick.chance(STOPS) {
                let at = pick.below(free.reads);
                let stopped = Run::at(recording, seed, chaos, troubles, Some(at), reach).play();
                assert_eq!(stopped.tally.stops, 1, "{} seed {seed}: the stop at read {at} was never read", recording.name);
                tally.add(&stopped.tally);
            }
        }
        assert!(tally.runs > SEEDS && tally.stops > SEEDS / 5, "{}: {tally:?}", recording.name);
        // The troubles: about half the runs, and the refusals, the owed list and the failed calls
        // they bring. Under full nothing is refused `admin`, and no `owed` under normal.
        assert!(tally.troubled > tally.runs / 3, "{}: {tally:?}", recording.name);
        let admin = match reach {
            Reach::Normal => tally.admin > 0 && tally.owed == 0,
            Reach::Full => tally.admin == 0,
        };
        assert!(admin && tally.desktop > 0 && tally.own > 0 && tally.failed > 0, "{}: {tally:?}", recording.name);
        assert!(tally.owing > 0, "{}: something was owed: {tally:?}", recording.name);
        assert_eq!(tally.stops, tally.stop_in_packet + tally.stop_at_tick, "{}: {tally:?}", recording.name);
        assert!(tally.stop_in_packet > 0 && tally.stop_at_tick > 0, "{}: stops both in packets and between them: {tally:?}", recording.name);
        assert!(tally.whole > SEEDS / 2, "{}: the last packet came through in most runs: {tally:?}", recording.name);
        assert!(tally.silence > 0, "{}: {tally:?}", recording.name);
        tally
    }

    #[test]
    fn the_pattern_under_500_seeds_leaves_nothing_held_and_nothing_done_twice() {
        let tally = fuzz(&pattern());
        assert!(tally.aim > 0 && tally.aim_off > 0, "{tally:?}");
    }

    #[test]
    fn gestures_under_500_seeds_leave_nothing_held_and_nothing_done_twice() {
        let tally = fuzz(&gestures());
        assert!(tally.cap > 0, "the key row's repeat meets the cap: {tally:?}");
        assert!(tally.aim > 0 && tally.nofocus > 0, "{tally:?}");
    }

    #[test]
    fn the_fixed_phrases_under_500_seeds_leave_nothing_held_and_nothing_done_twice() {
        let tally = fuzz(&phrases());
        assert!(tally.lock > 0 && tally.mods > 0, "{tally:?}");
        assert!(tally.nofocus > 0, "{tally:?}");
    }

    #[test]
    fn the_pc_changes_under_500_seeds_leave_nothing_held_and_nothing_done_twice() {
        let tally = fuzz(&changes());
        assert!(tally.stale > 0 && tally.off > 0, "{tally:?}");
        assert!(tally.aim > 0 && tally.nofocus > 0, "{tally:?}");
    }

    #[test]
    fn on_a_calm_network_the_keys_recording_keeps_its_order_and_rel_drops_the_rest() {
        let recording = keys();
        let calm = Chaos { latency: 5_000, ctl: 50_000, ..Chaos::default() };
        let played = Run::new(&recording, 1, calm, Vec::new(), None).play();
        let calls: Vec<Call> = played.calls.into_iter().map(|recorded| recorded.call).collect();
        let char_key = |c: u8, shift_held: bool| Call::Char { unit: u16::from(c), shift_held };
        let at = |call: Call| calls.iter().position(|made| *made == call);
        // Shift stays down past the chip's chord.
        let a = at(char_key(b'a', true)).expect("a with Shift down");
        let b = at(char_key(b'b', true)).expect("b with Shift still down");
        assert!(calls[a..b].contains(&Call::Taps { code: ESCAPE, count: 1 }));
        // What went as text, Enter as a line break: the paste whole, then the Compose line and its
        // Enter, then the chord that came behind them.
        let typed = |calls: &[Call]| -> String {
            calls
                .iter()
                .map(|call| match call {
                    Call::Text(units) => String::from_utf16(units).unwrap(),
                    Call::Taps { code: ENTER, count } => "\n".repeat(usize::from(*count)),
                    _ => String::new(),
                })
                .collect()
        };
        let s = at(char_key(b's', false)).expect("the chord behind the Compose line");
        assert_eq!(typed(&calls[..s]), format!("{}{}\n", paste(), PHRASES[5]));
        // Win with l never reaches the PC.
        assert!(at(char_key(b'l', false)).is_none());
        // The second paste: only its first pace went before the rel dropped the rest.
        let rest = typed(&calls[s..]);
        assert!(!rest.is_empty() && rest.len() < paste().len() && paste().starts_with(&rest), "{} of 300 went", rest.len());
    }

    #[test]
    fn the_keys_under_500_seeds_leave_nothing_held_and_nothing_done_twice() {
        let tally = fuzz(&keys());
        assert!(tally.lock > 0, "Win with l is refused: {tally:?}");
        assert!(tally.nofocus > 0, "{tally:?}");
    }

    #[test]
    fn the_troubles_cover_every_kind_and_are_over_before_the_stream_ends() {
        // Under normal: five places, five keyboards, two reads, misses and failing. Under full the
        // secure desktop the thread stands on is a sixth place and keyboard, and a third read.
        for (reach, every) in [(Reach::Normal, 5 + 5 + 2 + 2), (Reach::Full, 6 + 6 + 3 + 2)] {
            let mut pick = Seeded::new(5);
            let mut none = 0;
            let mut kinds = BTreeSet::new();
            for _ in 0..1_000 {
                let troubles = troubles(&mut pick, 6_000_000, reach);
                none += u32::from(troubles.is_empty());
                assert!(troubles.len() <= 4);
                for trouble in troubles {
                    assert!(trouble.from < 6_000_000 && trouble.from < trouble.to && trouble.to <= 6_000_000 + TROUBLES_END, "{trouble:?}");
                    assert!(trouble.to <= 6_000_000 + SETTLE, "over before the stream ends: {trouble:?}");
                    kinds.insert(format!("{:?}", trouble.upset));
                }
            }
            assert!((400..600).contains(&none), "{none}");
            assert_eq!(kinds.len(), every, "{reach:?} {kinds:?}");
            assert_eq!(kinds.iter().any(|kind| kind.contains("Secure")), reach == Reach::Full, "{kinds:?}");
        }
    }

    /// The fuzz under full reach: an admin window, a level that can't be told and the desktop the
    /// thread stands on take input, nothing is refused `admin`, the refusals while owed say `owed`,
    /// and the Ctrl and Alt cap holds; nothing held, nothing done twice.
    #[test]
    fn the_fuzzed_replays_hold_under_full() {
        let mut all = Tally::default();
        for recording in [pattern(), gestures(), phrases(), changes(), keys()] {
            let tally = fuzz_at(&recording, Reach::Full);
            all.add(&tally);
        }
        assert!(all.owed > 0, "something waited while owed: {all:?}");
        assert!(all.cap > 0 && all.nofocus > 0 && all.lock > 0, "{all:?}");
    }

    #[test]
    fn the_troubles_set_the_recorders_answers_while_they_last_and_a_later_one_wins() {
        let recording = pattern();
        let troubles = vec![
            Trouble { from: 100, to: 300, upset: Upset::At(Found::Admin) },
            Trouble { from: 200, to: 400, upset: Upset::At(Found::Own) },
            Trouble { from: 200, to: 400, upset: Upset::Readable(Readable::Admin) },
            Trouble { from: 250, to: 260, upset: Upset::Failing },
            Trouble { from: 0, to: 100, upset: Upset::Misses },
        ];
        let mut run = Run::new(&recording, 1, Chaos::default(), troubles, None);
        let mut seen = |now| {
            run.upset(now);
            let sink = run.gate.sink();
            (sink.at, sink.keyboard, sink.readable, sink.arrives, sink.failing)
        };
        assert_eq!(seen(0), (Found::Normal, Found::Normal, Readable::Yes, false, false));
        assert_eq!(seen(150), (Found::Admin, Found::Normal, Readable::Yes, true, false));
        assert_eq!(seen(255), (Found::Own, Found::Normal, Readable::Admin, true, true));
        assert_eq!(seen(400), (Found::Normal, Found::Normal, Readable::Yes, true, false));
    }

    #[test]
    fn a_seed_plays_the_same_every_time() {
        let recording = changes();
        let mut pick = Seeded::new(41);
        let chaos = Chaos::pick(&mut pick);
        let mut troubled = Vec::new();
        while troubled.is_empty() {
            troubled = troubles(&mut pick, last_step(&recording), Reach::Normal);
        }
        let first = Run::new(&recording, 41, chaos, troubled.clone(), None).play();
        let again = Run::new(&recording, 41, chaos, troubled, None).play();
        assert_eq!((first.reads, &first.calls), (again.reads, &again.calls));
        assert!(!first.calls.is_empty());
    }

    #[test]
    #[should_panic(expected = "the gate and the recorder hold different things")]
    fn the_checks_catch_a_press_the_gate_did_not_make() {
        let recording = pattern();
        let calm = Chaos { latency: 5_000, ctl: 50_000, ..Chaos::default() };
        let mut run = Run::new(&recording, 1, calm, Vec::new(), None);
        run.gate.sink_mut().button(Button::Primary, true, 0, 0).unwrap();
        run.play();
    }

    #[test]
    #[should_panic(expected = "the owed list")]
    fn the_checks_catch_an_owed_list_the_rules_dont_make() {
        let recording = pattern();
        let calm = Chaos { latency: 5_000, ctl: 50_000, ..Chaos::default() };
        let mut run = Run::new(&recording, 1, calm, Vec::new(), None);
        // The check owes an up the gate never owed, with no try of its own for a while.
        run.owed = vec![Owing { grant: 1, since: 0, buttons: Button::Middle.bit(), keys: Vec::new() }];
        run.owed_next = u64::MAX;
        run.play();
    }

    #[test]
    fn the_checks_own_numbers_for_release_all_are_the_gates() {
        assert_eq!(Duration::from_micros(READ_BACK), crate::input::gate::READ_BACK);
        assert_eq!(Duration::from_micros(OWED_EVERY), crate::input::gate::OWED_EVERY);
    }

    #[test]
    fn the_checks_own_buckets_keep_the_designs_table() {
        let mut wheel = Tokens::full(TABLE[WHEEL]);
        assert!((0..30).all(|_| wheel.take(1, 0)));
        assert!(!wheel.take(1, 0));
        // 120 a second: one more every 8,333 1/3 us.
        assert!(!wheel.take(1, 8_333));
        assert!(wheel.take(1, 8_334));
        let mut text = Tokens::full(TABLE[TEXT]);
        assert!(!text.take(2_001, 0) && text.take(2_000, 0));
        // The gate's caps keep the same table, in the same order.
        assert_eq!(Cap::ALL.map(|cap| (cap.rate(), cap.size())), TABLE);
        assert_eq!(Cap::ALL[PACKETS..=MOVES], [Cap::Packets, Cap::Moves]);
        assert_eq!(Cap::ALL[PRESSES], Cap::Presses);
        assert_eq!(Cap::ALL[CTRL_ALT], Cap::CtrlAlt);
        // Six Ctrl or Alt presses at once, then one every 1/6 s; a look takes none.
        let mut ctrl_alt = Tokens::full(TABLE[CTRL_ALT]);
        assert!(ctrl_alt.has(6, 0) && ctrl_alt.has(6, 0));
        assert!(ctrl_alt.take(6, 0) && !ctrl_alt.has(1, 0));
        assert!(!ctrl_alt.has(1, 166_666) && ctrl_alt.has(1, 166_667));
        assert_eq!(Duration::from_micros(OWED_QUIET), crate::input::gate::OWED_QUIET);
    }

    #[test]
    fn the_key_table_agrees_with_the_harness() {
        let code = |name| crate::input::keys::by_name(name).unwrap().code;
        assert_eq!((code("Escape"), code("Tab"), code("Enter"), code("Backspace")), (ESCAPE, TAB, ENTER, BACKSPACE));
        assert_eq!(code("ArrowDown"), ARROW_DOWN);
    }
}
