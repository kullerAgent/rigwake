//! The gate: the only code a stranger's packet on the forwarded socket ever reaches (stage 3, the
//! silent port way). It takes one thing: a link check (a STUN binding request, RFC 8489) that
//! carries this session's whole pair of link names and is signed with this session's link
//! password, from a sender the rule allows. Anything else is dropped. It answers nothing and logs
//! nothing.
//!
//! Design: docs/superpowers/specs/2026-12-20-rigwake-screen-stage3-away-design.md, "The gate" and
//! rules S3, S4 and S8. Plan: docs/superpowers/plans/2026-12-21-rigwake-screen-stage3-step1-link.md,
//! readings 3, 4, 5 and 17, and "Part B".
//!
//! It is pure. It is handed the packet, the sender, the time, the shared state, the sender rule and
//! the hash, and it gives taken or dropped with a reason. It can't fall over: it has no code
//! outside the compiler's checks, every read of the packet is a `get`, all arithmetic is checked,
//! saturating, bitwise or by a fixed number that is not 0, and it allocates nothing.
//!
//! Its order, the cheap checks first and with no cap: the stage, the sender, the size (20 to 512
//! bytes), the fixed header of a binding request with its length equal to the packet's, the walk
//! of the attributes by type and length (4-byte lines, no list of types), the name once, exactly
//! one signature of 20 bytes, then exactly one check sum and the end, the name whole, the check
//! sum. Then the ring of numbers, the room for one more knocked address, and only then the cap
//! (50 signatures a second) and the signature itself, over a copy with the changed length.
//!
//! Who holds what (reading 5): the forwarded socket's reader thread owns the `Gate` (the ring, the
//! cap's count and the scratch for the copy). The reader and the link thread share one `Shared`
//! (in an `Arc`, with no lock): the name and the password, set once when the answer is in; the
//! stage; the two knocked addresses; the counts.
#![forbid(unsafe_code)]

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

/// The smallest packet the gate reads: a header alone.
pub const SMALLEST: usize = 20;
/// The largest packet the gate reads. Chrome's checks are about 100 to 200 bytes. The reader's
/// buffer must be larger than this, so that a longer datagram is seen as longer and dropped.
pub const LARGEST: usize = 512;
/// The fixed header: type, length, the magic cookie and the 12-byte number.
const HEADER: usize = 20;
/// A binding request's type: method binding, class request.
const BINDING_REQUEST: u16 = 0x0001;
/// The magic cookie (RFC 8489, 5).
const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
/// The attributes the gate reads. Every other type is walked over by its length alone.
const USERNAME: u16 = 0x0006;
const MESSAGE_INTEGRITY: u16 = 0x0008;
const FINGERPRINT: u16 = 0x8028;
/// An attribute's line: its type and its length, 2 bytes each.
const LINE: usize = 4;
/// The signature's length: HMAC-SHA1.
pub const SIGNATURE: usize = 20;
/// The check sum's length.
const CHECK_SUM: usize = 4;
/// What the check sum is XORed with (RFC 8489, 14.7).
const FINGERPRINT_XOR: u32 = 0x5354_554e;
/// The ring of the numbers of right knocks.
pub const RING: usize = 64;
/// The cap: signatures checked in one second of the link's time, only for the right name.
pub const SIGNATURES_A_SECOND: u32 = 50;
/// The knocked addresses, at most.
pub const KNOCKED_MOST: usize = 2;
/// A knocked address's number in the log: 1 or 2.
const KNOCKED_NUMBERS: [u8; KNOCKED_MOST] = [1, 2];
/// The lowest sender port the gate takes, whatever the rule says.
pub const LOWEST_PORT: u16 = 1024;
/// The longest half of the link name (RFC 8839: an ice-ufrag of 4 to 256 letters).
pub const HALF_MOST: usize = 256;
/// The longest whole name: two halves and the colon.
const NAME_MOST: usize = HALF_MOST + 1 + HALF_MOST;
/// The longest link password (RFC 8839: an ice-pwd of 22 to 256 letters).
pub const PASSWORD_MOST: usize = 256;

/// The stage of the gate, shared with the link thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// The sealed answer is not in yet: nothing is read. Chrome starts about a second early.
    BeforeAnswer,
    /// The answer is in: knocks are read.
    Open,
    /// The link is up: nothing is read, until the link thread opens the gate again.
    Shut,
}

const BEFORE_ANSWER: u8 = 0;
const OPEN: u8 = 1;
const SHUT: u8 = 2;

/// Why a packet was dropped. The session's end counts them as `wrong`, but for `Early` and
/// `Capped`, which have counts of their own, and `Shut`, which is not read at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The gate is shut: the packet was not read.
    Shut,
    /// Before the answer: the packet was not read.
    Early,
    /// Not an IPv4 sender, a port under 1024, or a sender the rule refuses.
    Sender,
    /// Under 20 or over 512 bytes.
    Size,
    /// Not the fixed header of a binding request with the packet's own length.
    Header,
    /// An attribute's line or value runs past the packet.
    Walk,
    /// A second name.
    NameTwice,
    /// No name before the signature.
    NoName,
    /// A signature whose length is not 20.
    SignatureShape,
    /// A check sum before the signature.
    Order,
    /// No signature.
    NoSignature,
    /// What follows the signature is not exactly one check sum and then the end.
    AfterSignature,
    /// The name is not this session's whole pair of link names.
    NameWrong,
    /// The check sum is wrong.
    CheckSum,
    /// The number of an earlier right knock.
    Seen,
    /// Two addresses are knocked already.
    Full,
    /// Over the cap of signatures in this second.
    Capped,
    /// The signature is wrong, or the hash failed.
    Signature,
}

/// What the gate gives for a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// A right knock: the sender is knocked, as address `n` (1 or 2), and the same packet goes on
    /// to the link library, which checks both names and the signature again.
    Taken { n: u8 },
    /// Dropped, with no answer of any kind.
    Dropped(Why),
}

/// The session's counts of knocks, for the `knocks` line at its end (reading 17).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    pub right: u32,
    pub wrong: u32,
    pub early: u32,
    pub capped: u32,
}

/// A knocked address and the low 16 bits of the time of its knock, in milliseconds of the link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Knocked {
    packed: u64,
}

impl Knocked {
    fn unpacked(packed: u64) -> Option<Knocked> {
        (packed != 0).then_some(Knocked { packed })
    }

    /// The knocked address and port.
    pub fn address(&self) -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::from_bits((self.packed >> 32) as u32), (self.packed >> 16) as u16)
    }

    /// Milliseconds since the knock, right for any age under 65.5 s: the stamp keeps 16 bits, and
    /// the difference wraps. The link thread takes an address off at 5 s, long before.
    pub fn age_ms(&self, now_ms: u64) -> u16 {
        (now_ms as u16).wrapping_sub(self.packed as u16)
    }
}

/// An address, its port and the low 16 bits of the time, in one number. The port is never 0 (the
/// gate takes 1024 and up), so a packed address is never 0, which marks a free place.
fn pack(from: SocketAddrV4, now_ms: u64) -> u64 {
    (u64::from(from.ip().to_bits()) << 32) | (u64::from(from.port()) << 16) | (now_ms & 0xffff)
}

/// Whether a place holds `from`, whatever the time of its knock.
fn holds(packed: u64, from: SocketAddrV4) -> bool {
    packed != 0 && packed >> 16 == pack(from, 0) >> 16
}

/// The whole name and the password, in fixed arrays, set once when the answer is in.
struct Secret {
    name: [u8; NAME_MOST],
    name_length: usize,
    password: [u8; PASSWORD_MOST],
    password_length: usize,
}

impl Secret {
    /// The name `ours:theirs` and the password. None for a half that is empty, too long or holds a
    /// colon, or a password that is empty or too long.
    fn new(ours: &[u8], theirs: &[u8], password: &[u8]) -> Option<Secret> {
        let half = |part: &[u8]| (1..=HALF_MOST).contains(&part.len()) && !part.contains(&b':');
        if !half(ours) || !half(theirs) || !(1..=PASSWORD_MOST).contains(&password.len()) {
            return None;
        }
        let mut secret = Secret { name: [0; NAME_MOST], name_length: 0, password: [0; PASSWORD_MOST], password_length: 0 };
        let at = put(&mut secret.name, 0, ours)?;
        let at = put(&mut secret.name, at, b":")?;
        secret.name_length = put(&mut secret.name, at, theirs)?;
        secret.password_length = put(&mut secret.password, 0, password)?;
        Some(secret)
    }

    fn name(&self) -> &[u8] {
        match self.name.get(..self.name_length) {
            Some(name) => name,
            None => &[],
        }
    }

    fn password(&self) -> &[u8] {
        match self.password.get(..self.password_length) {
            Some(password) => password,
            None => &[],
        }
    }
}

/// Copies `from` into `to` at `at`, and gives where it ends. None if it does not fit.
fn put(to: &mut [u8], at: usize, from: &[u8]) -> Option<usize> {
    let end = at.checked_add(from.len())?;
    let place = to.get_mut(at..end)?;
    for (byte, new) in place.iter_mut().zip(from) {
        *byte = *new;
    }
    Some(end)
}

/// What the reader thread and the link thread share, with no lock: nothing can be poisoned.
pub struct Shared {
    secret: OnceLock<Secret>,
    stage: AtomicU8,
    knocked: [AtomicU64; KNOCKED_MOST],
    right: AtomicU32,
    wrong: AtomicU32,
    early: AtomicU32,
    capped: AtomicU32,
}

impl Default for Shared {
    fn default() -> Shared {
        Shared::new()
    }
}

impl Shared {
    /// Before the answer: nothing is read.
    pub fn new() -> Shared {
        Shared {
            secret: OnceLock::new(),
            stage: AtomicU8::new(BEFORE_ANSWER),
            knocked: [AtomicU64::new(0), AtomicU64::new(0)],
            right: AtomicU32::new(0),
            wrong: AtomicU32::new(0),
            early: AtomicU32::new(0),
            capped: AtomicU32::new(0),
        }
    }

    /// The answer is in: sets the name (`ours`, the helper's half, then the phone's half from the
    /// answer) and the helper's link password, once, and opens the gate. False, and nothing
    /// opened, for a second call, a half that is empty, longer than 256 bytes or holds a colon, a
    /// password that is empty or longer than 256 bytes, or a gate shut before the answer.
    pub fn answer_in(&self, ours: &[u8], theirs: &[u8], password: &[u8]) -> bool {
        let Some(secret) = Secret::new(ours, theirs, password) else {
            return false;
        };
        if self.secret.set(secret).is_err() {
            return false;
        }
        self.stage.compare_exchange(BEFORE_ANSWER, OPEN, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }

    pub fn stage(&self) -> Stage {
        match self.stage.load(Ordering::Acquire) {
            BEFORE_ANSWER => Stage::BeforeAnswer,
            OPEN => Stage::Open,
            _ => Stage::Shut,
        }
    }

    /// Shuts the gate, from any stage: the link is up, or the session linked at home.
    pub fn shut(&self) {
        self.stage.store(SHUT, Ordering::Release);
    }

    /// Opens a shut gate again (after 5 s of silence on the path). False if it was not shut, or
    /// the answer never came.
    pub fn open_again(&self) -> bool {
        self.secret.get().is_some()
            && self.stage.compare_exchange(SHUT, OPEN, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }

    /// The knocked addresses, by their number: place 0 is address 1.
    pub fn knocked(&self) -> [Option<Knocked>; KNOCKED_MOST] {
        self.knocked.each_ref().map(|place| Knocked::unpacked(place.load(Ordering::Acquire)))
    }

    /// Whether `from` is knocked: its packets go on to the link library without the gate.
    pub fn is_knocked(&self, from: SocketAddr) -> bool {
        match from {
            SocketAddr::V4(from) => self.knocked.iter().any(|place| holds(place.load(Ordering::Acquire), from)),
            SocketAddr::V6(_) => false,
        }
    }

    /// Takes a knocked address off the list (it did not finish in 5 s), if it is still there as
    /// it was read. It may knock again.
    pub fn take_off(&self, knocked: Knocked) -> bool {
        self.knocked
            .iter()
            .any(|place| place.compare_exchange(knocked.packed, 0, Ordering::AcqRel, Ordering::Acquire).is_ok())
    }

    pub fn counts(&self) -> Counts {
        Counts {
            right: self.right.load(Ordering::Relaxed),
            wrong: self.wrong.load(Ordering::Relaxed),
            early: self.early.load(Ordering::Relaxed),
            capped: self.capped.load(Ordering::Relaxed),
        }
    }

    /// Whether a right knock from `from` would find its place: a free one, or its own.
    fn room_for(&self, from: SocketAddrV4) -> bool {
        self.knocked.iter().any(|place| {
            let packed = place.load(Ordering::Acquire);
            packed == 0 || holds(packed, from)
        })
    }

    /// Puts `from` on the list and gives its number. A sender knocked already keeps its place.
    /// Only the reader thread puts addresses on the list; the link thread only takes them off.
    fn claim(&self, from: SocketAddrV4, now_ms: u64) -> Option<u8> {
        for (n, place) in KNOCKED_NUMBERS.iter().zip(self.knocked.iter()) {
            if holds(place.load(Ordering::Acquire), from) {
                return Some(*n);
            }
        }
        let packed = pack(from, now_ms);
        for (n, place) in KNOCKED_NUMBERS.iter().zip(self.knocked.iter()) {
            if place.compare_exchange(0, packed, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                return Some(*n);
            }
        }
        None
    }

    fn tally(&self, verdict: Verdict) {
        match verdict {
            Verdict::Taken { .. } => bump(&self.right),
            Verdict::Dropped(Why::Shut) => {}
            Verdict::Dropped(Why::Early) => bump(&self.early),
            Verdict::Dropped(Why::Capped) => bump(&self.capped),
            Verdict::Dropped(_) => bump(&self.wrong),
        }
    }
}

/// One more, stopping at the largest count.
fn bump(count: &AtomicU32) {
    let mut now = count.load(Ordering::Relaxed);
    while let Some(next) = now.checked_add(1) {
        match count.compare_exchange_weak(now, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return,
            Err(seen) => now = seen,
        }
    }
}

/// The reader thread's own part: the ring, the cap's count, the scratch for the copy.
pub struct Gate {
    ring: [[u8; 12]; RING],
    next: usize,
    filled: usize,
    second: u64,
    signed: u32,
    scratch: [u8; LARGEST],
}

impl Default for Gate {
    fn default() -> Gate {
        Gate::new()
    }
}

impl Gate {
    pub fn new() -> Gate {
        Gate { ring: [[0; 12]; RING], next: 0, filled: 0, second: 0, signed: 0, scratch: [0; LARGEST] }
    }

    /// Judges one packet from `from`, as it lies in the reader's buffer, at `now_ms` milliseconds
    /// of the link. `may_knock` is the sender rule (reading 3), asked only for an IPv4 sender with
    /// a port of 1024 or more. `hmac_sha1(key, data)` is the hash, None if it failed. A right knock
    /// puts the sender on the knocked list and its number in the ring. Every verdict is counted in
    /// `shared`, but a packet the shut gate did not read.
    pub fn judge(
        &mut self,
        packet: &[u8],
        from: SocketAddr,
        now_ms: u64,
        shared: &Shared,
        may_knock: impl Fn(SocketAddrV4) -> bool,
        hmac_sha1: impl Fn(&[u8], &[u8]) -> Option<[u8; SIGNATURE]>,
    ) -> Verdict {
        let verdict = match self.read(packet, from, now_ms, shared, may_knock, hmac_sha1) {
            Ok(n) => Verdict::Taken { n },
            Err(why) => Verdict::Dropped(why),
        };
        shared.tally(verdict);
        verdict
    }

    fn read(
        &mut self,
        packet: &[u8],
        from: SocketAddr,
        now_ms: u64,
        shared: &Shared,
        may_knock: impl Fn(SocketAddrV4) -> bool,
        hmac_sha1: impl Fn(&[u8], &[u8]) -> Option<[u8; SIGNATURE]>,
    ) -> Result<u8, Why> {
        // The stage: nothing is read before the answer, nor once the gate is shut.
        match shared.stage() {
            Stage::BeforeAnswer => return Err(Why::Early),
            Stage::Shut => return Err(Why::Shut),
            Stage::Open => {}
        }
        let secret = shared.secret.get().ok_or(Why::Early)?;

        // The sender: IPv4, a port of 1024 or more, and an address the rule allows.
        let SocketAddr::V4(sender) = from else {
            return Err(Why::Sender);
        };
        if sender.port() < LOWEST_PORT || !may_knock(sender) {
            return Err(Why::Sender);
        }

        // The size, the header, the walk, then the name whole and the check sum.
        if !(SMALLEST..=LARGEST).contains(&packet.len()) {
            return Err(Why::Size);
        }
        binding_request(packet)?;
        let shape = shape(packet)?;
        if packet.get(shape.name_at..shape.name_end) != Some(secret.name()) {
            return Err(Why::NameWrong);
        }
        let summed = packet.get(..shape.check_sum).ok_or(Why::CheckSum)?;
        let sent = shape.check_sum.checked_add(LINE).and_then(|at| read_u32(packet, at)).ok_or(Why::CheckSum)?;
        if check_sum(summed) ^ FINGERPRINT_XOR != sent {
            return Err(Why::CheckSum);
        }

        // The ring: one number once. Then the room on the list, then the cap.
        let number = transaction(packet).ok_or(Why::Header)?;
        if self.seen(&number) {
            return Err(Why::Seen);
        }
        if !shared.room_for(sender) {
            return Err(Why::Full);
        }
        self.count_signature(now_ms)?;

        // The signature.
        if !self.signed_right(packet, shape.signature, secret.password(), hmac_sha1) {
            return Err(Why::Signature);
        }
        // The link thread may have shut the gate meanwhile; then no address joins the list.
        if shared.stage() != Stage::Open {
            return Err(Why::Shut);
        }
        let n = shared.claim(sender, now_ms).ok_or(Why::Full)?;
        self.remember(number);
        Ok(n)
    }

    /// Whether `number` is one of the ring's.
    fn seen(&self, number: &[u8; 12]) -> bool {
        self.ring.iter().take(self.filled).any(|kept| kept == number)
    }

    /// Keeps a right knock's number, in place of the oldest once the ring is full.
    fn remember(&mut self, number: [u8; 12]) {
        if let Some(place) = self.ring.get_mut(self.next) {
            *place = number;
        }
        let next = self.next.saturating_add(1);
        self.next = if next >= RING { 0 } else { next };
        self.filled = self.filled.saturating_add(1).min(RING);
    }

    /// Counts one signature against this second's cap, or refuses it.
    fn count_signature(&mut self, now_ms: u64) -> Result<(), Why> {
        let second = now_ms / 1000;
        if second != self.second {
            self.second = second;
            self.signed = 0;
        }
        if self.signed >= SIGNATURES_A_SECOND {
            return Err(Why::Capped);
        }
        self.signed = self.signed.saturating_add(1);
        Ok(())
    }

    /// The signature at `at` (where its attribute starts), checked by RFC 8489, 14.5: HMAC-SHA1
    /// under the password, over a copy of the message up to the signature with the header's length
    /// set as if the message ended right after it.
    fn signed_right(
        &mut self,
        packet: &[u8],
        at: usize,
        password: &[u8],
        hmac_sha1: impl Fn(&[u8], &[u8]) -> Option<[u8; SIGNATURE]>,
    ) -> bool {
        let (Some(covered), Some(copy)) = (packet.get(..at), self.scratch.get_mut(..at)) else {
            return false;
        };
        for (byte, from) in copy.iter_mut().zip(covered) {
            *byte = *from;
        }
        let length = at.checked_add(LINE + SIGNATURE).and_then(|end| end.checked_sub(HEADER));
        let Some(length) = length.and_then(|length| u16::try_from(length).ok()) else {
            return false;
        };
        match copy.get_mut(2..4) {
            Some([high, low]) => [*high, *low] = length.to_be_bytes(),
            _ => return false,
        }
        let Some(made) = hmac_sha1(password, copy) else {
            return false;
        };
        let value = at.checked_add(LINE);
        let sent = value.and_then(|value| packet.get(value..value.checked_add(SIGNATURE)?));
        match sent.and_then(|sent| <[u8; SIGNATURE]>::try_from(sent).ok()) {
            Some(sent) => same_signature(&made, &sent),
            None => false,
        }
    }
}

/// Where the parts the gate reads lie in a packet whose walk held.
struct Shape {
    /// The name's value.
    name_at: usize,
    name_end: usize,
    /// Where the signature's attribute starts.
    signature: usize,
    /// Where the check sum's attribute starts.
    check_sum: usize,
}

/// The fixed header of a binding request, with the packet's own length, a multiple of 4.
fn binding_request(packet: &[u8]) -> Result<(), Why> {
    let kind = read_u16(packet, 0).ok_or(Why::Header)?;
    let length = read_u16(packet, 2).ok_or(Why::Header)?;
    let cookie = packet.get(4..8).ok_or(Why::Header)?;
    let body = packet.len().checked_sub(HEADER).ok_or(Why::Header)?;
    if kind != BINDING_REQUEST || cookie != COOKIE.as_slice() || usize::from(length) != body || body % 4 != 0 {
        return Err(Why::Header);
    }
    Ok(())
}

/// The walk of the attributes, by type and length alone: every line read with its length
/// checked, the name once, then exactly one signature of 20 bytes, then exactly one check sum of
/// 4 bytes and the end. Nothing after the signature is read but the check sum's line.
fn shape(packet: &[u8]) -> Result<Shape, Why> {
    let mut at = HEADER;
    let mut name = None;
    while at < packet.len() {
        let (kind, value, length, next) = line(packet, at).ok_or(Why::Walk)?;
        match kind {
            USERNAME => {
                if name.is_some() {
                    return Err(Why::NameTwice);
                }
                name = Some((value, value.checked_add(length).ok_or(Why::Walk)?));
            }
            MESSAGE_INTEGRITY => {
                if length != SIGNATURE {
                    return Err(Why::SignatureShape);
                }
                let (name_at, name_end) = name.ok_or(Why::NoName)?;
                let (kind, _, length, end) = line(packet, next).ok_or(Why::AfterSignature)?;
                if kind != FINGERPRINT || length != CHECK_SUM || end != packet.len() {
                    return Err(Why::AfterSignature);
                }
                return Ok(Shape { name_at, name_end, signature: at, check_sum: next });
            }
            FINGERPRINT => return Err(Why::Order),
            _ => {}
        }
        at = next;
    }
    Err(Why::NoSignature)
}

/// The attribute whose line starts at `at`: its type, where its value starts, its length, and
/// where the next line starts (after the padding to a multiple of 4). None when the line or the
/// padded value runs past the packet.
fn line(packet: &[u8], at: usize) -> Option<(u16, usize, usize, usize)> {
    let kind = read_u16(packet, at)?;
    let length = usize::from(read_u16(packet, at.checked_add(2)?)?);
    let value = at.checked_add(LINE)?;
    let padded = length.checked_add(3)? & !3;
    let next = value.checked_add(padded)?;
    (next <= packet.len()).then_some((kind, value, length, next))
}

fn read_u16(packet: &[u8], at: usize) -> Option<u16> {
    let high = *packet.get(at)?;
    let low = *packet.get(at.checked_add(1)?)?;
    Some(u16::from_be_bytes([high, low]))
}

fn read_u32(packet: &[u8], at: usize) -> Option<u32> {
    let bytes = packet.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(<[u8; 4]>::try_from(bytes).ok()?))
}

/// The knock's own number: the header's 12-byte transaction number.
fn transaction(packet: &[u8]) -> Option<[u8; 12]> {
    <[u8; 12]>::try_from(packet.get(8..HEADER)?).ok()
}

/// CRC-32 as the check sum uses it (ISO HDLC: reflected, 0xedb88320, starting and ending with all
/// ones), bit by bit, with no table.
fn check_sum(bytes: &[u8]) -> u32 {
    let mut sum = 0xffff_ffff_u32;
    for byte in bytes {
        sum ^= u32::from(*byte);
        for _ in 0..8 {
            let low = sum & 1;
            sum >>= 1;
            if low == 1 {
                sum ^= 0xedb8_8320;
            }
        }
    }
    !sum
}

/// Whether two signatures are the same, in constant time: an OR over all 20 XORs.
fn same_signature(made: &[u8; SIGNATURE], sent: &[u8; SIGNATURE]) -> bool {
    let mut differ = 0u8;
    for (a, b) in made.iter().zip(sent.iter()) {
        differ |= a ^ b;
    }
    std::hint::black_box(differ) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
    use std::time::{Duration, Instant};

    use str0m::ice::StunMessage;
    use str0m::net::{Protocol, Receive};
    use str0m::{Candidate, IceCreds, Input, Output, Rtc};

    use crate::crypto;
    use crate::link::policy::KnockFrom;

    // A made-up pair of link names and a made-up password, of the helper's lengths (16 and 32
    // letters, reading 15) and Chrome's (a 4-letter half).
    const OURS: &str = "Hn3kQ8vT0pLx2Wc9";
    const THEIRS: &str = "f4Rz";
    const PASS: &str = "q1W2e3R4t5Y6u7I8o9P0a1S2d3F4g5H6";

    // Public addresses that belong to no person (reading 3); no packet is sent.
    const PHONE: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(1, 1, 1, 1), 50000));
    const OUTSIDE: Ipv4Addr = Ipv4Addr::new(9, 9, 9, 9);

    const ICE_CONTROLLED: u16 = 0x8029;
    const PRIORITY: u16 = 0x0024;

    /// The installed sender rule (reading 3): a public IPv4 address, port 1024 and up, never the
    /// home's own outside address.
    fn public_rule(from: SocketAddrV4) -> bool {
        KnockFrom::Public(OUTSIDE).allows(from)
    }

    /// The development rule: 127.0.0.1, port 1024 and up.
    fn loopback_rule(from: SocketAddrV4) -> bool {
        KnockFrom::Loopback.allows(from)
    }

    fn hash(key: &[u8], data: &[u8]) -> Option<[u8; SIGNATURE]> {
        crypto::hmac_sha1(key, data).ok()
    }

    fn judge(gate: &mut Gate, shared: &Shared, packet: &[u8], from: SocketAddr, now_ms: u64) -> Verdict {
        gate.judge(packet, from, now_ms, shared, public_rule, hash)
    }

    fn opened() -> Shared {
        let shared = Shared::new();
        assert!(shared.answer_in(OURS.as_bytes(), THEIRS.as_bytes(), PASS.as_bytes()));
        shared
    }

    fn from(a: u8, b: u8, c: u8, d: u8, port: u16) -> SocketAddr {
        SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(a, b, c, d), port))
    }

    const TAKEN_1: Verdict = Verdict::Taken { n: 1 };

    fn dropped(why: Why) -> Verdict {
        Verdict::Dropped(why)
    }

    /// A knock's number, made from `n`.
    fn number(n: u32) -> [u8; 12] {
        let mut number = [0x5a; 12];
        number[8..].copy_from_slice(&n.to_be_bytes());
        number
    }

    fn whole_name() -> Vec<u8> {
        format!("{OURS}:{THEIRS}").into_bytes()
    }

    /// Writes one attribute: its type, its length, its value and zeros up to a multiple of 4.
    fn put_attribute(packet: &mut Vec<u8>, kind: u16, value: &[u8]) {
        packet.extend_from_slice(&kind.to_be_bytes());
        packet.extend_from_slice(&(value.len() as u16).to_be_bytes());
        packet.extend_from_slice(value);
        while packet.len() % 4 != 0 {
            packet.push(0);
        }
    }

    fn set_length(packet: &mut [u8], body: usize) {
        packet[2..4].copy_from_slice(&(body as u16).to_be_bytes());
    }

    fn header(kind: u16, number: [u8; 12]) -> Vec<u8> {
        let mut packet = kind.to_be_bytes().to_vec();
        packet.extend_from_slice(&[0, 0]);
        packet.extend_from_slice(&COOKIE);
        packet.extend_from_slice(&number);
        packet
    }

    /// The signature by RFC 8489, 14.5: over the message up to it, with the header's length set as
    /// if the message ended right after it.
    fn sign(packet: &mut Vec<u8>, password: &[u8]) {
        let at = packet.len();
        set_length(packet, at + LINE + SIGNATURE - HEADER);
        let mac = crypto::hmac_sha1(password, packet).unwrap();
        put_attribute(packet, MESSAGE_INTEGRITY, &mac);
    }

    /// The check sum by RFC 8489, 14.7: over everything before it, with the header's final length.
    fn close(packet: &mut Vec<u8>) {
        let at = packet.len();
        set_length(packet, at + LINE + CHECK_SUM - HEADER);
        let sum = check_sum(packet) ^ FINGERPRINT_XOR;
        put_attribute(packet, FINGERPRINT, &sum.to_be_bytes());
    }

    /// What a phone's check carries before its signature, as the library and Chrome send it.
    fn usual(name: &[u8]) -> Vec<(u16, Vec<u8>)> {
        vec![
            (USERNAME, name.to_vec()),
            (ICE_CONTROLLED, 0x0102_0304_0506_0708_u64.to_be_bytes().to_vec()),
            (PRIORITY, 0x6e7f_00ff_u32.to_be_bytes().to_vec()),
        ]
    }

    /// A link check made by the RFC in test code, with the attributes given.
    fn made(attributes: &[(u16, Vec<u8>)], password: &[u8], number: [u8; 12]) -> Vec<u8> {
        let mut packet = header(BINDING_REQUEST, number);
        for (kind, value) in attributes {
            put_attribute(&mut packet, *kind, value);
        }
        sign(&mut packet, password);
        close(&mut packet);
        packet
    }

    /// A right knock with the number made from `n`.
    fn right(n: u32) -> Vec<u8> {
        made(&usual(&whole_name()), PASS.as_bytes(), number(n))
    }

    /// The library's own reading of a check: it parses as a binding request with our pair of
    /// names, and its signature is right by the library's own check.
    fn library_takes(packet: &[u8], theirs: &str) -> bool {
        let sha1 = |key: &[u8], parts: &[&[u8]]| crypto::hmac_sha1(key, &parts.concat()).unwrap();
        StunMessage::parse(packet).is_ok_and(|message| {
            message.is_binding_request()
                && message.split_username() == Some((OURS, theirs))
                && message.verify(PASS.as_bytes(), sha1)
        })
    }

    /// Two plain `Rtc`s in memory, nothing sent: the helper's end, with our own name and password
    /// set as Part E sets them, and the phone's. The phone takes the offer and answers, the helper
    /// takes the answer, and the phone's first link check is caught on its way out.
    struct RealCheck {
        packet: Vec<u8>,
        source: SocketAddr,
        destination: SocketAddr,
        at: Instant,
        helper: Rtc,
        theirs: String,
    }

    fn real_check() -> RealCheck {
        crate::link::rtc::install_crypto();
        let start = Instant::now();
        let creds = IceCreds { ufrag: OURS.into(), pass: PASS.into() };
        let mut helper = Rtc::builder().set_local_ice_credentials(creds).build(start);
        let helper_address: SocketAddr = "127.0.0.1:18490".parse().unwrap();
        helper.add_local_candidate(Candidate::host(helper_address, "udp").unwrap()).unwrap();
        let mut api = helper.sdp_api();
        api.add_channel("ctl".into());
        let (offer, pending) = api.apply().unwrap();

        let mut phone = Rtc::builder().build(start);
        let phone_address: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        phone.add_local_candidate(Candidate::host(phone_address, "udp").unwrap()).unwrap();
        let answer = phone.sdp_api().accept_offer(offer).unwrap();
        let theirs = answer
            .to_sdp_string()
            .lines()
            .find_map(|line| line.strip_prefix("a=ice-ufrag:"))
            .unwrap()
            .trim()
            .to_string();
        helper.sdp_api().accept_answer(pending, answer).unwrap();

        let mut at = start;
        for _ in 0..500 {
            phone.handle_input(Input::Timeout(at)).unwrap();
            loop {
                match phone.poll_output().unwrap() {
                    Output::Transmit(transmit) => {
                        let bytes: &[u8] = &transmit.contents;
                        if bytes.starts_with(&BINDING_REQUEST.to_be_bytes()) {
                            return RealCheck {
                                packet: bytes.to_vec(),
                                source: transmit.source,
                                destination: transmit.destination,
                                at,
                                helper,
                                theirs,
                            };
                        }
                    }
                    Output::Timeout(next) => {
                        at = next.max(at + Duration::from_millis(5));
                        break;
                    }
                    Output::Event(_) => {}
                }
            }
        }
        panic!("the phone sent no link check");
    }

    fn library_accepts(check: &RealCheck, packet: &[u8], source: SocketAddr) -> bool {
        let receive = Receive::new(Protocol::Udp, source, check.destination, packet).unwrap();
        check.helper.accepts(&Input::Receive(check.at, receive))
    }

    /// A seeded maker of numbers (xorshift64*), so the runs of random packets are the same each time.
    struct Seeded(u64);

    impl Seeded {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }

        fn byte(&mut self) -> u8 {
            (self.next() >> 24) as u8
        }
    }

    // The table.

    #[test]
    fn a_real_link_check_with_the_right_name_and_signature_is_taken() {
        let check = real_check();
        assert!(check.packet.len() <= LARGEST, "a real check is {} bytes", check.packet.len());
        // The library itself takes it: its own name check and signature check.
        assert!(library_accepts(&check, &check.packet, check.source));
        assert!(library_takes(&check.packet, &check.theirs));

        let shared = Shared::new();
        assert!(shared.answer_in(OURS.as_bytes(), check.theirs.as_bytes(), PASS.as_bytes()));
        let mut gate = Gate::new();
        let verdict = gate.judge(&check.packet, check.source, 1000, &shared, loopback_rule, hash);
        assert_eq!(verdict, TAKEN_1);
        assert!(shared.is_knocked(check.source));
        assert_eq!(shared.knocked()[0].map(|knocked| knocked.address()), Some(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 40000)));
        assert_eq!(shared.counts(), Counts { right: 1, ..Counts::default() });

        // Signed with another password, the same check is dropped at the signature.
        let other = Shared::new();
        assert!(other.answer_in(OURS.as_bytes(), check.theirs.as_bytes(), b"another made-up password, 32 ab"));
        let verdict = Gate::new().judge(&check.packet, check.source, 1000, &other, loopback_rule, hash);
        assert_eq!(verdict, dropped(Why::Signature));
    }

    /// The tests' own checks, made by the RFC, are ones the library takes: its parse, its
    /// signature check and its `accepts`, from a sender it has never heard of.
    #[test]
    fn the_tests_own_checks_are_ones_the_library_takes() {
        let check = real_check();
        let name = format!("{OURS}:{}", check.theirs).into_bytes();
        let ours = made(&usual(&name), PASS.as_bytes(), number(7));
        assert!(library_takes(&ours, &check.theirs));
        assert!(library_accepts(&check, &ours, PHONE));
        let shared = Shared::new();
        assert!(shared.answer_in(OURS.as_bytes(), check.theirs.as_bytes(), PASS.as_bytes()));
        assert_eq!(judge(&mut Gate::new(), &shared, &ours, PHONE, 0), TAKEN_1);
        // And one the library refuses (a wrong signature) the gate refuses too.
        let wrong = made(&usual(&name), b"not the password of this session", number(8));
        assert!(!library_accepts(&check, &wrong, PHONE));
        assert_eq!(judge(&mut Gate::new(), &shared, &wrong, PHONE, 0), dropped(Why::Signature));
    }

    #[test]
    fn a_right_knock_before_the_answer_is_dropped_as_early() {
        let shared = Shared::new();
        let mut gate = Gate::new();
        assert_eq!(shared.stage(), Stage::BeforeAnswer);
        assert_eq!(judge(&mut gate, &shared, &right(1), PHONE, 0), dropped(Why::Early));
        assert_eq!(shared.counts(), Counts { early: 1, ..Counts::default() });
        assert!(!shared.is_knocked(PHONE));
        // Early knocks leave no number in the ring: the same one is taken once the answer is in.
        assert!(shared.answer_in(OURS.as_bytes(), THEIRS.as_bytes(), PASS.as_bytes()));
        assert_eq!(judge(&mut gate, &shared, &right(1), PHONE, 10), TAKEN_1);
    }

    #[test]
    fn the_names_halves_swapped_is_dropped() {
        let shared = opened();
        let swapped = format!("{THEIRS}:{OURS}").into_bytes();
        let packet = made(&usual(&swapped), PASS.as_bytes(), number(1));
        assert_eq!(judge(&mut Gate::new(), &shared, &packet, PHONE, 0), dropped(Why::NameWrong));
        assert_eq!(shared.counts(), Counts { wrong: 1, ..Counts::default() });
    }

    #[test]
    fn the_same_number_twice_is_dropped() {
        let shared = opened();
        let mut gate = Gate::new();
        assert_eq!(judge(&mut gate, &shared, &right(1), PHONE, 0), TAKEN_1);
        // A late copy from another address, and from the same one once it was taken off.
        assert_eq!(judge(&mut gate, &shared, &right(1), from(1, 0, 0, 1, 40000), 10), dropped(Why::Seen));
        shared.take_off(shared.knocked()[0].unwrap());
        assert_eq!(judge(&mut gate, &shared, &right(1), PHONE, 20), dropped(Why::Seen));
        assert_eq!(judge(&mut gate, &shared, &right(2), PHONE, 30), TAKEN_1);
    }

    #[test]
    fn the_65th_number_pushes_the_first_out_of_the_ring() {
        let shared = opened();
        let mut gate = Gate::new();
        for n in 1..=65u32 {
            // Ten a second, under the cap; each address taken off again so there is room.
            assert_eq!(judge(&mut gate, &shared, &right(n), PHONE, u64::from(n) * 100), TAKEN_1, "knock {n}");
            shared.take_off(shared.knocked()[0].unwrap());
        }
        // The ring holds 2 to 65: the first is taken again, and so pushes the second out; the third is still seen.
        assert_eq!(judge(&mut gate, &shared, &right(1), PHONE, 7000), TAKEN_1);
        shared.take_off(shared.knocked()[0].unwrap());
        assert_eq!(judge(&mut gate, &shared, &right(3), PHONE, 7100), dropped(Why::Seen));
        assert_eq!(judge(&mut gate, &shared, &right(2), PHONE, 7200), TAKEN_1);
    }

    #[test]
    fn a_knock_from_a_private_address_is_dropped() {
        let shared = opened();
        let mut gate = Gate::new();
        for sender in [from(10, 0, 0, 5, 50000), from(172, 16, 0, 5, 50000), from(100, 64, 0, 5, 50000), from(127, 0, 0, 1, 50000)] {
            assert_eq!(judge(&mut gate, &shared, &right(1), sender, 0), dropped(Why::Sender), "{sender}");
        }
        // Not IPv4 at all.
        let v6: SocketAddr = "[2606:4700:4700::1111]:50000".parse().unwrap();
        assert_eq!(judge(&mut gate, &shared, &right(1), v6, 0), dropped(Why::Sender));
        assert_eq!(judge(&mut gate, &shared, &right(1), PHONE, 0), TAKEN_1);
    }

    #[test]
    fn from_the_homes_own_outside_address_is_dropped() {
        let shared = opened();
        let outside = SocketAddr::V4(SocketAddrV4::new(OUTSIDE, 50000));
        assert_eq!(judge(&mut Gate::new(), &shared, &right(1), outside, 0), dropped(Why::Sender));
        assert!(!shared.is_knocked(outside));
    }

    #[test]
    fn from_port_80_is_dropped() {
        let shared = opened();
        let mut gate = Gate::new();
        for port in [0, 80, 1023] {
            assert_eq!(judge(&mut gate, &shared, &right(1), from(1, 1, 1, 1, port), 0), dropped(Why::Sender), "port {port}");
        }
        // The gate's own floor holds whatever the rule says.
        let anyone = |_: SocketAddrV4| true;
        let verdict = gate.judge(&right(1), from(1, 1, 1, 1, 80), 0, &shared, anyone, hash);
        assert_eq!(verdict, dropped(Why::Sender));
        assert_eq!(judge(&mut gate, &shared, &right(1), from(1, 1, 1, 1, 1024), 0), TAKEN_1);
    }

    #[test]
    fn from_a_home_sender_on_the_forwarded_socket_is_dropped() {
        let shared = opened();
        let mut gate = Gate::new();
        let home = from(192, 168, 1, 20, 50000);
        assert_eq!(judge(&mut gate, &shared, &right(1), home, 0), dropped(Why::Sender));
        // The development rule takes 127.0.0.1 only, so a home sender is dropped there too.
        assert_eq!(gate.judge(&right(1), home, 0, &shared, loopback_rule, hash), dropped(Why::Sender));
        assert!(!shared.is_knocked(home));
    }

    #[test]
    fn a_third_address_when_two_are_knocked_is_dropped() {
        let shared = opened();
        let mut gate = Gate::new();
        assert_eq!(judge(&mut gate, &shared, &right(1), from(1, 1, 1, 1, 50000), 0), TAKEN_1);
        assert_eq!(judge(&mut gate, &shared, &right(2), from(1, 1, 1, 1, 50001), 10), Verdict::Taken { n: 2 });
        let third = from(1, 1, 1, 1, 50002);
        assert_eq!(judge(&mut gate, &shared, &right(3), third, 20), dropped(Why::Full));
        // Full is decided before the cap: no signature was counted for it.
        assert_eq!(gate.signed, 2);
        // Once the first is taken off, the third finds its place.
        assert!(shared.take_off(shared.knocked()[0].unwrap()));
        assert_eq!(judge(&mut gate, &shared, &right(3), third, 30), TAKEN_1);
        assert_eq!(shared.knocked().map(|knocked| knocked.map(|k| k.address().port())), [Some(50002), Some(50001)]);
    }

    #[test]
    fn a_right_knock_after_the_gate_shut_is_dropped_unread() {
        let shared = opened();
        let mut gate = Gate::new();
        shared.shut();
        assert_eq!(shared.stage(), Stage::Shut);
        assert_eq!(judge(&mut gate, &shared, &right(1), PHONE, 0), dropped(Why::Shut));
        assert_eq!(judge(&mut gate, &shared, b"junk", PHONE, 0), dropped(Why::Shut));
        // Not read: not counted, no number kept, no signature checked.
        assert_eq!(shared.counts(), Counts::default());
        assert_eq!(gate.signed, 0);
        assert!(shared.open_again());
        assert_eq!(judge(&mut gate, &shared, &right(1), PHONE, 10), TAKEN_1);
    }

    /// The link thread shuts the gate while a right knock is being judged: here the hash does it,
    /// standing in for that thread. No address joins the list.
    #[test]
    fn a_gate_shut_while_a_knock_is_judged_lists_no_address() {
        let shared = opened();
        let shutting = |key: &[u8], data: &[u8]| {
            shared.shut();
            hash(key, data)
        };
        let verdict = Gate::new().judge(&right(1), PHONE, 0, &shared, public_rule, shutting);
        assert_eq!(verdict, dropped(Why::Shut));
        assert_eq!(shared.knocked(), [None, None]);
    }

    #[test]
    fn the_header_length_as_it_stands_fails_the_signature() {
        let shared = opened();
        let mut packet = header(BINDING_REQUEST, number(1));
        for (kind, value) in usual(&whole_name()) {
            put_attribute(&mut packet, kind, &value);
        }
        // Signed over the header's final length (the check sum's 8 bytes counted in), not the
        // length as if the message ended after the signature.
        let at = packet.len();
        set_length(&mut packet, at + LINE + SIGNATURE + LINE + CHECK_SUM - HEADER);
        let mac = crypto::hmac_sha1(PASS.as_bytes(), &packet).unwrap();
        put_attribute(&mut packet, MESSAGE_INTEGRITY, &mac);
        close(&mut packet);
        assert!(!library_takes(&packet, THEIRS));
        assert_eq!(judge(&mut Gate::new(), &shared, &packet, PHONE, 0), dropped(Why::Signature));
    }

    #[test]
    fn anything_after_the_check_sum_is_dropped() {
        let shared = opened();
        let mut gate = Gate::new();
        let mut packet = right(1);
        put_attribute(&mut packet, 0x8022, b"after");
        let body = packet.len() - HEADER;
        set_length(&mut packet, body);
        assert_eq!(judge(&mut gate, &shared, &packet, PHONE, 0), dropped(Why::AfterSignature));
        // Four zero bytes are an attribute too.
        let mut packet = right(1);
        packet.extend_from_slice(&[0; 4]);
        let body = packet.len() - HEADER;
        set_length(&mut packet, body);
        assert_eq!(judge(&mut gate, &shared, &packet, PHONE, 0), dropped(Why::AfterSignature));
        // A second check sum.
        let mut packet = right(1);
        close(&mut packet);
        assert_eq!(judge(&mut gate, &shared, &packet, PHONE, 0), dropped(Why::AfterSignature));
        assert_eq!(gate.signed, 0);
    }

    #[test]
    fn a_name_after_the_signature_is_never_read() {
        let shared = opened();
        let mut gate = Gate::new();
        let mut attributes = usual(&whole_name());
        attributes.remove(0);
        let mut packet = header(BINDING_REQUEST, number(1));
        for (kind, value) in &attributes {
            put_attribute(&mut packet, *kind, value);
        }
        sign(&mut packet, PASS.as_bytes());
        put_attribute(&mut packet, USERNAME, &whole_name());
        close(&mut packet);
        // The walk stops at the signature: the name after it never counts, so there is none.
        assert_eq!(judge(&mut gate, &shared, &packet, PHONE, 0), dropped(Why::NoName));
        // With the right name before the signature too, the one after it still drops the packet.
        let mut packet = header(BINDING_REQUEST, number(2));
        for (kind, value) in usual(&whole_name()) {
            put_attribute(&mut packet, kind, &value);
        }
        sign(&mut packet, PASS.as_bytes());
        put_attribute(&mut packet, USERNAME, &whole_name());
        close(&mut packet);
        assert_eq!(judge(&mut gate, &shared, &packet, PHONE, 0), dropped(Why::AfterSignature));
        assert_eq!(gate.signed, 0);
    }

    #[test]
    fn a_name_that_comes_twice_is_dropped() {
        let shared = opened();
        let mut attributes = usual(&whole_name());
        attributes.push((USERNAME, whole_name()));
        let packet = made(&attributes, PASS.as_bytes(), number(1));
        assert_eq!(judge(&mut Gate::new(), &shared, &packet, PHONE, 0), dropped(Why::NameTwice));
    }

    #[test]
    fn a_name_that_only_starts_right_is_dropped() {
        let shared = opened();
        let mut gate = Gate::new();
        let whole = whole_name();
        let mut longer = whole.clone();
        longer.push(b'x');
        let mut with_a_zero = whole.clone();
        with_a_zero.push(0);
        let shorter = whole[..whole.len() - 1].to_vec();
        let ours_alone = OURS.as_bytes().to_vec();
        let other_case = whole.to_ascii_lowercase();
        for (n, name) in [longer, with_a_zero, shorter, ours_alone, other_case, Vec::new()].into_iter().enumerate() {
            let packet = made(&usual(&name), PASS.as_bytes(), number(n as u32));
            assert_eq!(judge(&mut gate, &shared, &packet, PHONE, 0), dropped(Why::NameWrong), "{name:?}");
        }
        assert_eq!(gate.signed, 0);
    }

    #[test]
    fn an_attribute_chrome_adds_of_its_own_is_walked_over() {
        let shared = opened();
        let mut attributes = usual(&whole_name());
        // Chrome's network information: a type the gate has no name for.
        attributes.push((0xc057, vec![0, 1, 0, 10]));
        let packet = made(&attributes, PASS.as_bytes(), number(1));
        assert!(library_takes(&packet, THEIRS));
        assert_eq!(judge(&mut Gate::new(), &shared, &packet, PHONE, 0), TAKEN_1);
    }

    #[test]
    fn a_must_understand_type_we_dont_know_is_walked_over() {
        let shared = opened();
        let mut attributes = usual(&whole_name());
        attributes.insert(1, (0x0030, vec![9; 8]));
        let packet = made(&attributes, PASS.as_bytes(), number(1));
        assert_eq!(judge(&mut Gate::new(), &shared, &packet, PHONE, 0), TAKEN_1);
    }

    #[test]
    fn a_length_that_is_no_multiple_of_four_is_padded_right() {
        let shared = opened();
        let mut gate = Gate::new();
        // The whole name is 21 bytes already; one more of 5 bytes before it.
        assert_eq!(whole_name().len() % 4, 1);
        let mut attributes = usual(&whole_name());
        attributes.insert(0, (0x8030, vec![1, 2, 3, 4, 5]));
        let packet = made(&attributes, PASS.as_bytes(), number(1));
        assert!(library_takes(&packet, THEIRS));
        assert_eq!(judge(&mut gate, &shared, &packet, PHONE, 0), TAKEN_1);
        // The same value without its padding: the next line is read from the wrong place.
        let mut packet = header(BINDING_REQUEST, number(2));
        packet.extend_from_slice(&[0x80, 0x30, 0, 5, 1, 2, 3, 4, 5]);
        for (kind, value) in usual(&whole_name()) {
            put_attribute(&mut packet, kind, &value);
        }
        packet.extend_from_slice(&[0; 3]);
        sign(&mut packet, PASS.as_bytes());
        close(&mut packet);
        assert!(matches!(judge(&mut gate, &shared, &packet, PHONE, 10), Verdict::Dropped(_)));
    }

    #[test]
    fn a_wrong_check_sum_never_reaches_the_cap() {
        let shared = opened();
        let mut gate = Gate::new();
        for n in 1..=60u32 {
            let mut packet = right(n);
            let last = packet.len() - 1;
            packet[last] ^= 1;
            assert_eq!(judge(&mut gate, &shared, &packet, PHONE, u64::from(n)), dropped(Why::CheckSum));
        }
        assert_eq!(gate.signed, 0);
        assert_eq!(judge(&mut gate, &shared, &right(61), PHONE, 100), TAKEN_1);
        assert_eq!(shared.counts(), Counts { right: 1, wrong: 60, early: 0, capped: 0 });
    }

    #[test]
    fn junk_without_the_name_never_touches_the_cap() {
        let shared = opened();
        let mut gate = Gate::new();
        let mut seed = Seeded(0x9e37_79b9_7f4a_7c15);
        for n in 1..=100u32 {
            // Well made, well signed, with a stranger's name.
            let packet = made(&usual(b"strangers:name"), PASS.as_bytes(), number(n));
            assert_eq!(judge(&mut gate, &shared, &packet, PHONE, u64::from(n)), dropped(Why::NameWrong));
            let junk: Vec<u8> = (0..seed.below(600)).map(|_| seed.byte()).collect();
            assert!(matches!(judge(&mut gate, &shared, &junk, PHONE, u64::from(n)), Verdict::Dropped(_)));
        }
        assert_eq!(gate.signed, 0);
        assert_eq!(judge(&mut gate, &shared, &right(1), PHONE, 200), TAKEN_1);
    }

    #[test]
    fn the_51st_signature_in_a_second_is_dropped_and_the_next_second_is_free() {
        let shared = opened();
        let mut gate = Gate::new();
        // The same sender keeps its place, so room is never the limit here.
        for n in 1..=50u32 {
            assert_eq!(judge(&mut gate, &shared, &right(n), PHONE, 2000 + u64::from(n)), TAKEN_1, "knock {n}");
        }
        assert_eq!(judge(&mut gate, &shared, &right(51), PHONE, 2999), dropped(Why::Capped));
        // A wrong signature counts against the cap too, once its name is right.
        assert_eq!(gate.signed, 50);
        assert_eq!(judge(&mut gate, &shared, &right(51), PHONE, 3000), TAKEN_1);
        assert_eq!(shared.counts(), Counts { right: 51, wrong: 0, early: 0, capped: 1 });
        let wrong = made(&usual(&whole_name()), b"not the password of this session", number(52));
        for _ in 1..50 {
            assert_eq!(judge(&mut gate, &shared, &wrong, PHONE, 3001), dropped(Why::Signature));
        }
        assert_eq!(judge(&mut gate, &shared, &right(53), PHONE, 3002), dropped(Why::Capped));
    }

    #[test]
    fn an_indication_a_response_and_a_non_stun_packet_are_dropped() {
        let shared = opened();
        let mut gate = Gate::new();
        for kind in [0x0011u16, 0x0101, 0x0111, 0x0003, 0x4001, 0x8001] {
            let mut packet = right(1);
            packet[..2].copy_from_slice(&kind.to_be_bytes());
            assert_eq!(judge(&mut gate, &shared, &packet, PHONE, 0), dropped(Why::Header), "type {kind:#06x}");
        }
        // A wrong cookie, and a length that is not the packet's.
        let mut packet = right(1);
        packet[4] ^= 1;
        assert_eq!(judge(&mut gate, &shared, &packet, PHONE, 0), dropped(Why::Header));
        let mut packet = right(1);
        packet[3] = packet[3].wrapping_add(4);
        assert_eq!(judge(&mut gate, &shared, &packet, PHONE, 0), dropped(Why::Header));
        // A DTLS record, an RTP and an RTCP packet, and a short STUN header.
        let mut dtls = vec![22, 0xfe, 0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 40];
        dtls.resize(53, 7);
        let mut rtp = vec![0x80, 96, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1];
        rtp.resize(60, 0x65);
        let mut rtcp = vec![0x80, 200, 0, 6];
        rtcp.resize(28, 0);
        for packet in [dtls, rtp, rtcp] {
            assert_eq!(judge(&mut gate, &shared, &packet, PHONE, 0), dropped(Why::Header));
        }
        assert_eq!(judge(&mut gate, &shared, &[0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42], PHONE, 0), dropped(Why::Size));
        assert_eq!(gate.signed, 0);
    }

    #[test]
    fn the_compare_reads_all_20_bytes() {
        let made = [0x3c; SIGNATURE];
        assert!(same_signature(&made, &made));
        for at in 0..SIGNATURE {
            for bit in 0..8 {
                let mut sent = made;
                sent[at] ^= 1 << bit;
                assert!(!same_signature(&made, &sent), "byte {at}, bit {bit}");
            }
        }
    }

    // More of the shape, each with its reason.

    #[test]
    fn each_broken_shape_gives_its_reason() {
        let shared = opened();
        let mut gate = Gate::new();
        let name = whole_name();
        let rest = &usual(&name)[1..];

        // Under 20, and over 512.
        assert_eq!(judge(&mut gate, &shared, &[], PHONE, 0), dropped(Why::Size));
        assert_eq!(judge(&mut gate, &shared, &[0; 19], PHONE, 0), dropped(Why::Size));
        let mut attributes = usual(&name);
        attributes.push((0x8030, vec![0; 450]));
        let long = made(&attributes, PASS.as_bytes(), number(1));
        assert!(long.len() > LARGEST, "{}", long.len());
        assert_eq!(judge(&mut gate, &shared, &long, PHONE, 0), dropped(Why::Size));

        // A header alone: no signature.
        let mut alone = header(BINDING_REQUEST, number(1));
        set_length(&mut alone, 0);
        assert_eq!(judge(&mut gate, &shared, &alone, PHONE, 0), dropped(Why::NoSignature));

        // An attribute whose value runs past the end.
        let mut past = header(BINDING_REQUEST, number(1));
        past.extend_from_slice(&[0x80, 0x30, 0, 200, 0, 0, 0, 0]);
        set_length(&mut past, 8);
        assert_eq!(judge(&mut gate, &shared, &past, PHONE, 0), dropped(Why::Walk));

        // No name before the signature.
        let packet = made(rest, PASS.as_bytes(), number(1));
        assert_eq!(judge(&mut gate, &shared, &packet, PHONE, 0), dropped(Why::NoName));

        // A signature of 16 bytes.
        let mut short = header(BINDING_REQUEST, number(1));
        for (kind, value) in usual(&name) {
            put_attribute(&mut short, kind, &value);
        }
        put_attribute(&mut short, MESSAGE_INTEGRITY, &[0; 16]);
        close(&mut short);
        assert_eq!(judge(&mut gate, &shared, &short, PHONE, 0), dropped(Why::SignatureShape));

        // A check sum before the signature.
        let mut early_sum = header(BINDING_REQUEST, number(1));
        for (kind, value) in usual(&name) {
            put_attribute(&mut early_sum, kind, &value);
        }
        close(&mut early_sum);
        sign(&mut early_sum, PASS.as_bytes());
        let body = early_sum.len() - HEADER;
        set_length(&mut early_sum, body);
        assert_eq!(judge(&mut gate, &shared, &early_sum, PHONE, 0), dropped(Why::Order));

        // No check sum after the signature.
        let mut no_sum = header(BINDING_REQUEST, number(1));
        for (kind, value) in usual(&name) {
            put_attribute(&mut no_sum, kind, &value);
        }
        sign(&mut no_sum, PASS.as_bytes());
        assert!(library_takes(&no_sum, THEIRS), "the library itself would read it");
        assert_eq!(judge(&mut gate, &shared, &no_sum, PHONE, 0), dropped(Why::AfterSignature));

        // A check sum of 8 bytes.
        let mut wide = header(BINDING_REQUEST, number(1));
        for (kind, value) in usual(&name) {
            put_attribute(&mut wide, kind, &value);
        }
        sign(&mut wide, PASS.as_bytes());
        put_attribute(&mut wide, FINGERPRINT, &[0; 8]);
        let body = wide.len() - HEADER;
        set_length(&mut wide, body);
        assert_eq!(judge(&mut gate, &shared, &wide, PHONE, 0), dropped(Why::AfterSignature));

        assert_eq!(gate.signed, 0);
        assert_eq!(shared.counts().wrong, 10);
    }

    #[test]
    fn the_check_sum_is_crc_32_as_the_standard_says() {
        // The usual check value of CRC-32 (ISO HDLC), and the empty input.
        assert_eq!(check_sum(b"123456789"), 0xcbf4_3926);
        assert_eq!(check_sum(b""), 0);
        // The library's own check sum, on a check it made, is the gate's.
        let check = real_check();
        let at = check.packet.len() - LINE - CHECK_SUM;
        let sent = u32::from_be_bytes(check.packet[at + LINE..].try_into().unwrap());
        assert_eq!(check_sum(&check.packet[..at]) ^ FINGERPRINT_XOR, sent);
    }

    #[test]
    fn the_shared_state_opens_once_shuts_and_opens_again() {
        let shared = Shared::new();
        assert!(!shared.open_again(), "no answer yet");
        assert!(shared.answer_in(OURS.as_bytes(), THEIRS.as_bytes(), PASS.as_bytes()));
        assert_eq!(shared.stage(), Stage::Open);
        assert!(!shared.answer_in(OURS.as_bytes(), b"other", PASS.as_bytes()), "set once");
        assert!(!shared.open_again(), "not shut");
        shared.shut();
        assert!(shared.open_again());
        assert_eq!(shared.stage(), Stage::Open);
        // The name set once is the one read.
        assert_eq!(judge(&mut Gate::new(), &shared, &right(1), PHONE, 0), TAKEN_1);

        // Shut before the answer: the answer does not open it.
        let shut_first = Shared::new();
        shut_first.shut();
        assert!(!shut_first.answer_in(OURS.as_bytes(), THEIRS.as_bytes(), PASS.as_bytes()));
        assert_eq!(shut_first.stage(), Stage::Shut);
    }

    #[test]
    fn a_name_or_password_out_of_bounds_opens_no_gate() {
        let long = [b'a'; HALF_MOST + 1];
        let longest = [b'a'; HALF_MOST];
        let cases: [(&[u8], &[u8], &[u8]); 7] = [
            (b"", THEIRS.as_bytes(), PASS.as_bytes()),
            (OURS.as_bytes(), b"", PASS.as_bytes()),
            (b"ou:rs", THEIRS.as_bytes(), PASS.as_bytes()),
            (OURS.as_bytes(), b"th:", PASS.as_bytes()),
            (&long, THEIRS.as_bytes(), PASS.as_bytes()),
            (OURS.as_bytes(), THEIRS.as_bytes(), b""),
            (OURS.as_bytes(), THEIRS.as_bytes(), &[b'p'; PASSWORD_MOST + 1]),
        ];
        for (ours, theirs, password) in cases {
            let shared = Shared::new();
            assert!(!shared.answer_in(ours, theirs, password));
            assert_eq!(shared.stage(), Stage::BeforeAnswer);
        }
        let shared = Shared::new();
        assert!(shared.answer_in(&longest, &longest, &[b'p'; PASSWORD_MOST]));
    }

    #[test]
    fn a_knocked_sender_keeps_its_place_and_its_time() {
        let shared = opened();
        let mut gate = Gate::new();
        assert_eq!(judge(&mut gate, &shared, &right(1), PHONE, 70_000), TAKEN_1);
        assert_eq!(judge(&mut gate, &shared, &right(2), PHONE, 70_400), TAKEN_1);
        let [first, second] = shared.knocked();
        assert_eq!(second, None);
        let first = first.unwrap();
        assert_eq!(SocketAddr::V4(first.address()), PHONE);
        assert_eq!(first.age_ms(70_400), 400);
        assert_eq!(first.age_ms(75_000), 5000);
        // The stamp keeps 16 bits: an age across its wrap is still right.
        assert_eq!(first.age_ms(70_000 + 65_535), 65_535);
        // Taken off as it was read; a stale copy takes nothing off.
        assert!(shared.take_off(first));
        assert!(!shared.take_off(first));
        assert!(!shared.is_knocked(PHONE));
    }

    // S8: only yes or no.

    #[test]
    fn every_length_from_0_to_2000_of_random_bytes_gives_only_yes_or_no() {
        let shared = opened();
        let mut gate = Gate::new();
        let mut seed = Seeded(0x2545_f491_4f6c_dd1d);
        let name = whole_name();
        for length in 0..=2000usize {
            for round in 0..4u64 {
                let mut packet: Vec<u8> = (0..length).map(|_| seed.byte()).collect();
                // Some start as a binding request with the packet's length, and some carry the
                // right name too, so the walk and the name are reached and not only the header.
                if round >= 1 && length >= HEADER {
                    packet[..2].copy_from_slice(&BINDING_REQUEST.to_be_bytes());
                    packet[2..4].copy_from_slice(&((length - HEADER) as u16).to_be_bytes());
                    packet[4..8].copy_from_slice(&COOKIE);
                }
                if round >= 2 && length >= HEADER + LINE + name.len() {
                    let mut line = USERNAME.to_be_bytes().to_vec();
                    line.extend_from_slice(&(name.len() as u16).to_be_bytes());
                    line.extend_from_slice(&name);
                    packet[HEADER..HEADER + line.len()].copy_from_slice(&line);
                }
                let verdict = judge(&mut gate, &shared, &packet, PHONE, length as u64 * 4 + round);
                assert!(matches!(verdict, Verdict::Dropped(_)), "length {length}, round {round}: {verdict:?}");
            }
        }
        assert_eq!(shared.counts().right, 0);
    }

    /// One change to a right check: a byte changed (sometimes with the check sum made right again,
    /// so the signature is reached), the packet cut short, bytes added, or one attribute's length
    /// changed.
    fn changed(packet: &[u8], seed: &mut Seeded) -> Vec<u8> {
        let mut packet = packet.to_vec();
        match seed.below(5) {
            0 => {
                let at = seed.below(packet.len());
                packet[at] ^= 1 << seed.below(8);
            }
            1 => {
                // A byte before the check sum, and the check sum made again over the change.
                let sum_at = packet.len() - LINE - CHECK_SUM;
                let at = HEADER + seed.below(sum_at - HEADER);
                packet[at] ^= 1 << seed.below(8);
                let sum = check_sum(&packet[..sum_at]) ^ FINGERPRINT_XOR;
                packet[sum_at + LINE..].copy_from_slice(&sum.to_be_bytes());
            }
            2 => packet.truncate(seed.below(packet.len())),
            3 => {
                for _ in 0..=seed.below(16) {
                    packet.push(seed.byte());
                }
            }
            _ => {
                // The lines of the attributes, as they lie, then one of their lengths changed.
                let mut lines = Vec::new();
                let mut at = HEADER;
                while at < packet.len() {
                    lines.push(at);
                    let length = usize::from(u16::from_be_bytes([packet[at + 2], packet[at + 3]]));
                    at += LINE + length.div_ceil(4) * 4;
                }
                let at = lines[seed.below(lines.len())] + 2;
                let old = u16::from_be_bytes([packet[at], packet[at + 1]]);
                let mut new = old;
                while new == old {
                    new = (seed.next() % 600) as u16;
                }
                packet[at..at + 2].copy_from_slice(&new.to_be_bytes());
            }
        }
        packet
    }

    #[test]
    fn ten_thousand_real_checks_with_one_byte_or_one_length_changed_give_only_yes_or_no() {
        let shared = opened();
        let mut gate = Gate::new();
        let mut seed = Seeded(0x0bad_5eed_1234_5678);
        let mut signatures_reached = 0;
        for n in 0..10_000u32 {
            let mut attributes = usual(&whole_name());
            if seed.below(2) == 0 {
                attributes.push((0xc057, vec![0, 1, 0, seed.byte()]));
            }
            if seed.below(2) == 0 {
                attributes.insert(1, (0x0025, Vec::new()));
            }
            let packet = made(&attributes, PASS.as_bytes(), number(n));
            // Ten a second: under the cap, with the changed one counted too.
            let now = u64::from(n) * 100;
            let changed = changed(&packet, &mut seed);
            assert_ne!(changed, packet);
            let before = gate.signed;
            let verdict = judge(&mut gate, &shared, &changed, PHONE, now);
            assert!(matches!(verdict, Verdict::Dropped(_)), "check {n}: {verdict:?}");
            if gate.signed != before || verdict == dropped(Why::Signature) {
                signatures_reached += 1;
            }
            assert_eq!(judge(&mut gate, &shared, &packet, PHONE, now + 1), TAKEN_1, "check {n} unchanged");
            for knocked in shared.knocked().into_iter().flatten() {
                shared.take_off(knocked);
            }
        }
        assert_eq!(shared.counts().right, 10_000);
        // The run reached the signature itself, not only the cheap checks.
        assert!(signatures_reached > 1000, "{signatures_reached}");
    }
}
