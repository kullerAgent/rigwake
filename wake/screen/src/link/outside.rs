//! Stage 3, the silent port way: the PC's outside address (the design's "The PC's outside
//! address", rule S7; plan reading 11). Pure: the request's body, the strict read of the answer,
//! and the address kept from a session that really linked over it. The one request is made in
//! `signal/ask.rs`, the development build's only in step 1.
//!
//! The answer is read by its exact bytes: `{"n":"<our number>","ip":"<IPv4 in digits>"}`, or
//! `"ip":"v6"` for a caller on IPv6. Anything else is dropped, and says why in one word.

use std::net::Ipv4Addr;

use crate::crypto::{self, CryptoError};
use crate::link::policy::{Door, is_public};

/// The random bytes of a request's number: 16, written as 32 lowercase hex letters.
pub const NUMBER_BYTES: usize = 16;
/// The most bytes of the answer the helper reads. The longest right answer is 63 bytes. A read
/// that fills all 128 had more behind it, so it is dropped unread.
pub const ANSWER_MOST: usize = 128;

/// What comes before the number in the request and in the answer.
const NUMBER_HEAD: &[u8] = b"{\"n\":\"";
/// What comes between the number and the address in the answer.
const ADDRESS_HEAD: &[u8] = b"\",\"ip\":\"";
/// What ends the request and the answer.
const TAIL: &[u8] = b"\"}";
/// The answer's word for a caller on IPv6.
const V6: &[u8] = b"v6";

/// The number one request carries and its answer must echo: 32 lowercase hex letters from 16
/// fresh random bytes. *Why:* if a cache ever kept an answer, the next caller would get the last
/// caller's address; an answer with another number is never taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Number([u8; 2 * NUMBER_BYTES]);

impl Number {
    /// A new number, from the system's generator.
    pub fn fresh() -> Result<Number, CryptoError> {
        let mut bytes = [0u8; NUMBER_BYTES];
        let made = crypto::random(&mut bytes).map(|()| Number::of(&bytes));
        crypto::wipe(&mut bytes);
        made
    }

    /// The number of these bytes.
    pub fn of(bytes: &[u8; NUMBER_BYTES]) -> Number {
        const LETTERS: &[u8; 16] = b"0123456789abcdef";
        let mut letters = [0u8; 2 * NUMBER_BYTES];
        for (pair, byte) in letters.chunks_exact_mut(2).zip(bytes) {
            pair[0] = LETTERS[usize::from(byte >> 4)];
            pair[1] = LETTERS[usize::from(byte & 0x0f)];
        }
        Number(letters)
    }

    /// The 32 letters.
    pub fn letters(&self) -> &[u8] {
        &self.0
    }
}

/// The request's body, exactly: `{"n":"<the number>"}`.
pub fn request_body(number: &Number) -> String {
    let mut body = Vec::with_capacity(NUMBER_HEAD.len() + number.0.len() + TAIL.len());
    body.extend_from_slice(NUMBER_HEAD);
    body.extend_from_slice(&number.0);
    body.extend_from_slice(TAIL);
    // Every byte is plain ASCII: the two fixed parts and the hex letters.
    String::from_utf8_lossy(&body).into_owned()
}

/// Which outside address the helper takes from the answer (plan reading 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutsideRule {
    /// The installed rule, from step 2: one public IPv4 address. Run nowhere in step 1.
    Public,
    /// The development build's: only 127.0.0.1, the stand-in's answer to a loopback caller.
    #[cfg(feature = "dev")]
    Loopback,
}

impl OutsideRule {
    /// Whether `address` may be offered as the PC's outside address.
    pub fn allows(self, address: Ipv4Addr) -> bool {
        match self {
            OutsideRule::Public => is_public(address),
            #[cfg(feature = "dev")]
            OutsideRule::Loopback => address == Ipv4Addr::LOCALHOST,
        }
    }
}

/// Why an ask gave no address: one word for the log, and nothing of the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The whole ask took longer than its 2 s.
    Timeout,
    /// The request couldn't be made, or its connection broke.
    Network,
    /// The answer's status was not 200.
    Status,
    /// The answer was not the exact shape, or was too long to read.
    Shape,
    /// The answer did not echo our number.
    Number,
    /// The answer's address is one the rule does not take.
    Address,
    /// The caller came over IPv6: no IPv4 address to offer.
    V6,
}

impl Why {
    /// The word in the `outside` line.
    pub fn word(self) -> &'static str {
        match self {
            Why::Timeout => "timeout",
            Why::Network => "network",
            Why::Status => "status",
            Why::Shape => "shape",
            Why::Number => "number",
            Why::Address => "address",
            Why::V6 => "v6",
        }
    }
}

/// Reads the body of a 200 answer to the request with `number`: the address, if it is the exact
/// shape, echoes the number and `rule` takes the address; else why not.
pub fn read_answer(body: &[u8], number: &Number, rule: OutsideRule) -> Result<Ipv4Addr, Why> {
    // A read that filled all it may hold had more behind it: not a byte of it is looked at.
    if body.len() >= ANSWER_MOST {
        return Err(Why::Shape);
    }
    let rest = body.strip_prefix(NUMBER_HEAD).ok_or(Why::Shape)?;
    let (echoed, rest) = rest.split_at_checked(number.0.len()).ok_or(Why::Shape)?;
    let rest = rest.strip_prefix(ADDRESS_HEAD).ok_or(Why::Shape)?;
    let address = rest.strip_suffix(TAIL).ok_or(Why::Shape)?;
    // The echoed number and the address hold no quote: so a third field can't hide in either.
    if echoed.contains(&b'"') || address.contains(&b'"') {
        return Err(Why::Shape);
    }
    if echoed != number.0 {
        return Err(Why::Number);
    }
    if address == V6 {
        return Err(Why::V6);
    }
    let address = ipv4_in_digits(address).ok_or(Why::Shape)?;
    if rule.allows(address) { Ok(address) } else { Err(Why::Address) }
}

/// An IPv4 address written as the function writes it: four numbers of 0 to 255 in plain digits,
/// with no leading zero, between three dots. Nothing else: no name, no port, no space.
fn ipv4_in_digits(text: &[u8]) -> Option<Ipv4Addr> {
    let mut octets = [0u8; 4];
    let mut parts = text.split(|&byte| byte == b'.');
    for octet in &mut octets {
        let part = parts.next()?;
        let digits_only = !part.is_empty() && part.len() <= 3 && part.iter().all(u8::is_ascii_digit);
        if !digits_only || (part.len() > 1 && part[0] == b'0') {
            return None;
        }
        let value = part.iter().fold(0u16, |value, digit| value * 10 + u16::from(digit - b'0'));
        *octet = u8::try_from(value).ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(Ipv4Addr::from(octets))
}

/// Which address the offer names after an ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Used {
    /// The one the ask just gave.
    Fresh,
    /// The last one a session really linked over: the ask failed.
    Kept,
    /// None: the ask failed and nothing is kept, so the offer names home addresses only.
    HomeOnly,
}

impl Used {
    /// The word in the `outside` line.
    pub fn word(self) -> &'static str {
        match self {
            Used::Fresh => "fresh",
            Used::Kept => "kept",
            Used::HomeOnly => "none",
        }
    }
}

/// The last outside address a session really linked over, in memory only.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Kept(Option<Ipv4Addr>);

impl Kept {
    /// The address kept, if any.
    pub fn address(&self) -> Option<Ipv4Addr> {
        self.0
    }

    /// The address to offer after an ask, and which it is.
    pub fn choose(&self, asked: Result<Ipv4Addr, Why>) -> (Option<Ipv4Addr>, Used) {
        match (asked, self.0) {
            (Ok(fresh), _) => (Some(fresh), Used::Fresh),
            (Err(_), Some(kept)) => (Some(kept), Used::Kept),
            (Err(_), None) => (None, Used::HomeOnly),
        }
    }

    /// A session's link is up. `offered` is the outside address its offer named, and `door` the
    /// path its packets took. Only an address a session linked over, by the forwarded socket, is kept.
    pub fn linked(&mut self, offered: Option<Ipv4Addr>, door: Option<Door>) {
        if let (Some(address), Some(Door::Forwarded)) = (offered, door) {
            self.0 = Some(address);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up number's bytes, and its letters.
    const BYTES: [u8; NUMBER_BYTES] = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10];
    const LETTERS: &str = "0123456789abcdeffedcba9876543210";
    /// Two public resolver addresses that belong to no person (plan reading 3). Nothing is sent.
    const ONE: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);
    const NINE: Ipv4Addr = Ipv4Addr::new(9, 9, 9, 9);

    fn number() -> Number {
        Number::of(&BYTES)
    }

    /// An answer with `n` and `ip` as given, in the exact shape.
    fn answer(n: &str, ip: &str) -> Vec<u8> {
        format!("{{\"n\":\"{n}\",\"ip\":\"{ip}\"}}").into_bytes()
    }

    #[cfg(feature = "dev")]
    const DEV: OutsideRule = OutsideRule::Loopback;

    #[test]
    fn the_request_is_a_post_with_a_fresh_32_hex_number() {
        // The body is exactly the one field, the number in lowercase hex.
        assert_eq!(number().letters(), LETTERS.as_bytes());
        assert_eq!(request_body(&number()), format!("{{\"n\":\"{LETTERS}\"}}"));
        assert_eq!(request_body(&number()).len(), 40);
        // Each number is new: from 16 random bytes, 32 letters of 0-9 and a-f.
        let (first, second) = (Number::fresh().expect("random bytes"), Number::fresh().expect("random bytes"));
        assert_ne!(first, second);
        for fresh in [&first, &second] {
            assert_eq!(fresh.letters().len(), 32);
            assert!(fresh.letters().iter().all(|letter| matches!(letter, b'0'..=b'9' | b'a'..=b'f')), "{fresh:?}");
            let body = request_body(fresh);
            assert!(body.starts_with("{\"n\":\"") && body.ends_with("\"}") && body.len() == 40, "{body}");
        }
        // Every byte value comes out as its two letters.
        let all: Vec<u8> = (0..=255u8).collect();
        for chunk in all.chunks(NUMBER_BYTES) {
            let bytes: [u8; NUMBER_BYTES] = chunk.try_into().expect("16 bytes");
            let written: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            assert_eq!(Number::of(&bytes).letters(), written.as_bytes());
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn an_answer_without_our_number_is_dropped() {
        // Ours is taken.
        assert_eq!(read_answer(&answer(LETTERS, "127.0.0.1"), &number(), DEV), Ok(Ipv4Addr::LOCALHOST));
        // Another number, the stand-in's "number" mode (each letter moved by one), ours in capitals,
        // or none at all: never taken.
        let moved: String = LETTERS.bytes().map(|letter| if letter == b'f' { '0' } else if letter == b'9' { 'a' } else { char::from(letter + 1) }).collect();
        for other in [moved.as_str(), "00000000000000000000000000000000", "0123456789ABCDEFFEDCBA9876543210"] {
            assert_eq!(read_answer(&answer(other, "127.0.0.1"), &number(), DEV), Err(Why::Number), "{other}");
        }
        for broken in [
            b"{\"ip\":\"127.0.0.1\"}".to_vec(),
            answer("", "127.0.0.1"),
            answer(&LETTERS[..31], "127.0.0.1"),
            answer(&format!("{LETTERS}0"), "127.0.0.1"),
        ] {
            assert_eq!(read_answer(&broken, &number(), DEV), Err(Why::Shape), "{}", String::from_utf8_lossy(&broken));
        }
    }

    #[test]
    fn an_answer_with_a_third_field_a_name_two_addresses_or_a_port_is_dropped() {
        let rule = OutsideRule::Public;
        assert_eq!(read_answer(&answer(LETTERS, "1.1.1.1"), &number(), rule), Ok(ONE));
        let third = format!("{{\"n\":\"{LETTERS}\",\"ip\":\"1.1.1.1\",\"x\":1}}");
        let first_ip = format!("{{\"ip\":\"1.1.1.1\",\"n\":\"{LETTERS}\"}}");
        let spaced = format!("{{\"n\": \"{LETTERS}\",\"ip\":\"1.1.1.1\"}}");
        let twice = format!("{{\"n\":\"{LETTERS}\",\"ip\":\"1.1.1.1\",\"ip\":\"9.9.9.9\"}}");
        let line_end = format!("{{\"n\":\"{LETTERS}\",\"ip\":\"1.1.1.1\"}}\n");
        let mut bodies = vec![third.into_bytes(), first_ip.into_bytes(), spaced.into_bytes(), twice.into_bytes(), line_end.into_bytes()];
        for ip in [
            "one.example",
            "localhost",
            "1.1.1.1,9.9.9.9",
            "1.1.1.1 9.9.9.9",
            "1.1.1.1:443",
            "1.1.1.1/32",
            "1.1.1",
            "1.1.1.1.1",
            "01.1.1.1",
            "1.1.1.256",
            "1.1.1.-1",
            "+1.1.1.1",
            " 1.1.1.1",
            "1.1.1.1 ",
            "1..1.1",
            "",
            "0x1.1.1.1",
            "1.1.1.1\u{0}",
            "::1",
            "::ffff:1.1.1.1",
        ] {
            bodies.push(answer(LETTERS, ip));
        }
        for body in bodies {
            assert_eq!(read_answer(&body, &number(), rule), Err(Why::Shape), "{}", String::from_utf8_lossy(&body));
        }
        // Only the exact bytes are read: no field other than the two, in that order.
        assert_eq!(read_answer(&answer(LETTERS, "9.9.9.9"), &number(), rule), Ok(NINE));
    }

    #[test]
    fn the_installed_rule_takes_one_public_ipv4_and_no_other() {
        let rule = OutsideRule::Public;
        for public in [ONE, NINE] {
            assert!(rule.allows(public), "{public}");
            assert_eq!(read_answer(&answer(LETTERS, &public.to_string()), &number(), rule), Ok(public));
        }
        // Every block reading 3 lists is refused: private, shared, loopback, local, documentation,
        // test, many-to-one and reserved.
        for not_public in [
            Ipv4Addr::new(0, 0, 0, 0),
            Ipv4Addr::new(10, 1, 2, 3),
            Ipv4Addr::new(100, 64, 0, 1),
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(169, 254, 1, 1),
            Ipv4Addr::new(172, 16, 0, 1),
            Ipv4Addr::new(192, 0, 0, 1),
            Ipv4Addr::new(192, 0, 2, 1),
            Ipv4Addr::new(192, 168, 1, 1),
            Ipv4Addr::new(198, 18, 0, 1),
            Ipv4Addr::new(198, 51, 100, 1),
            Ipv4Addr::new(203, 0, 113, 1),
            Ipv4Addr::new(224, 0, 0, 1),
            Ipv4Addr::new(240, 0, 0, 1),
            Ipv4Addr::BROADCAST,
        ] {
            assert!(!rule.allows(not_public), "{not_public}");
            assert_eq!(read_answer(&answer(LETTERS, &not_public.to_string()), &number(), rule), Err(Why::Address), "{not_public}");
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_development_rule_takes_only_127_0_0_1() {
        assert!(DEV.allows(Ipv4Addr::LOCALHOST));
        assert_eq!(read_answer(&answer(LETTERS, "127.0.0.1"), &number(), DEV), Ok(Ipv4Addr::LOCALHOST));
        // The stand-in's "address" mode answers with a documentation address: refused, as is any
        // other, a public one too.
        for other in [Ipv4Addr::new(192, 0, 2, 1), Ipv4Addr::new(127, 0, 0, 2), Ipv4Addr::new(127, 1, 0, 1), ONE, NINE, Ipv4Addr::UNSPECIFIED] {
            assert!(!DEV.allows(other), "{other}");
            assert_eq!(read_answer(&answer(LETTERS, &other.to_string()), &number(), DEV), Err(Why::Address), "{other}");
        }
        // And the installed rule never takes the loopback one.
        assert!(!OutsideRule::Public.allows(Ipv4Addr::LOCALHOST));
    }

    #[test]
    fn v6_is_its_own_word() {
        for rule in [OutsideRule::Public, #[cfg(feature = "dev")] OutsideRule::Loopback] {
            assert_eq!(read_answer(&answer(LETTERS, "v6"), &number(), rule), Err(Why::V6));
            // Only the exact word: an IPv6 address, or the word in another case or with a space, is
            // no answer of the function's.
            for not_v6 in ["V6", "v6 ", " v6", "v4", "v66", "::1", "2001:db8::1"] {
                assert_eq!(read_answer(&answer(LETTERS, not_v6), &number(), rule), Err(Why::Shape), "{not_v6}");
            }
        }
        // The seven words of the `outside` line, each its own.
        let whys = [Why::Timeout, Why::Network, Why::Status, Why::Shape, Why::Number, Why::Address, Why::V6];
        let words: Vec<&str> = whys.iter().map(|why| why.word()).collect();
        assert_eq!(words, ["timeout", "network", "status", "shape", "number", "address", "v6"]);
    }

    #[test]
    fn more_than_128_bytes_is_dropped_unread() {
        assert_eq!(ANSWER_MOST, 128);
        let right = answer(LETTERS, "1.1.1.1");
        assert_eq!(right.len(), 55);
        // The longest right answer fits well inside.
        assert_eq!(answer(LETTERS, "255.255.255.255").len(), 63);
        assert_eq!(read_answer(&answer(LETTERS, "255.255.255.255"), &number(), OutsideRule::Public), Err(Why::Address));
        // A right answer with more behind it: the read stops at 128 bytes, and a read that filled them
        // all is dropped before a byte of it is looked at.
        for length in [ANSWER_MOST, ANSWER_MOST + 1, 2_000] {
            let mut long = right.clone();
            long.resize(length, b' ');
            assert_eq!(read_answer(&long, &number(), OutsideRule::Public), Err(Why::Shape), "{length}");
        }
        // Up to one byte less, a body is read (and this one is no exact answer).
        let mut padded = right.clone();
        padded.resize(ANSWER_MOST - 1, b' ');
        assert_eq!(read_answer(&padded, &number(), OutsideRule::Public), Err(Why::Shape));
        // Nothing at all is no answer either.
        assert_eq!(read_answer(b"", &number(), OutsideRule::Public), Err(Why::Shape));
    }

    #[test]
    fn a_failed_ask_offers_the_kept_address_or_home_only() {
        let nothing = Kept::default();
        assert_eq!(nothing.address(), None);
        assert_eq!(nothing.choose(Ok(ONE)), (Some(ONE), Used::Fresh));
        let mut kept = Kept::default();
        kept.linked(Some(NINE), Some(Door::Forwarded));
        assert_eq!(kept.address(), Some(NINE));
        // A fresh answer always wins over the kept one.
        assert_eq!(kept.choose(Ok(ONE)), (Some(ONE), Used::Fresh));
        for why in [Why::Timeout, Why::Network, Why::Status, Why::Shape, Why::Number, Why::Address, Why::V6] {
            assert_eq!(nothing.choose(Err(why)), (None, Used::HomeOnly), "{why:?}");
            assert_eq!(kept.choose(Err(why)), (Some(NINE), Used::Kept), "{why:?}");
        }
        assert_eq!([Used::Fresh, Used::Kept, Used::HomeOnly].map(Used::word), ["fresh", "kept", "none"]);
    }

    #[test]
    fn only_an_address_a_session_linked_over_is_kept() {
        let mut kept = Kept::default();
        // Asked and offered, but the link went by the home socket, or no path was told, or no
        // outside address was offered: nothing is kept.
        kept.linked(Some(ONE), Some(Door::Home));
        kept.linked(Some(ONE), None);
        kept.linked(None, Some(Door::Forwarded));
        assert_eq!(kept.address(), None);
        // Linked over the forwarded socket with the address in its offer: kept.
        kept.linked(Some(ONE), Some(Door::Forwarded));
        assert_eq!(kept.address(), Some(ONE));
        // A later session at home, or one with no outside address, leaves it as it is.
        kept.linked(Some(NINE), Some(Door::Home));
        kept.linked(None, Some(Door::Forwarded));
        assert_eq!(kept.address(), Some(ONE));
        // A later session away over another address keeps that one.
        kept.linked(Some(NINE), Some(Door::Forwarded));
        assert_eq!(kept.address(), Some(NINE));
    }
}
