//! The `inp` channel's two messages: the phone's packet, read strictly, and the helper's answer.
//! Design: "The input channel" in docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//! Little-endian, like the `fast` packet. The phone's packet is type 2 and the answer type 3, so a
//! `fast` pointer packet (type 1) is never taken for either. Pure: bytes in, values out.

use std::time::Duration;

use super::keys;

pub const PACKET_TYPE: u8 = 2;
pub const ANSWER_TYPE: u8 = 3;
/// Both messages' version.
pub const VERSION: u8 = 1;
/// The packet's fixed part, before the held keys.
pub const PACKET_HEAD: usize = 20;
/// The largest packet: one datagram. Proof 1 may change it.
pub const PACKET_MOST: usize = 1000;
/// Events in one packet.
pub const EVENTS_MOST: usize = 64;
/// Held keys on the wire. Only the four modifiers can be held, so a good packet names at most 4.
pub const HELD_MOST: usize = 8;
/// Bytes of text in one event.
pub const TEXT_MOST: usize = 120;
/// Taps in one key event.
pub const TAPS_MOST: u8 = 32;
/// The wheel in one event, each way: 10 notches of 120.
pub const WHEEL_MOST: i16 = 1200;
/// The answer's fixed part, before the held keys.
pub const ANSWER_HEAD: usize = 28;
/// Refusal records in one answer: the newest, at most this many.
pub const REFUSALS_MOST: usize = 8;
/// The largest answer: 76 bytes.
pub const ANSWER_MOST: usize = ANSWER_HEAD + HELD_MOST + 5 * REFUSALS_MOST;
/// The top of `proc`: that long or longer.
pub const TOOK_MOST: u16 = 65_535;

/// The bits `buttons` may hold, in the packet and in the answer.
const BUTTON_BITS: u8 = 0x07;
/// The packet's flag bit 0, `pos`: `x` and `y` hold a place.
const POS: u8 = 0x01;
/// The answer's flag bits 1 and 2.
const STUCK: u8 = 0x02;
const BLOCKED: u8 = 0x04;

/// A mouse button, by its number on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Primary,
    Secondary,
    Middle,
}

impl Button {
    pub const ALL: [Button; 3] = [Button::Primary, Button::Secondary, Button::Middle];

    /// The button's number on the wire: 0, 1 or 2.
    pub const fn number(self) -> u8 {
        match self {
            Button::Primary => 0,
            Button::Secondary => 1,
            Button::Middle => 2,
        }
    }

    /// Its bit in `buttons`.
    pub const fn bit(self) -> u8 {
        1 << self.number()
    }

    /// The button with this number, if there is one.
    pub fn from_number(number: u8) -> Option<Button> {
        Button::ALL.get(usize::from(number)).copied()
    }
}

/// What a key event does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// Let go. Only one of the four modifiers.
    Up,
    /// Press and hold. Only one of the four modifiers.
    Down,
    /// Down then up, 1 to 32 times. Any key in the table.
    Tap(u8),
}

/// One event, as the phone sends it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A mouse button, down or up, at this place (`btn`, kind 1).
    Button { button: Button, down: bool, x: u16, y: u16 },
    /// A named key from the key table (`key`, kind 2).
    Key { code: u8, action: KeyAction },
    /// The key that makes this UTF-16 unit, pressed and released, for shortcuts (`chr`, kind 3).
    Char(u16),
    /// The wheel in fine steps, 120 a notch, at this place. Above 0 is up and right (`whl`, kind 4).
    Wheel { dx: i16, dy: i16, x: u16, y: u16 },
    /// Typed characters (`txt`, kind 5).
    Text(String),
    /// Release all (`rel`, kind 6).
    Release,
}

/// A phone's packet that read well.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub epoch: u16,
    /// The packet's number: 1 for the first of the epoch, then +1.
    pub pkt: u32,
    /// The number the phone's next new event will get.
    pub next: u32,
    /// The pointer's place in desktop pixels, when the packet holds one (`pos`).
    pub place: Option<(u16, u16)>,
    /// The held buttons' bits: bit 0 primary, bit 1 secondary, bit 2 middle.
    pub buttons: u8,
    /// The held keys' codes, lowest first. Only the four modifiers.
    pub keys: Vec<u8>,
    /// Every event the phone has had no answer for, oldest first.
    pub events: Vec<Event>,
}

impl Packet {
    /// The first event's number: `next` - `n`.
    pub fn first(&self) -> u32 {
        self.next.saturating_sub(u32::try_from(self.events.len()).unwrap_or(u32::MAX))
    }

    /// The events with their numbers, oldest first.
    pub fn numbered(&self) -> impl Iterator<Item = (u32, &Event)> {
        let first = self.first();
        self.events.iter().zip(0u32..).map(move |(event, i)| (first.wrapping_add(i), event))
    }
}

/// Why a packet was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropped {
    /// Its epoch is not the current one, older or newer. Never counted as bad, whatever the rest holds.
    Stale,
    /// Bad: dropped whole and counted.
    Bad(Fault),
}

/// The first fault the reader finds in a bad packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Under 20 or over 1,000 bytes, not type 2, or not version 1.
    Frame,
    /// Packet number 0, a button bit or a flag bit that must be 0, or `next` not above `n`.
    Header,
    /// A place off the picture, or a place without `pos`.
    Place,
    /// More than 8 held keys, or a held key that isn't a modifier, out of order or there twice.
    Keys,
    /// More than 64 events, or an event of no known kind or with a field past its limits.
    Events,
    /// The bytes end inside a part of the packet, or go on past its last event.
    Length,
}

impl Fault {
    pub const ALL: [Fault; 6] = [Fault::Frame, Fault::Header, Fault::Place, Fault::Keys, Fault::Events, Fault::Length];

    /// Its name in the shared vectors.
    pub const fn name(self) -> &'static str {
        match self {
            Fault::Frame => "frame",
            Fault::Header => "header",
            Fault::Place => "place",
            Fault::Keys => "keys",
            Fault::Events => "events",
            Fault::Length => "length",
        }
    }
}

/// Reads a phone's packet against the current epoch and the picture's size, `w` by `h` desktop
/// pixels. Strict: anything off is a bad packet. The order: the frame; then the epoch, before the
/// shape, so a packet from another epoch is stale and never bad; the packet number and the button
/// and flag bits; the place; the counts of held keys and events; `next` above `n`; the held keys;
/// each event in turn, its bytes, its fields and its place; and last, bytes left over.
pub fn read_packet(bytes: &[u8], epoch: u16, w: u32, h: u32) -> Result<Packet, Dropped> {
    if bytes.len() < PACKET_HEAD || bytes.len() > PACKET_MOST || bytes[0] != PACKET_TYPE || bytes[1] != VERSION {
        return bad(Fault::Frame);
    }
    let mut reader = Reader { bytes, at: 2 };
    if reader.u16()? != epoch {
        return Err(Dropped::Stale);
    }
    let pkt = reader.u32()?;
    let next = reader.u32()?;
    let (x, y) = (reader.u16()?, reader.u16()?);
    let [buttons, flags, kn, n] = reader.array::<4>()?;
    if pkt == 0 || buttons & !BUTTON_BITS != 0 || flags & !POS != 0 {
        return bad(Fault::Header);
    }
    let on_picture = |x: u16, y: u16| u32::from(x) < w && u32::from(y) < h;
    let pos = flags & POS != 0;
    // Without pos there is no place, and both numbers are 0.
    let placed = if pos { on_picture(x, y) } else { x == 0 && y == 0 };
    if !placed {
        return bad(Fault::Place);
    }
    let (kn, n) = (usize::from(kn), usize::from(n));
    if kn > HELD_MOST {
        return bad(Fault::Keys);
    }
    if n > EVENTS_MOST {
        return bad(Fault::Events);
    }
    if u64::from(next) <= n as u64 {
        return bad(Fault::Header);
    }
    let held = reader.take(kn)?.to_vec();
    if !held.iter().all(|&code| keys::is_modifier(code)) || !held.windows(2).all(|pair| pair[0] < pair[1]) {
        return bad(Fault::Keys);
    }
    let events = (0..n).map(|_| read_event(&mut reader, &on_picture)).collect::<Result<Vec<_>, _>>()?;
    if reader.at != bytes.len() {
        return bad(Fault::Length);
    }
    Ok(Packet { epoch, pkt, next, place: pos.then_some((x, y)), buttons, keys: held, events })
}

/// One event, kind byte first. All of an event's bytes are taken before its fields are judged, so
/// an event cut short is always a length fault.
fn read_event(reader: &mut Reader<'_>, on_picture: &impl Fn(u16, u16) -> bool) -> Result<Event, Dropped> {
    match reader.u8()? {
        1 => {
            let [button, action] = reader.array::<2>()?;
            let (x, y) = (reader.u16()?, reader.u16()?);
            let (Some(button), 0..=1) = (Button::from_number(button), action) else {
                return bad(Fault::Events);
            };
            if !on_picture(x, y) {
                return bad(Fault::Place);
            }
            Ok(Event::Button { button, down: action == 1, x, y })
        }
        2 => {
            let [code, action, count] = reader.array::<3>()?;
            let action = match (action, count) {
                (0, 1) if keys::is_modifier(code) => KeyAction::Up,
                (1, 1) if keys::is_modifier(code) => KeyAction::Down,
                (2, 1..=TAPS_MOST) if keys::by_code(code).is_some() => KeyAction::Tap(count),
                _ => return bad(Fault::Events),
            };
            Ok(Event::Key { code, action })
        }
        3 => {
            let unit = reader.u16()?;
            if !unit_allowed(unit) {
                return bad(Fault::Events);
            }
            Ok(Event::Char(unit))
        }
        4 => {
            let (dx, dy) = (reader.i16()?, reader.i16()?);
            let (x, y) = (reader.u16()?, reader.u16()?);
            let within = |step: i16| (-WHEEL_MOST..=WHEEL_MOST).contains(&step);
            if !within(dx) || !within(dy) || (dx == 0 && dy == 0) {
                return bad(Fault::Events);
            }
            if !on_picture(x, y) {
                return bad(Fault::Place);
            }
            Ok(Event::Wheel { dx, dy, x, y })
        }
        5 => {
            let len = usize::from(reader.u8()?);
            if !(1..=TEXT_MOST).contains(&len) {
                return bad(Fault::Events);
            }
            let Ok(text) = std::str::from_utf8(reader.take(len)?) else {
                return bad(Fault::Events);
            };
            if !text.chars().all(char_allowed) {
                return bad(Fault::Events);
            }
            Ok(Event::Text(text.to_string()))
        }
        6 => Ok(Event::Release),
        _ => bad(Fault::Events),
    }
}

fn bad<T>(fault: Fault) -> Result<T, Dropped> {
    Err(Dropped::Bad(fault))
}

/// A UTF-16 unit a `chr` event may carry: not a surrogate, not below U+0020, not U+007F to U+009F.
fn unit_allowed(unit: u16) -> bool {
    unit >= 0x20 && !(0x7f..=0x9f).contains(&unit) && !(0xd800..=0xdfff).contains(&unit)
}

/// A character a `txt` event may carry: not below U+0020, not U+007F to U+009F.
fn char_allowed(character: char) -> bool {
    character >= ' ' && !('\u{7f}'..='\u{9f}').contains(&character)
}

/// Takes a packet's bytes in order. Running out is a length fault.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Dropped> {
        let rest = &self.bytes[self.at..];
        if count > rest.len() {
            return bad(Fault::Length);
        }
        self.at += count;
        Ok(&rest[..count])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Dropped> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, Dropped> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, Dropped> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn i16(&mut self) -> Result<i16, Dropped> {
        Ok(i16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32, Dropped> {
        Ok(u32::from_le_bytes(self.array()?))
    }
}

/// Why an event wasn't applied. Each keeps its number on the wire. 3 is kept free.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reason {
    /// The grant doesn't allow this kind.
    Grant,
    /// Over a rate cap.
    Cap,
    /// The target window runs as admin, or a wheel step or a secondary or middle button came while
    /// a release is still owed.
    Admin,
    /// Windows is not showing the normal desktop.
    Desktop,
    /// The target is one of the helper's own windows.
    Own,
    /// The PC's keyboard layout has no key for this character.
    NoKey,
    /// Three buttons or eight keys are held already.
    Full,
    /// Text while Ctrl, Alt or Win is held.
    Mods,
    /// The pointer did not arrive where the click was aimed.
    Aim,
    /// No window has the keyboard.
    NoFocus,
    /// Win with L.
    Lock,
    /// Windows took fewer events than were sent.
    Failed,
    /// Under `full` reach: a key, text, a wheel step or a secondary or middle button came while a
    /// release is still owed. Under `normal` that is `admin`, as in stage 2.
    Owed,
    /// A press, a key, a wheel step or text in the quiet time after control came back: half a
    /// second from the first good packet after the phone's app was away.
    Wait,
}

impl Reason {
    pub const ALL: [Reason; 14] = [
        Reason::Grant,
        Reason::Cap,
        Reason::Admin,
        Reason::Desktop,
        Reason::Own,
        Reason::NoKey,
        Reason::Full,
        Reason::Mods,
        Reason::Aim,
        Reason::NoFocus,
        Reason::Lock,
        Reason::Failed,
        Reason::Owed,
        Reason::Wait,
    ];

    /// The reason's number on the wire.
    pub const fn number(self) -> u8 {
        match self {
            Reason::Grant => 1,
            Reason::Cap => 2,
            Reason::Admin => 4,
            Reason::Desktop => 5,
            Reason::Own => 6,
            Reason::NoKey => 7,
            Reason::Full => 8,
            Reason::Mods => 9,
            Reason::Aim => 10,
            Reason::NoFocus => 11,
            Reason::Lock => 12,
            Reason::Failed => 13,
            Reason::Owed => 14,
            Reason::Wait => 15,
        }
    }

    /// The design's name for it.
    pub const fn name(self) -> &'static str {
        match self {
            Reason::Grant => "grant",
            Reason::Cap => "cap",
            Reason::Admin => "admin",
            Reason::Desktop => "desktop",
            Reason::Own => "own",
            Reason::NoKey => "nokey",
            Reason::Full => "full",
            Reason::Mods => "mods",
            Reason::Aim => "aim",
            Reason::NoFocus => "nofocus",
            Reason::Lock => "lock",
            Reason::Failed => "failed",
            Reason::Owed => "owed",
            Reason::Wait => "wait",
        }
    }

    /// The reason with this number, if the helper has one. None for 3.
    pub fn from_number(number: u8) -> Option<Reason> {
        Reason::ALL.into_iter().find(|reason| reason.number() == number)
    }
}

/// One refusal record: the event's number, and why it wasn't applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub event: u32,
    pub reason: Reason,
}

/// The helper's answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// The helper's current epoch.
    pub epoch: u16,
    /// The answer's number: 1 for the first of the epoch, then +1.
    pub ans: u32,
    /// The highest packet number handled in this epoch. 0: none.
    pub pkt: u32,
    /// The number of the last event handled, applied or refused. 0: none.
    pub done: u32,
    /// The helper's clock when it finished with that packet, in 1/90,000 s, the low 32 bits.
    pub t: u32,
    /// From that packet's arrival to the end of its handling, in units of 10 microseconds. The
    /// wire calls it `proc`. 0 in an answer nobody asked for.
    pub took: u16,
    /// The buttons the helper holds, as bits.
    pub buttons: u8,
    /// A release is still owed, or didn't take.
    pub stuck: bool,
    /// The newest target check found an admin window or another desktop.
    pub blocked: bool,
    /// The keys the helper holds.
    pub keys: Vec<u8>,
    /// The newest refusal records of the last second, oldest first.
    pub refusals: Vec<Refusal>,
}

/// The answer's bytes, at most 76. Flag bit 0, flag bits 3 to 7 and the two zero bytes are always
/// 0. The gate gives keys lowest first and none twice, at most 8 of them, at most 8 refusals and
/// only the three button bits: anything else is its fault, and stops a build with debug checks,
/// as every test program is. A build without them still keeps to the wire: the keys sorted, none
/// twice, the lowest 8; the newest 8 refusals; the three button bits.
pub fn write_answer(answer: &Answer) -> Vec<u8> {
    debug_assert!(
        answer.keys.windows(2).all(|pair| pair[0] < pair[1])
            && answer.keys.len() <= HELD_MOST
            && answer.refusals.len() <= REFUSALS_MOST
            && answer.buttons & !BUTTON_BITS == 0,
        "an answer past the wire's rules: {answer:?}"
    );
    let mut keys = answer.keys.clone();
    keys.sort_unstable();
    keys.dedup();
    keys.truncate(HELD_MOST);
    let refusals = &answer.refusals[answer.refusals.len().saturating_sub(REFUSALS_MOST)..];
    let flags = (if answer.stuck { STUCK } else { 0 }) | (if answer.blocked { BLOCKED } else { 0 });
    let mut out = Vec::with_capacity(ANSWER_HEAD + keys.len() + 5 * refusals.len());
    out.extend([ANSWER_TYPE, VERSION]);
    out.extend(answer.epoch.to_le_bytes());
    out.extend(answer.ans.to_le_bytes());
    out.extend(answer.pkt.to_le_bytes());
    out.extend(answer.done.to_le_bytes());
    out.extend(answer.t.to_le_bytes());
    out.extend(answer.took.to_le_bytes());
    // Both counts are at most 8 here.
    out.extend([answer.buttons & BUTTON_BITS, flags, keys.len() as u8, refusals.len() as u8, 0, 0]);
    out.extend(&keys);
    for refusal in refusals {
        out.extend(refusal.event.to_le_bytes());
        out.push(refusal.reason.number());
    }
    out
}

/// A handling time in the unit of `proc`, 10 microseconds, with 65,535 for that long or longer.
pub fn took_units(took: Duration) -> u16 {
    u16::try_from(took.as_micros() / 10).unwrap_or(TOOK_MOST)
}

/// A packet's bytes, as the page's `buildInp` makes them. For tests only: the helper never sends
/// one. Fields are written as they are, so a test can make a bad packet with it too.
#[cfg(test)]
pub(crate) fn write_packet(packet: &Packet) -> Vec<u8> {
    let (x, y) = packet.place.unwrap_or((0, 0));
    let mut out = vec![PACKET_TYPE, VERSION];
    out.extend(packet.epoch.to_le_bytes());
    out.extend(packet.pkt.to_le_bytes());
    out.extend(packet.next.to_le_bytes());
    out.extend(x.to_le_bytes());
    out.extend(y.to_le_bytes());
    let count = |length: usize| u8::try_from(length).unwrap_or(u8::MAX);
    out.extend([packet.buttons, u8::from(packet.place.is_some()), count(packet.keys.len()), count(packet.events.len())]);
    out.extend(&packet.keys);
    for event in &packet.events {
        match event {
            Event::Button { button, down, x, y } => {
                out.extend([1, button.number(), u8::from(*down)]);
                out.extend(x.to_le_bytes());
                out.extend(y.to_le_bytes());
            }
            Event::Key { code, action } => {
                let (action, count) = match action {
                    KeyAction::Up => (0, 1),
                    KeyAction::Down => (1, 1),
                    KeyAction::Tap(count) => (2, *count),
                };
                out.extend([2, *code, action, count]);
            }
            Event::Char(unit) => {
                out.push(3);
                out.extend(unit.to_le_bytes());
            }
            Event::Wheel { dx, dy, x, y } => {
                out.push(4);
                out.extend(dx.to_le_bytes());
                out.extend(dy.to_le_bytes());
                out.extend(x.to_le_bytes());
                out.extend(y.to_le_bytes());
            }
            Event::Text(text) => {
                out.extend([5, count(text.len())]);
                out.extend(text.as_bytes());
            }
            Event::Release => out.push(6),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// The shared vectors, which the page's tests and wake/tools/screen-vectors.mjs read too.
    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../screen-vectors.json")).unwrap()
    }

    /// Bytes from hex digits. Test data only.
    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
    }

    fn list<'a>(vectors: &'a Value, name: &str) -> &'a Vec<Value> {
        vectors["inp"][name].as_array().unwrap()
    }

    /// A whole-number field of a vectors entry, in the type it has on the wire.
    fn field<T: TryFrom<i64>>(value: &Value, name: &str) -> T {
        let number = value[name].as_i64().unwrap_or_else(|| panic!("no {name} in {value}"));
        T::try_from(number).unwrap_or_else(|_| panic!("{name} {number} doesn't fit"))
    }

    fn why(entry: &Value) -> &str {
        entry["why"].as_str().unwrap()
    }

    /// The picture an entry is read against.
    fn size(entry: &Value) -> (u32, u32) {
        (field(entry, "w"), field(entry, "h"))
    }

    /// An event from the vectors' `reads`.
    fn event_of(event: &Value) -> Event {
        match event["kind"].as_str().unwrap() {
            "btn" => {
                let action: u8 = field(event, "action");
                assert!(action <= 1, "{event}");
                let button = Button::from_number(field(event, "button")).unwrap();
                Event::Button { button, down: action == 1, x: field(event, "x"), y: field(event, "y") }
            }
            "key" => {
                let count: u8 = field(event, "count");
                let action = match field::<u8>(event, "action") {
                    0 => KeyAction::Up,
                    1 => KeyAction::Down,
                    2 => KeyAction::Tap(count),
                    other => panic!("no key action {other}"),
                };
                if action != KeyAction::Tap(count) {
                    assert_eq!(count, 1, "{event}");
                }
                Event::Key { code: field(event, "code"), action }
            }
            "chr" => Event::Char(field(event, "unit")),
            "whl" => Event::Wheel { dx: field(event, "dx"), dy: field(event, "dy"), x: field(event, "x"), y: field(event, "y") },
            "txt" => Event::Text(event["text"].as_str().unwrap().to_string()),
            "rel" => Event::Release,
            other => panic!("no event kind {other}"),
        }
    }

    /// A packet from the vectors' `reads`. Without `pos`, the place there is 0, 0.
    fn packet_of(reads: &Value) -> Packet {
        let pos = reads["pos"].as_bool().unwrap();
        let place: (u16, u16) = (field(reads, "x"), field(reads, "y"));
        if !pos {
            assert_eq!(place, (0, 0), "{reads}");
        }
        Packet {
            epoch: field(reads, "epoch"),
            pkt: field(reads, "pkt"),
            next: field(reads, "next"),
            place: pos.then_some(place),
            buttons: field(reads, "buttons"),
            keys: reads["keys"].as_array().unwrap().iter().map(|code| u8::try_from(code.as_u64().unwrap()).unwrap()).collect(),
            events: reads["events"].as_array().unwrap().iter().map(event_of).collect(),
        }
    }

    /// An answer from the vectors' `reads`. None when a reason is one the helper doesn't have (3).
    fn answer_of(reads: &Value) -> Option<Answer> {
        let refusals = reads["refusals"].as_array().unwrap().iter();
        let refusals = refusals
            .map(|refusal| Some(Refusal { event: field(refusal, "event"), reason: Reason::from_number(field(refusal, "reason"))? }))
            .collect::<Option<Vec<_>>>()?;
        Some(Answer {
            epoch: field(reads, "epoch"),
            ans: field(reads, "ans"),
            pkt: field(reads, "pkt"),
            done: field(reads, "done"),
            t: field(reads, "t"),
            took: field(reads, "proc"),
            buttons: field(reads, "buttons"),
            stuck: reads["stuck"].as_bool().unwrap(),
            blocked: reads["blocked"].as_bool().unwrap(),
            keys: reads["keys"].as_array().unwrap().iter().map(|code| u8::try_from(code.as_u64().unwrap()).unwrap()).collect(),
            refusals,
        })
    }

    fn fault_named(name: &str) -> Fault {
        Fault::ALL.into_iter().find(|fault| fault.name() == name).unwrap_or_else(|| panic!("no fault {name}"))
    }

    /// The epoch written in a packet's bytes, or 1 when it is too short to hold one.
    fn own_epoch(bytes: &[u8]) -> u16 {
        if bytes.len() >= 4 { u16::from_le_bytes([bytes[2], bytes[3]]) } else { 1 }
    }

    /// A packet of epoch 1, packet 1, with no place, holding `keys` and `events`.
    fn plain(keys: Vec<u8>, events: Vec<Event>) -> Packet {
        let next = u32::try_from(events.len()).unwrap() + 1;
        Packet { epoch: 1, pkt: 1, next, place: None, buttons: 0, keys, events }
    }

    /// Reads bytes against epoch 1 on a 1920 by 1080 picture, keeping only whether they read.
    fn reads(bytes: &[u8]) -> Result<(), Dropped> {
        read_packet(bytes, 1, 1920, 1080).map(|_| ())
    }

    const BAD_EVENTS: Result<(), Dropped> = Err(Dropped::Bad(Fault::Events));

    #[test]
    fn the_shared_good_packets_read_as_their_reads_and_write_back() {
        let vectors = vectors();
        let packets = list(&vectors, "packets");
        assert!(packets.len() >= 20);
        for entry in packets {
            let bytes = hex(entry["hex"].as_str().unwrap());
            let expected = packet_of(&entry["reads"]);
            let (w, h) = size(entry);
            assert_eq!(read_packet(&bytes, expected.epoch, w, h), Ok(expected.clone()), "{}", why(entry));
            assert_eq!(write_packet(&expected), bytes, "{}", why(entry));
        }
    }

    #[test]
    fn the_shared_bad_packets_are_refused_each_for_its_own_fault() {
        let vectors = vectors();
        let bad = list(&vectors, "badPackets");
        assert!(bad.len() >= 40);
        for entry in bad {
            let bytes = hex(entry["hex"].as_str().unwrap());
            let (w, h) = size(entry);
            let fault = fault_named(entry["fault"].as_str().unwrap());
            assert_eq!(read_packet(&bytes, own_epoch(&bytes), w, h), Err(Dropped::Bad(fault)), "{}", why(entry));
        }
        for fault in Fault::ALL {
            assert!(bad.iter().any(|entry| entry["fault"].as_str() == Some(fault.name())), "{fault:?}");
        }
    }

    #[test]
    fn the_epoch_comes_before_the_shape_so_a_packet_from_another_epoch_is_stale_never_bad() {
        let vectors = vectors();
        for entry in list(&vectors, "badPackets").iter().chain(list(&vectors, "packets")) {
            let bytes = hex(entry["hex"].as_str().unwrap());
            let (w, h) = size(entry);
            let own = own_epoch(&bytes);
            if entry["fault"].as_str() == Some("frame") {
                for epoch in [0, own, own.wrapping_add(1), u16::MAX] {
                    assert_eq!(read_packet(&bytes, epoch, w, h), Err(Dropped::Bad(Fault::Frame)), "{}", why(entry));
                }
            } else {
                for epoch in [own.wrapping_add(1), own.wrapping_sub(1)] {
                    assert_eq!(read_packet(&bytes, epoch, w, h), Err(Dropped::Stale), "{}", why(entry));
                }
            }
        }
        // A size change mid-drag: the old epoch's place is past the new, smaller picture.
        let old = write_packet(&Packet { place: Some((1900, 1000)), ..plain(vec![], vec![]) });
        assert_eq!(read_packet(&old, 2, 1280, 720), Err(Dropped::Stale));
    }

    #[test]
    fn a_good_packet_cut_short_at_any_byte_or_with_a_byte_more_is_refused() {
        let vectors = vectors();
        for entry in list(&vectors, "packets") {
            let bytes = hex(entry["hex"].as_str().unwrap());
            let (w, h) = size(entry);
            let epoch = own_epoch(&bytes);
            for end in 0..bytes.len() {
                let fault = if end < PACKET_HEAD { Fault::Frame } else { Fault::Length };
                assert_eq!(read_packet(&bytes[..end], epoch, w, h), Err(Dropped::Bad(fault)), "{} cut to {end}", why(entry));
            }
            let mut longer = bytes.clone();
            longer.push(0);
            let fault = if longer.len() > PACKET_MOST { Fault::Frame } else { Fault::Length };
            assert_eq!(read_packet(&longer, epoch, w, h), Err(Dropped::Bad(fault)), "{} and a byte more", why(entry));
        }
    }

    #[test]
    fn worked_example_1_a_tap() {
        let bytes = hex("020101000700000003000000c0031c0200010002010001c0031c02010000c0031c02");
        assert_eq!(bytes.len(), 34);
        let at = |down| Event::Button { button: Button::Primary, down, x: 960, y: 540 };
        let packet = read_packet(&bytes, 1, 1920, 1080).unwrap();
        let expected =
            Packet { epoch: 1, pkt: 7, next: 3, place: Some((960, 540)), buttons: 0, keys: vec![], events: vec![at(true), at(false)] };
        assert_eq!(packet, expected);
        assert_eq!(packet.numbered().map(|(number, _)| number).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn worked_example_2_a_heartbeat_in_a_drag_with_shift_locked() {
        let bytes = hex("02010300010100000d0000007f073704010101002a");
        assert_eq!(bytes.len(), 21);
        let packet = read_packet(&bytes, 3, 1920, 1080).unwrap();
        let expected = Packet {
            epoch: 3,
            pkt: 257,
            next: 13,
            place: Some((1919, 1079)),
            buttons: Button::Primary.bit(),
            keys: vec![keys::LEFT_SHIFT],
            events: vec![],
        };
        assert_eq!(packet, expected);
        assert_eq!((packet.first(), packet.numbered().count()), (13, 0));
    }

    #[test]
    fn worked_example_3_the_paste_chip_then_typing_and_the_event_numbers() {
        let bytes = hex("020103002c010000110000006400c80000010004021d0101037600021d000105036ec3a9");
        assert_eq!(bytes.len(), 36);
        let packet = read_packet(&bytes, 3, 1920, 1080).unwrap();
        let events = vec![
            Event::Key { code: keys::LEFT_CTRL, action: KeyAction::Down },
            Event::Char(0x76),
            Event::Key { code: keys::LEFT_CTRL, action: KeyAction::Up },
            Event::Text("n\u{e9}".to_string()),
        ];
        assert_eq!(packet, Packet { epoch: 3, pkt: 300, next: 17, place: Some((100, 200)), buttons: 0, keys: vec![], events });
        assert_eq!(packet.numbered().map(|(number, _)| number).collect::<Vec<_>>(), [13, 14, 15, 16]);
    }

    #[test]
    fn the_last_event_numbers_never_overflow() {
        let packet = Packet { next: u32::MAX, ..plain(vec![], vec![Event::Release, Event::Release]) };
        assert_eq!(packet.numbered().map(|(number, _)| number).collect::<Vec<_>>(), [u32::MAX - 2, u32::MAX - 1]);
    }

    #[test]
    fn only_the_four_modifiers_go_down_up_or_are_held_while_any_key_in_the_table_taps() {
        for code in 0..=255u8 {
            let modifier = keys::is_modifier(code);
            let known = keys::by_code(code).is_some();
            for action in [KeyAction::Down, KeyAction::Up] {
                let read = reads(&write_packet(&plain(vec![], vec![Event::Key { code, action }])));
                assert_eq!(read, if modifier { Ok(()) } else { BAD_EVENTS }, "{code:#04x} {action:?}");
            }
            for count in [1, TAPS_MOST] {
                let read = reads(&write_packet(&plain(vec![], vec![Event::Key { code, action: KeyAction::Tap(count) }])));
                assert_eq!(read, if known { Ok(()) } else { BAD_EVENTS }, "{code:#04x} tapped {count}");
            }
            let held = reads(&write_packet(&plain(vec![code], vec![])));
            assert_eq!(held, if modifier { Ok(()) } else { Err(Dropped::Bad(Fault::Keys)) }, "{code:#04x} held");
        }
    }

    #[test]
    fn held_keys_are_modifiers_lowest_first_none_twice() {
        let held = |codes: Vec<u8>| reads(&write_packet(&plain(codes, vec![])));
        assert_eq!(held(keys::MODIFIERS.to_vec()), Ok(()));
        assert_eq!(held(vec![keys::LEFT_WIN]), Ok(()));
        let bad_keys = Err(Dropped::Bad(Fault::Keys));
        assert_eq!(held(vec![keys::LEFT_SHIFT, keys::LEFT_CTRL]), bad_keys);
        assert_eq!(held(vec![keys::LEFT_CTRL, keys::LEFT_CTRL]), bad_keys);
        let mut five = keys::MODIFIERS.to_vec();
        five.push(keys::LEFT_WIN);
        assert_eq!(held(five), bad_keys);
        assert_eq!(held(vec![keys::BACKSPACE]), bad_keys);
        assert_eq!(held(vec![0x01, 0x0e, 0x0f, 0x1c, 0x1d, 0x2a, 0x38, 0x39, 0xdb]), bad_keys);
    }

    #[test]
    fn a_character_key_is_any_unit_but_a_surrogate_or_a_control_character() {
        for unit in 0..=u16::MAX {
            let allowed = !(unit < 0x20 || (0x7f..=0x9f).contains(&unit) || (0xd800..=0xdfff).contains(&unit));
            let read = reads(&write_packet(&plain(vec![], vec![Event::Char(unit)])));
            assert_eq!(read, if allowed { Ok(()) } else { BAD_EVENTS }, "U+{unit:04X}");
        }
    }

    #[test]
    fn text_has_no_control_character_and_1_to_120_bytes() {
        let text = |text: &str| reads(&write_packet(&plain(vec![], vec![Event::Text(text.to_string())])));
        for point in (0..=0x2ff).chain([0xd7ff, 0xe000, 0xfffd, 0xffff, 0x1_0000, 0x1_f5a5, 0x10_ffff]) {
            let allowed = point >= 0x20 && !(0x7f..=0x9f).contains(&point);
            let character = char::from_u32(point).unwrap().to_string();
            assert_eq!(text(&character), if allowed { Ok(()) } else { BAD_EVENTS }, "U+{point:04X}");
        }
        assert_eq!(text(&"a".repeat(TEXT_MOST)), Ok(()));
        assert_eq!(text(&"\u{753b}".repeat(TEXT_MOST / 3)), Ok(()));
        assert_eq!(text(&"a".repeat(TEXT_MOST + 1)), BAD_EVENTS);
        assert_eq!(text(""), BAD_EVENTS);
    }

    #[test]
    fn taps_and_the_wheel_at_and_past_their_limits() {
        let tap = |count| reads(&write_packet(&plain(vec![], vec![Event::Key { code: keys::BACKSPACE, action: KeyAction::Tap(count) }])));
        assert_eq!((tap(1), tap(TAPS_MOST)), (Ok(()), Ok(())));
        for count in [0, TAPS_MOST + 1, u8::MAX] {
            assert_eq!(tap(count), BAD_EVENTS, "{count}");
        }
        // A down or an up carries a count of exactly 1.
        let mut down_twice = write_packet(&plain(vec![], vec![Event::Key { code: keys::LEFT_CTRL, action: KeyAction::Down }]));
        *down_twice.last_mut().unwrap() = 2;
        assert_eq!(reads(&down_twice), BAD_EVENTS);

        let wheel = |dx, dy| reads(&write_packet(&plain(vec![], vec![Event::Wheel { dx, dy, x: 0, y: 0 }])));
        for (dx, dy) in [(WHEEL_MOST, 0), (-WHEEL_MOST, 0), (0, WHEEL_MOST), (0, -WHEEL_MOST), (1, 0), (-WHEEL_MOST, WHEEL_MOST)] {
            assert_eq!(wheel(dx, dy), Ok(()), "{dx}, {dy}");
        }
        for (dx, dy) in [(0, 0), (WHEEL_MOST + 1, 0), (-WHEEL_MOST - 1, 0), (0, WHEEL_MOST + 1), (0, i16::MIN), (i16::MAX, 1)] {
            assert_eq!(wheel(dx, dy), BAD_EVENTS, "{dx}, {dy}");
        }
    }

    #[test]
    fn at_most_64_events_and_1000_bytes() {
        assert_eq!(reads(&write_packet(&plain(vec![], vec![Event::Release; EVENTS_MOST]))), Ok(()));
        assert_eq!(reads(&write_packet(&plain(vec![], vec![Event::Release; EVENTS_MOST + 1]))), BAD_EVENTS);
        // 20 + 8 * 122 + 4 = 1,000 bytes: eight full texts and an Enter tap.
        let mut events = vec![Event::Text("a".repeat(TEXT_MOST)); 8];
        events.push(Event::Key { code: 0x1c, action: KeyAction::Tap(1) });
        let most = write_packet(&plain(vec![], events.clone()));
        assert_eq!((most.len(), reads(&most)), (PACKET_MOST, Ok(())));
        events.push(Event::Release);
        let over = write_packet(&plain(vec![], events));
        assert_eq!((over.len(), reads(&over)), (PACKET_MOST + 1, Err(Dropped::Bad(Fault::Frame))));
    }

    #[test]
    fn the_header_numbers_and_bits() {
        let header = |packet: Packet| reads(&write_packet(&packet));
        let bad_header = Err(Dropped::Bad(Fault::Header));
        assert_eq!(header(Packet { pkt: 0, ..plain(vec![], vec![]) }), bad_header);
        assert_eq!(header(Packet { pkt: u32::MAX, ..plain(vec![], vec![]) }), Ok(()));
        assert_eq!(header(Packet { buttons: 0x07, ..plain(vec![], vec![]) }), Ok(()));
        assert_eq!(header(Packet { buttons: 0x08, ..plain(vec![], vec![]) }), bad_header);
        let mut flag = write_packet(&plain(vec![], vec![]));
        flag[17] = 0x02;
        assert_eq!(reads(&flag), bad_header);
        assert_eq!(header(Packet { next: 1, ..plain(vec![], vec![Event::Release]) }), bad_header);
        assert_eq!(header(Packet { next: 2, ..plain(vec![], vec![Event::Release]) }), Ok(()));
        assert_eq!(header(Packet { next: u32::MAX, ..plain(vec![], vec![Event::Release]) }), Ok(()));
    }

    #[test]
    fn every_place_stays_on_the_picture() {
        let at = |place| write_packet(&Packet { place: Some(place), ..plain(vec![], vec![]) });
        let bad_place = Err(Dropped::Bad(Fault::Place));
        assert_eq!(reads(&at((1919, 1079))), Ok(()));
        assert_eq!(reads(&at((1920, 0))), bad_place);
        assert_eq!(reads(&at((0, 1080))), bad_place);
        assert_eq!(read_packet(&at((0, 0)), 1, 0, 0), Err(Dropped::Bad(Fault::Place)));
        let mut without_pos = write_packet(&plain(vec![], vec![]));
        without_pos[14] = 1;
        assert_eq!(reads(&without_pos), bad_place);
        // A click and a wheel step carry their own place, held to the same picture.
        let click = |x, y| reads(&write_packet(&plain(vec![], vec![Event::Button { button: Button::Middle, down: true, x, y }])));
        assert_eq!((click(1919, 1079), click(1920, 5), click(5, 1080)), (Ok(()), bad_place, bad_place));
        let wheel = |x, y| reads(&write_packet(&plain(vec![], vec![Event::Wheel { dx: 0, dy: 120, x, y }])));
        assert_eq!((wheel(1919, 1079), wheel(1920, 5), wheel(5, 1080)), (Ok(()), bad_place, bad_place));
    }

    /// A small random number maker, the same every run (xorshift). No library.
    struct Seeded(u64);

    impl Seeded {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }

        fn byte(&mut self) -> u8 {
            self.next().to_le_bytes()[0]
        }
    }

    #[test]
    fn mangled_packets_never_panic_and_any_that_reads_writes_back_the_same() {
        let vectors = vectors();
        let packets: Vec<(Vec<u8>, u32, u32)> = list(&vectors, "packets")
            .iter()
            .map(|entry| {
                let (w, h) = size(entry);
                (hex(entry["hex"].as_str().unwrap()), w, h)
            })
            .collect();
        let mut seeded = Seeded(0x9e37_79b9_7f4a_7c15);
        let mut read_well = 0;
        for round in 0..20_000 {
            let (bytes, w, h) = &packets[seeded.below(packets.len())];
            let epoch = own_epoch(bytes);
            let mut bytes = bytes.clone();
            match seeded.below(4) {
                0 => {
                    for _ in 0..=seeded.below(3) {
                        let at = seeded.below(bytes.len());
                        bytes[at] = seeded.byte();
                    }
                }
                1 => bytes.truncate(seeded.below(bytes.len() + 1)),
                2 => {
                    let at = seeded.below(bytes.len() + 1);
                    bytes.insert(at, seeded.byte());
                }
                _ => {
                    let at = seeded.below(bytes.len());
                    bytes[at] ^= 1 << seeded.below(8);
                }
            }
            if let Ok(packet) = read_packet(&bytes, epoch, *w, *h) {
                assert_eq!(write_packet(&packet), bytes, "round {round}: a packet that reads has one way to be written");
                read_well += 1;
            }
        }
        assert!(read_well > 0);
    }

    #[test]
    fn the_helpers_own_shared_answers_are_written_byte_for_byte() {
        let vectors = vectors();
        let answers = list(&vectors, "answers");
        let own: Vec<&Value> = answers.iter().filter(|entry| entry["maker"].as_str() == Some("helper")).collect();
        assert!(own.len() >= 5);
        for entry in own {
            let answer = answer_of(&entry["reads"]).unwrap_or_else(|| panic!("{}: a reason the helper has", why(entry)));
            assert_eq!(write_answer(&answer), hex(entry["hex"].as_str().unwrap()), "{}", why(entry));
        }
    }

    /// The hand-made answers hold what the helper never writes: set bits where it keeps 0, and
    /// reason 3. With those put back as the helper keeps them, each is the helper's own answer.
    #[test]
    fn the_hand_made_answers_differ_from_the_helpers_only_where_it_keeps_0_or_has_no_reason() {
        let vectors = vectors();
        let hand: Vec<&Value> = list(&vectors, "answers").iter().filter(|entry| entry["maker"].as_str() == Some("hand")).collect();
        let mut kinds = (0, 0);
        for entry in hand {
            let given = hex(entry["hex"].as_str().unwrap());
            let mut reads = entry["reads"].clone();
            let mut own = given.clone();
            // Flag bit 0, flag bits 3 to 7 and the two zero bytes go out as 0.
            own[23] &= STUCK | BLOCKED;
            own[26..28].fill(0);
            // Reason 3: the helper has none, so it never sends one. Any reason it has, here 4, in
            // its place.
            let kn = usize::from(own[24]);
            for (index, refusal) in reads["refusals"].as_array_mut().unwrap().iter_mut().enumerate() {
                if refusal["reason"].as_u64() == Some(3) {
                    assert_eq!(Reason::from_number(3), None);
                    refusal["reason"] = Value::from(Reason::Admin.number());
                    own[ANSWER_HEAD + kn + 5 * index + 4] = Reason::Admin.number();
                    kinds.1 += 1;
                }
            }
            if own[23] != given[23] || own[26..28] != given[26..28] {
                kinds.0 += 1;
            }
            assert_ne!(own, given, "{}: the helper could have written it", why(entry));
            let answer = answer_of(&reads).unwrap_or_else(|| panic!("{}", why(entry)));
            assert_eq!(write_answer(&answer), own, "{}", why(entry));
        }
        assert!(kinds.0 >= 2 && kinds.1 >= 1, "the hand-made kinds: {kinds:?}");
    }

    #[test]
    fn worked_example_4_the_answer_when_the_tap_was_on_an_admin_window() {
        let answer = Answer {
            epoch: 1,
            ans: 7,
            pkt: 7,
            done: 2,
            t: 123_456,
            took: took_units(Duration::from_micros(180)),
            blocked: true,
            refusals: vec![Refusal { event: 1, reason: Reason::Admin }],
            ..Answer::default()
        };
        let bytes = write_answer(&answer);
        assert_eq!(bytes, hex("0301010007000000070000000200000040e2010012000004000100000100000004"));
        assert_eq!(bytes.len(), 33);
        // With no refusal it would end after its 28th byte, with rn 0 and flags 00.
        let calm = write_answer(&Answer { blocked: false, refusals: vec![], ..answer });
        assert_eq!((calm.len(), calm[23], calm[25]), (ANSWER_HEAD, 0, 0));
    }

    /// The repair is for a build without debug checks. With them, as in every test program, an
    /// answer past the wire's rules is a fault of the gate, and stops the test that made it.
    #[test]
    #[cfg_attr(debug_assertions, should_panic(expected = "an answer past the wire's rules"))]
    fn an_answer_keeps_to_the_wire_whatever_it_is_given() {
        let answer = Answer {
            buttons: 0xff,
            stuck: true,
            keys: vec![keys::LEFT_WIN, keys::LEFT_CTRL, keys::LEFT_CTRL, 1, 2, 3, 4, 5, 6, 7, 8],
            refusals: (1..=12).map(|event| Refusal { event, reason: Reason::Cap }).collect(),
            ..Answer::default()
        };
        let bytes = write_answer(&answer);
        assert_eq!(ANSWER_MOST, 76);
        assert_eq!(bytes.len(), ANSWER_MOST);
        assert_eq!(&bytes[22..28], &[0x07, STUCK, 8, 8, 0, 0]);
        assert_eq!(&bytes[28..36], &[1, 2, 3, 4, 5, 6, 7, 8]);
        // The newest eight: events 5 to 12.
        let events: Vec<u32> = bytes[36..].chunks(5).map(|record| u32::from_le_bytes(record[..4].try_into().unwrap())).collect();
        assert_eq!(events, (5..=12).collect::<Vec<_>>());
        let held = write_answer(&Answer { keys: vec![keys::LEFT_WIN, keys::LEFT_SHIFT], ..Answer::default() });
        assert_eq!(&held[24..], &[2, 0, 0, 0, keys::LEFT_SHIFT, keys::LEFT_WIN]);
    }

    #[test]
    fn reasons_keep_their_numbers_and_3_stays_free() {
        let numbers: Vec<u8> = Reason::ALL.iter().map(|reason| reason.number()).collect();
        assert_eq!(numbers, [1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]);
        let names: Vec<&str> = Reason::ALL.iter().map(|reason| reason.name()).collect();
        assert_eq!(
            names,
            ["grant", "cap", "admin", "desktop", "own", "nokey", "full", "mods", "aim", "nofocus", "lock", "failed", "owed", "wait"]
        );
        for reason in Reason::ALL {
            assert_eq!(Reason::from_number(reason.number()), Some(reason));
        }
        for number in [0, 3, 16, u8::MAX] {
            assert_eq!(Reason::from_number(number), None, "{number}");
        }
    }

    #[test]
    fn buttons_and_faults_by_number_and_name() {
        assert_eq!(Button::ALL.map(Button::bit), [1, 2, 4]);
        assert_eq!(Button::from_number(2), Some(Button::Middle));
        assert_eq!(Button::from_number(3), None);
        assert_eq!(Fault::ALL.map(Fault::name), ["frame", "header", "place", "keys", "events", "length"]);
    }

    #[test]
    fn handling_time_in_tens_of_microseconds() {
        assert_eq!(took_units(Duration::ZERO), 0);
        assert_eq!(took_units(Duration::from_micros(9)), 0);
        assert_eq!(took_units(Duration::from_micros(180)), 18);
        assert_eq!(took_units(Duration::from_micros(655_350)), TOOK_MOST);
        assert_eq!(took_units(Duration::from_micros(655_349)), 65_534);
        assert_eq!(took_units(Duration::from_secs(3600)), TOOK_MOST);
    }
}
