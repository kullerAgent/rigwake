//! The `rws1` envelope that seals every ntfy message, and the session-start messages
//! inside it: seal and open (raw DEFLATE, AES-256-GCM, base64url), the message texts, and
//! the rules for which `start` and `answer` the helper acts on.
//!
//! Spec: "The envelope (rws1)", "Messages" and "Acceptance rules".

use std::collections::VecDeque;

use serde_json::{Map, Value};

use crate::crypto::{self, AesGcmKey, CryptoError};
use crate::timer::{Times, Want, or_null};
use crate::{base64, json};

/// A sealed body over this many bytes is refused by the sealer: a bug, not a runtime condition.
pub const MAX_BODY: usize = 4_096;
/// Opening refuses anything that would inflate past this many bytes.
pub const MAX_PLAIN: usize = 32 * 1024;
/// Every message must be within this many seconds of the receiver's clock.
pub const FRESH_S: u64 = 60;
/// How many accepted session ids the helper remembers.
pub const SEEN_MOST: usize = 64;

/// The bytes of an AES-GCM tag: the shortest sealed part there can be.
const TAG: usize = 16;
/// DEFLATE's middle level, as zlib's default (the page's CompressionStream uses that too).
const LEVEL: u8 = 6;

/// Which way a message goes. Each way has its own key and additional data, so a message
/// can't be reflected back at its sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// Phone to PC, on `u`.
    Up,
    /// PC to phone, on `d`.
    Down,
}

impl Way {
    /// HKDF's info for this way's key.
    pub fn info(self) -> &'static [u8] {
        match self {
            Way::Up => b"rws1 up",
            Way::Down => b"rws1 down",
        }
    }

    /// The additional data every message this way is sealed with.
    pub fn additional_data(self) -> &'static [u8] {
        match self {
            Way::Up => b"rws1|up",
            Way::Down => b"rws1|down",
        }
    }
}

/// The two direction keys of a pairing, held by CNG.
pub struct Keys {
    up: AesGcmKey,
    down: AesGcmKey,
}

impl Keys {
    /// `K_up` and `K_down` from the pairing key `k`: HKDF-SHA256 with the all-zero salt and
    /// the way's info. The derived bytes are wiped once CNG holds them.
    pub fn derive(k: &[u8; 32]) -> Result<Keys, CryptoError> {
        let mut up = crypto::hkdf_sha256_32(k, Way::Up.info())?;
        let keys = crypto::hkdf_sha256_32(k, Way::Down.info()).and_then(|mut down| {
            let keys = Keys::from_direction_keys(&up, &down);
            crypto::wipe(&mut down);
            keys
        });
        crypto::wipe(&mut up);
        keys
    }

    /// Keys from the two direction keys' bytes.
    fn from_direction_keys(up: &[u8; 32], down: &[u8; 32]) -> Result<Keys, CryptoError> {
        Ok(Keys { up: AesGcmKey::new(up)?, down: AesGcmKey::new(down)? })
    }

    fn key(&self, way: Way) -> &AesGcmKey {
        match way {
            Way::Up => &self.up,
            Way::Down => &self.down,
        }
    }
}

/// Why a plain text wasn't sealed.
#[derive(Debug, PartialEq)]
pub enum SealError {
    /// The body would be this many bytes, over `MAX_BODY`.
    TooLarge(usize),
    /// A crypto call failed; its text.
    Crypto(String),
}

/// Seals `plain` for one way: raw DEFLATE, then AES-256-GCM under a fresh random 12-byte
/// nonce with the way's additional data. Gives `rws1.<nonce>.<ciphertext and tag>`, both
/// parts base64url. The nonce is always made here; no caller can supply one.
pub fn seal(keys: &Keys, way: Way, plain: &str) -> Result<String, SealError> {
    let packed = miniz_oxide::deflate::compress_to_vec(plain.as_bytes(), LEVEL);
    let mut nonce = [0u8; 12];
    crypto::random(&mut nonce).map_err(|error| SealError::Crypto(error.0))?;
    let sealed = keys.key(way).seal(&nonce, way.additional_data(), &packed).map_err(|error| SealError::Crypto(error.0))?;
    let body = join_body(&nonce, &sealed);
    if body.len() > MAX_BODY {
        return Err(SealError::TooLarge(body.len()));
    }
    Ok(body)
}

/// Opens a body sealed for `way`, or gives None. It decrypts first, so nothing sealed
/// without the key reaches the inflate; then it inflates up to `MAX_PLAIN` bytes and reads
/// strict UTF-8. It never logs: a failure says nothing about the body.
pub fn open(keys: &Keys, way: Way, body: &str) -> Option<String> {
    let (nonce, sealed) = split_body(body)?;
    let packed = keys.key(way).open(&nonce, way.additional_data(), &sealed)?;
    let plain = miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, MAX_PLAIN).ok()?;
    String::from_utf8(plain).ok()
}

/// A body's nonce and sealed part: exactly three parts split by dots, the first `rws1`,
/// then a 12-byte nonce and at least a tag's 16 bytes, both base64url without padding.
pub fn split_body(body: &str) -> Option<([u8; 12], Vec<u8>)> {
    let mut parts = body.split('.');
    let (Some("rws1"), Some(nonce), Some(sealed), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let nonce = <[u8; 12]>::try_from(base64::decode_url(nonce)?).ok()?;
    let sealed = base64::decode_url(sealed)?;
    (sealed.len() >= TAG).then_some((nonce, sealed))
}

/// The body for a nonce and a sealed part: `rws1.<nonce>.<sealed>`.
pub fn join_body(nonce: &[u8; 12], sealed: &[u8]) -> String {
    format!("rws1.{}.{}", base64::encode_url(nonce), base64::encode_url(sealed))
}

/// A session id: 8 bytes the phone chose, written as 16 lowercase hex characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Sid([u8; 8]);

impl Sid {
    /// Reads exactly 16 lowercase hex characters.
    pub fn parse(hex: &str) -> Option<Sid> {
        let digits = hex.as_bytes();
        if digits.len() != 16 {
            return None;
        }
        let mut bytes = [0u8; 8];
        for (byte, pair) in bytes.iter_mut().zip(digits.chunks(2)) {
            *byte = nibble(pair[0])? << 4 | nibble(pair[1])?;
        }
        Some(Sid(bytes))
    }

    /// The 16 lowercase hex characters.
    pub fn hex(&self) -> String {
        self.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The 8 bytes, as the bond's transcript hash takes them.
    pub fn bytes(&self) -> [u8; 8] {
        self.0
    }
}

/// The value of one lowercase hex digit.
fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

/// The form of a `start`, and so of the `offer` that answers it (stage 3, "The session start,
/// form 2"). Both forms share the seen list and the newest `t`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// `{"y":"start","sid","t"}`: today's start. Its offer is today's, home addresses only.
    One,
    /// `{"y":"start","sid","t","v":2}`. Its offer says `away`.
    Two,
}

impl Form {
    /// The form's number, for the log.
    pub fn number(self) -> u8 {
        match self {
            Form::One => 1,
            Form::Two => 2,
        }
    }
}

/// A message from the phone, on `u`, already opened.
#[derive(Debug, Clone, PartialEq)]
pub enum Up {
    /// `{"y":"start","sid","t"}` (form 1) or `{"y":"start","sid","t","v":2}` (form 2): the phone
    /// wants a session.
    Start { sid: Sid, t: u64, form: Form },
    /// `{"y":"answer","sid","t","sdp"}`: the phone's answer to an offer.
    Answer { sid: Sid, t: u64, sdp: String },
    /// `{"y":"timer_ask","sid","t"}`: the phone asks for the Timer's times. Or
    /// `{"y":"timer_set","sid","t","n","once","sleep","wake"}`: it sets them, the whole set at once,
    /// built on count `n`. `once` is null or unix seconds, and each rule is `{"on","at","days"}`.
    Timer { sid: Sid, t: u64, want: Want },
}

/// Reads a phone's message: exactly the fields of a `start` of either form, an `answer` or one of the
/// Timer's two, `sid` 16 lowercase hex characters, `t` a whole number of seconds (a float is refused),
/// `v` the whole number 2 and nothing else, `sdp` text.
pub fn parse_up(plain: &str) -> Option<Up> {
    if let Some(fields) = json::exact(plain, &["y", "sid", "t", "n", "once", "sleep", "wake"]) {
        let (sid, t) = sid_and_t(&fields, "timer_set")?;
        let want = Want::Set { n: fields.get("n")?.as_u64()?, times: Times::read(&fields)? };
        return Some(Up::Timer { sid, t, want });
    }
    if let Some(fields) = json::exact(plain, &["y", "sid", "t"]) {
        if let Some((sid, t)) = sid_and_t(&fields, "timer_ask") {
            return Some(Up::Timer { sid, t, want: Want::Times });
        }
        let (sid, t) = sid_and_t(&fields, "start")?;
        return Some(Up::Start { sid, t, form: Form::One });
    }
    if let Some(fields) = json::exact(plain, &["y", "sid", "t", "v"]) {
        let (sid, t) = sid_and_t(&fields, "start")?;
        if fields.get("v")?.as_u64()? != 2 {
            return None;
        }
        return Some(Up::Start { sid, t, form: Form::Two });
    }
    let fields = json::exact(plain, &["y", "sid", "t", "sdp"])?;
    let (sid, t) = sid_and_t(&fields, "answer")?;
    let sdp = fields.get("sdp")?.as_str()?.to_owned();
    Some(Up::Answer { sid, t, sdp })
}

/// A message's `sid` and `t`, if its `y` is `kind`.
fn sid_and_t(fields: &Map<String, Value>, kind: &str) -> Option<(Sid, u64)> {
    if fields.get("y")?.as_str()? != kind {
        return None;
    }
    let sid = Sid::parse(fields.get("sid")?.as_str()?)?;
    let t = fields.get("t")?.as_u64()?;
    Some((sid, t))
}

/// Why the helper says `no` to a start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoReason {
    /// `no_encoder`: this PC's encoder can't be used.
    NoEncoder,
    /// `error`: anything else that kept the session from starting.
    Error,
}

impl NoReason {
    fn text(self) -> &'static str {
        match self {
            NoReason::NoEncoder => "no_encoder",
            NoReason::Error => "error",
        }
    }
}

/// A message from the helper, on `d`, before it is sealed.
#[derive(Debug, Clone, PartialEq)]
pub enum Down {
    /// `{"y":"offer","sid","t","sdp"}`: the helper's offer for a form 1 start, `away` None. For a
    /// form 2 start `{"y":"offer","sid","t","sdp","away"}`, `away` whether the PC may go away from
    /// home.
    Offer { sid: Sid, t: u64, sdp: String, away: Option<bool> },
    /// `{"y":"no","sid","t","r"}`: no session for this start.
    No { sid: Sid, t: u64, reason: NoReason },
    /// `{"y":"timer","sid","t","n","once","sleep","wake","next_sleep","next_wake","zone"}`: the answer
    /// to both of the Timer's messages, with the times as they are kept now and their count. `sid` is
    /// the asker's. The next sleep and wake are unix seconds, or null for none; a next sleep at or
    /// before `t` is one that waits. `zone` is how many minutes the PC's clock is ahead of UTC now, or
    /// null when Windows can't say.
    Timer { sid: Sid, t: u64, n: u64, times: Times, next_sleep: Option<u64>, next_wake: Option<u64>, zone: Option<i64> },
}

/// The helper's message as JSON text, with the fields in the spec's order.
pub fn down_text(message: &Down) -> String {
    match message {
        Down::Offer { sid, t, sdp, away: None } => {
            json::object(&[("y", "offer".into()), ("sid", sid.hex().into()), ("t", (*t).into()), ("sdp", sdp.as_str().into())])
        }
        Down::Offer { sid, t, sdp, away: Some(away) } => json::object(&[
            ("y", "offer".into()),
            ("sid", sid.hex().into()),
            ("t", (*t).into()),
            ("sdp", sdp.as_str().into()),
            ("away", (*away).into()),
        ]),
        Down::No { sid, t, reason } => {
            json::object(&[("y", "no".into()), ("sid", sid.hex().into()), ("t", (*t).into()), ("r", reason.text().into())])
        }
        Down::Timer { sid, t, n, times, next_sleep, next_wake, zone } => {
            let mut fields = vec![("y", "timer".into()), ("sid", sid.hex().into()), ("t", (*t).into()), ("n", (*n).into())];
            fields.extend(times.fields());
            fields.extend([("next_sleep", or_null(*next_sleep)), ("next_wake", or_null(*next_wake))]);
            fields.push(("zone", zone.map_or(Value::Null, Value::from)));
            json::object(&fields)
        }
    }
}

/// Why a `start` or an `answer` was refused. It goes to the log; the message's content never does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// More than `FRESH_S` from the helper's clock, either way.
    Stale,
    /// A `start` whose `t` isn't later than the newest accepted.
    NotNewer,
    /// A `start` from before this process started.
    BeforeStart,
    /// A `start` whose `sid` was accepted before.
    Replayed,
    /// An `answer` for no session, another session, or one already answered.
    NotWaiting,
}

/// What the helper remembers of the starts it accepted.
#[derive(Debug, Clone)]
pub struct Remembered {
    /// The newest accepted `t`. Saved in screen-state.json, so it survives restarts.
    pub newest_t: Option<u64>,
    /// When this process started, in unix seconds.
    pub process_start: u64,
    /// The last `SEEN_MOST` accepted sids, oldest first. In memory only.
    seen: VecDeque<Sid>,
}

impl Remembered {
    /// The memory at a process start: the saved newest `t`, and no sids.
    pub fn new(newest_t: Option<u64>, process_start: u64) -> Remembered {
        Remembered { newest_t, process_start, seen: VecDeque::with_capacity(SEEN_MOST) }
    }

    /// Remembers an accepted start: its `t` becomes the newest (it is never moved back),
    /// and its `sid` pushes out the oldest past `SEEN_MOST`.
    pub fn remember(&mut self, sid: Sid, t: u64) {
        self.newest_t = Some(self.newest_t.map_or(t, |newest| newest.max(t)));
        if self.seen.len() == SEEN_MOST {
            self.seen.pop_front();
        }
        self.seen.push_back(sid);
    }

    /// Forgets both, for a new pairing.
    pub fn forget(&mut self) {
        self.newest_t = None;
        self.seen.clear();
    }
}

/// True when `t` is at most `FRESH_S` from `now`, either way. Both in unix seconds.
pub fn fresh(t: u64, now: u64) -> bool {
    t.abs_diff(now) <= FRESH_S
}

/// Whether the helper acts on a `start`, by the spec's rules in this order: fresh, not
/// before this process started, later than the newest accepted `t`, a `sid` not seen.
pub fn accept_start(sid: Sid, t: u64, now: u64, remembered: &Remembered) -> Result<(), Refusal> {
    if !fresh(t, now) {
        return Err(Refusal::Stale);
    }
    if t < remembered.process_start {
        return Err(Refusal::BeforeStart);
    }
    if remembered.newest_t.is_some_and(|newest| t <= newest) {
        return Err(Refusal::NotNewer);
    }
    if remembered.seen.contains(&sid) {
        return Err(Refusal::Replayed);
    }
    Ok(())
}

/// Whether the helper acts on an `answer`: fresh, and for the session `waiting` for one.
/// The caller stops waiting after the first Ok, so a refused answer never uses up the turn.
pub fn accept_answer(sid: Sid, t: u64, now: u64, waiting: Option<Sid>) -> Result<(), Refusal> {
    if !fresh(t, now) {
        return Err(Refusal::Stale);
    }
    if waiting != Some(sid) {
        return Err(Refusal::NotWaiting);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timer::Rule;

    /// The shared vectors, which the page's tests and wake/tools/screen-vectors.mjs read too.
    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../screen-vectors.json")).unwrap()
    }

    /// Bytes from hex digits. Test data only.
    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
    }

    fn key32(value: &Value) -> [u8; 32] {
        hex(value.as_str().unwrap()).try_into().unwrap()
    }

    fn way_of(value: &Value) -> Way {
        match value.as_str() {
            Some("up") => Way::Up,
            Some("down") => Way::Down,
            other => panic!("not a way: {other:?}"),
        }
    }

    fn other(way: Way) -> Way {
        match way {
            Way::Up => Way::Down,
            Way::Down => Way::Up,
        }
    }

    fn list<'a>(vectors: &'a Value, name: &str) -> &'a Vec<Value> {
        vectors[name].as_array().unwrap()
    }

    /// Key A's direction keys: every sealed vector is under them.
    fn keys_a() -> Keys {
        Keys::derive(&key32(&vectors()["key"])).unwrap()
    }

    fn sid(text: &str) -> Sid {
        Sid::parse(text).unwrap()
    }

    const T: u64 = 1_765_000_000;

    #[test]
    fn derives_the_vector_keys() {
        assert_eq!(Way::Up.info(), b"rws1 up");
        assert_eq!(Way::Down.info(), b"rws1 down");
        assert_eq!(Way::Up.additional_data(), b"rws1|up");
        assert_eq!(Way::Down.additional_data(), b"rws1|down");
        let vectors = vectors();
        for (k, keys) in [(&vectors["key"], &vectors["keys"]), (&vectors["dev"]["k"], &vectors["dev"]["keys"])] {
            let k = key32(k);
            for (way, name) in [(Way::Up, "up"), (Way::Down, "down")] {
                assert_eq!(crypto::hkdf_sha256_32(&k, way.info()).unwrap(), key32(&keys[name]), "{name}");
            }
            // And the keys Keys::derive holds are those: what one seals, the other opens.
            let derived = Keys::derive(&k).unwrap();
            let given = Keys::from_direction_keys(&key32(&keys["up"]), &key32(&keys["down"])).unwrap();
            for way in [Way::Up, Way::Down] {
                assert_eq!(open(&given, way, &seal(&derived, way, "there").unwrap()).as_deref(), Some("there"));
                assert_eq!(open(&derived, way, &seal(&given, way, "back").unwrap()).as_deref(), Some("back"));
            }
        }
    }

    #[test]
    fn opens_every_sealed_vector() {
        let vectors = vectors();
        let keys = keys_a();
        let sealed = list(&vectors, "sealed");
        for maker in ["js", "rust"] {
            for way in ["up", "down"] {
                let found = sealed.iter().any(|entry| entry["maker"] == maker && entry["way"] == way);
                assert!(found, "no {maker} entry for {way}");
            }
        }
        for entry in sealed {
            let way = way_of(&entry["way"]);
            let body = entry["body"].as_str().unwrap();
            let plain = entry["plain"].as_str().unwrap();
            let name = format!("{} {} {}", entry["maker"], entry["way"], plain.chars().take(24).collect::<String>());
            assert!(body.len() <= MAX_BODY, "{name}");
            assert_eq!(open(&keys, way, body).as_deref(), Some(plain), "{name}");
            assert_eq!(open(&keys, other(way), body), None, "{name}: the other way");
        }
    }

    #[test]
    fn refuses_every_bad_sealed_vector() {
        let vectors = vectors();
        let keys = keys_a();
        let bad = list(&vectors, "badSealed");
        assert!(bad.len() >= 20);
        for entry in bad {
            let body = entry["body"].as_str().unwrap();
            assert_eq!(open(&keys, way_of(&entry["way"]), body), None, "{}", entry["why"]);
        }
    }

    #[test]
    fn seal_then_open_round_trips() {
        let keys = keys_a();
        let plain = "{\"y\":\"answer\",\"sid\":\"0123456789abcdef\",\"t\":1765000000,\"sdp\":\"v=0\\r\\na=x:\\\"q\\\" \u{fc}\"}";
        for way in [Way::Up, Way::Down] {
            let body = seal(&keys, way, plain).unwrap();
            let (nonce, sealed) = split_body(&body).unwrap();
            assert_eq!(body, join_body(&nonce, &sealed));
            assert!(body.starts_with("rws1.") && body.len() <= MAX_BODY);
            assert_eq!(open(&keys, way, &body).as_deref(), Some(plain));
            let again = seal(&keys, way, plain).unwrap();
            assert_ne!(split_body(&again).unwrap().0, nonce, "a fresh nonce each time");
            assert_eq!(open(&keys, way, &again).as_deref(), Some(plain));
        }
        // Nothing at all, characters of two, three and four bytes, and a leading byte order
        // mark, which is kept (the page keeps it too).
        for plain in ["", "Gr\u{fc}\u{df}e, \u{753b}\u{9762} \u{2713} \u{1f5a5}", "\u{feff}{}"] {
            assert_eq!(open(&keys, Way::Down, &seal(&keys, Way::Down, plain).unwrap()).as_deref(), Some(plain));
        }
    }

    #[test]
    fn a_body_over_4096_is_refused() {
        let keys = keys_a();
        assert_eq!(MAX_BODY, 4096);
        // Noise as base64url text hardly compresses, so the body grows with the plain text, by
        // a character or two each step. The noise is fixed (xorshift), so the test never changes.
        let mut x = 2_463_534_242u32;
        let noise: Vec<u8> = (0..4800)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let text = base64::encode_url(&noise);
        let mut longest = 0;
        let mut refused = 0;
        for length in 3900..=4200 {
            match seal(&keys, Way::Up, &text[..length]) {
                Ok(body) => longest = longest.max(body.len()),
                Err(SealError::TooLarge(size)) => {
                    assert!(size > MAX_BODY, "{size}");
                    refused += 1;
                }
                Err(error) => panic!("{error:?}"),
            }
        }
        assert!(refused > 0, "the longest plains are refused");
        assert_eq!(longest, MAX_BODY, "a body of exactly 4096 is sealed");
        assert!(matches!(seal(&keys, Way::Up, &text), Err(SealError::TooLarge(_))));
    }

    #[test]
    fn inflate_stops_at_32_kb() {
        let keys = keys_a();
        assert_eq!(MAX_PLAIN, 32 * 1024);
        // The limit counts UTF-8 bytes: 32 KB of ASCII, and the same bytes as two-byte characters.
        for most in ["a".repeat(MAX_PLAIN), "\u{e9}".repeat(MAX_PLAIN / 2)] {
            let body = seal(&keys, Way::Down, &most).unwrap();
            assert_eq!(open(&keys, Way::Down, &body).as_deref(), Some(most.as_str()));
            let over = seal(&keys, Way::Down, &(most + "a")).unwrap();
            assert_eq!(open(&keys, Way::Down, &over), None);
        }
        let far = seal(&keys, Way::Down, &"a".repeat(1 << 20)).unwrap();
        assert_eq!(open(&keys, Way::Down, &far), None);
    }

    #[test]
    fn the_other_ways_key_fails() {
        let keys = keys_a();
        let another_pairing = Keys::derive(&key32(&vectors()["pairing"][1]["k"])).unwrap();
        for way in [Way::Up, Way::Down] {
            let body = seal(&keys, way, "{}").unwrap();
            let (nonce, sealed) = split_body(&body).unwrap();
            assert!(keys.key(way).open(&nonce, way.additional_data(), &sealed).is_some());
            // The other way's key with this way's additional data, and the other way round.
            assert!(keys.key(other(way)).open(&nonce, way.additional_data(), &sealed).is_none());
            assert!(keys.key(way).open(&nonce, other(way).additional_data(), &sealed).is_none());
            assert_eq!(open(&keys, other(way), &body), None);
            assert_eq!(open(&another_pairing, way, &body), None);
        }
    }

    #[test]
    fn split_body_rules() {
        let nonce = [0xfb; 12];
        let body = join_body(&nonce, &[7; 16]);
        let (nonce_text, sealed_text) = (base64::encode_url(&nonce), base64::encode_url(&[7; 16]));
        assert_eq!(body, format!("rws1.{nonce_text}.{sealed_text}"));
        assert_eq!(split_body(&body), Some((nonce, vec![7; 16])));
        // A tag and nothing more is the shortest a sealed part can be.
        assert_eq!(split_body(&join_body(&nonce, &[7; 15])), None);
        assert_eq!(split_body(&join_body(&nonce, &[7; 17])), Some((nonce, vec![7; 17])));
        let short_nonce = base64::encode_url(&[1; 11]);
        let long_nonce = base64::encode_url(&[1; 13]);
        let standard_nonce = nonce_text.replace('-', "+").replace('_', "/");
        assert_ne!(standard_nonce, nonce_text);
        for bad in [
            String::new(),
            "rws1".to_owned(),
            "rws1..".to_owned(),
            format!("rws1.{nonce_text}"),
            format!("rws1.{nonce_text}."),
            format!("rws1.{nonce_text}.{sealed_text}.AAAA"),
            format!("RWS1.{nonce_text}.{sealed_text}"),
            format!("rws2.{nonce_text}.{sealed_text}"),
            format!(".{nonce_text}.{sealed_text}"),
            format!("rws1.{short_nonce}.{sealed_text}"),
            format!("rws1.{long_nonce}.{sealed_text}"),
            format!("rws1.{standard_nonce}.{sealed_text}"),
            format!("rws1.{nonce_text}.{sealed_text}=="),
            format!("rws1.{nonce_text}.{sealed_text}\n"),
            format!(" rws1.{nonce_text}.{sealed_text}"),
        ] {
            assert_eq!(split_body(&bad), None, "{bad:?}");
        }
    }

    #[test]
    fn sid_is_16_lowercase_hex() {
        let parsed = sid("0123456789abcdef");
        assert_eq!(parsed.hex(), "0123456789abcdef");
        assert_eq!(sid("ffffffffffffffff").hex(), "ffffffffffffffff");
        for bad in ["", "0123456789abcde", "0123456789abcdef0", "0123456789ABCDEF", "0123456789abcdeg", " 123456789abcdef"] {
            assert_eq!(Sid::parse(bad), None, "{bad:?}");
        }
        // Sixteen bytes, but not sixteen characters.
        assert_eq!(Sid::parse("0123456789abcd\u{e9}"), None);
    }

    #[test]
    fn up_messages_need_exactly_their_fields() {
        let s = sid("0123456789abcdef");
        let start = r#"{"y":"start","sid":"0123456789abcdef","t":1765000000}"#;
        assert_eq!(parse_up(start), Some(Up::Start { sid: s, t: T, form: Form::One }));
        let answer = r#"{"y":"answer","sid":"0123456789abcdef","t":1765000000,"sdp":"v=0\r\n"}"#;
        assert_eq!(parse_up(answer), Some(Up::Answer { sid: s, t: T, sdp: "v=0\r\n".into() }));
        // Any field order, and space around the JSON.
        let reordered = r#" { "t": 1765000000, "sid": "0123456789abcdef", "y": "start" } "#;
        assert_eq!(parse_up(reordered), Some(Up::Start { sid: s, t: T, form: Form::One }));
        // The page's own texts, from the vectors.
        let vectors = vectors();
        let mut read = 0;
        for entry in list(&vectors, "sealed").iter().filter(|entry| entry["way"] == "up") {
            let plain = entry["plain"].as_str().unwrap();
            if plain.contains(r#""y":"start""#) || plain.contains(r#""y":"answer""#) {
                assert!(parse_up(plain).is_some(), "{plain}");
                read += 1;
            }
        }
        assert!(read >= 2);
        for bad in [
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"x":1}"#,
            r#"{"y":"start","sid":"0123456789abcdef"}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"sdp":"v=0"}"#,
            r#"{"y":"answer","sid":"0123456789abcdef","t":1765000000}"#,
            r#"{"y":"answer","sid":"0123456789abcdef","t":1765000000,"sdp":"v=0","x":1}"#,
            r#"{"y":"offer","sid":"0123456789abcdef","t":1765000000,"sdp":"v=0"}"#,
            r#"{"y":"no","sid":"0123456789abcdef","t":1765000000,"r":"error"}"#,
            r#"{"y":"Start","sid":"0123456789abcdef","t":1765000000}"#,
            r#"{"y":1,"sid":"0123456789abcdef","t":1765000000}"#,
            r#"{"y":"start","sid":"0123456789ABCDEF","t":1765000000}"#,
            r#"{"y":"start","sid":"123456789abcdef","t":1765000000}"#,
            r#"{"y":"start","sid":81985529216486895,"t":1765000000}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000.5}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1.765e9}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":-1}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":"1765000000"}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":null}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":18446744073709551616}"#,
            r#"{"y":"answer","sid":"0123456789abcdef","t":1765000000,"sdp":5}"#,
            r#"{"y":"answer","sid":"0123456789abcdef","t":1765000000,"sdp":null}"#,
            "\u{feff}{\"y\":\"start\",\"sid\":\"0123456789abcdef\",\"t\":1765000000}",
            r#"{"y":"start"}"#,
            r#"{"y":"drop","s":19}"#,
            r#"["start"]"#,
            "start",
            "null",
            "",
        ] {
            assert_eq!(parse_up(bad), None, "{bad}");
        }
    }

    /// Stage 3, form 2: `v` is the whole number 2, and the start has exactly its four fields.
    #[test]
    fn start_with_v_1_v_3_or_a_fifth_field_is_unread() {
        let s = sid("0123456789abcdef");
        let two = r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":2}"#;
        assert_eq!(parse_up(two), Some(Up::Start { sid: s, t: T, form: Form::Two }));
        let reordered = r#" { "v": 2, "t": 1765000000, "y": "start", "sid": "0123456789abcdef" } "#;
        assert_eq!(parse_up(reordered), Some(Up::Start { sid: s, t: T, form: Form::Two }));
        assert_eq!((Form::One.number(), Form::Two.number()), (1, 2));
        for bad in [
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":1}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":3}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":0}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":2.0}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":2.5}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":-2}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":"2"}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":null}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":[2]}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":true}"#,
            // A fifth field, of any name: the relay's or another.
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":2,"x":1}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":2,"relay":[]}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"v":2,"away":true}"#,
            // Four fields, but not these four.
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000,"w":2}"#,
            r#"{"y":"start","sid":"0123456789abcdef","v":2,"x":1}"#,
            // The form 2 fields under another `y`, and a bad sid or t beside a good v.
            r#"{"y":"answer","sid":"0123456789abcdef","t":1765000000,"v":2}"#,
            r#"{"y":"offer","sid":"0123456789abcdef","t":1765000000,"v":2}"#,
            r#"{"y":"start","sid":"0123456789ABCDEF","t":1765000000,"v":2}"#,
            r#"{"y":"start","sid":"0123456789abcdef","t":1765000000.5,"v":2}"#,
        ] {
            assert_eq!(parse_up(bad), None, "{bad}");
        }
    }

    /// Monday to Friday at 23:30, on; and the wake rule as it is before it is ever set.
    fn some_times(once: Option<u64>) -> Times {
        Times { once, sleep: Rule { on: true, at: 1_410, days: 31 }, ..Times::default() }
    }

    /// The Timer's two messages from the phone, each with exactly its fields.
    #[test]
    fn a_timer_message_needs_exactly_its_fields() {
        let s = sid("0123456789abcdef");
        let ask = r#"{"y":"timer_ask","sid":"0123456789abcdef","t":1765000000}"#;
        assert_eq!(parse_up(ask), Some(Up::Timer { sid: s, t: T, want: Want::Times }));
        let set = r#"{"y":"timer_set","sid":"0123456789abcdef","t":1765000000,"n":4,"once":1765003600,"sleep":{"on":true,"at":1410,"days":31},"wake":{"on":false,"at":480,"days":127}}"#;
        let want = Want::Set { n: 4, times: some_times(Some(1_765_003_600)) };
        assert_eq!(parse_up(set), Some(Up::Timer { sid: s, t: T, want }));
        let none = set.replace("1765003600", "null");
        assert_eq!(parse_up(&none), Some(Up::Timer { sid: s, t: T, want: Want::Set { n: 4, times: some_times(None) } }));
        for bad in [
            // One field too many or too few, or the fields of the other message.
            ask.replace("}", r#","n":4}"#),
            ask.replace("timer_ask", "timer_set"),
            ask.replace("timer_ask", "timer"),
            set.replace("timer_set", "timer_ask"),
            set.replace(r#""n":4,"#, ""),
            set.replace(r#""n":4,"#, r#""n":4,"m":4,"#),
            set.replace(r#""once":1765003600,"#, ""),
            // A count, a once or a rule that is not one.
            set.replace(r#""n":4"#, r#""n":-4"#),
            set.replace(r#""n":4"#, r#""n":"4""#),
            set.replace(r#""n":4"#, r#""n":null"#),
            set.replace("1765003600", "1765003600.5"),
            set.replace("1765003600", "false"),
            set.replace(r#""at":1410"#, r#""at":1440"#),
            set.replace(r#""days":127"#, r#""days":128"#),
            set.replace(r#"{"on":false,"at":480,"days":127}"#, "null"),
            set.replace(r#""on":false,"#, ""),
            // The sid and the t, as for a start.
            ask.replace("0123456789abcdef", "0123456789ABCDEF"),
            set.replace(r#""t":1765000000"#, r#""t":1765000000.5"#),
        ] {
            assert_eq!(parse_up(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_answer_says_the_times_and_what_is_ahead() {
        let answer = Down::Timer {
            sid: sid("0123456789abcdef"),
            t: T,
            n: 5,
            times: some_times(None),
            next_sleep: Some(T + 60),
            next_wake: None,
            zone: Some(-90),
        };
        let text = r#"{"y":"timer","sid":"0123456789abcdef","t":1765000000,"n":5,"once":null,"sleep":{"at":1410,"days":31,"on":true},"wake":{"at":480,"days":127,"on":false},"next_sleep":1765000060,"next_wake":null,"zone":-90}"#;
        assert_eq!(down_text(&answer), text);
    }

    /// Stage 3: a form 2 offer says `away`, last; a form 1 offer is today's, byte for byte.
    #[test]
    fn a_form_2_offer_says_away_last() {
        let s = sid("0123456789abcdef");
        let sdp = "v=0\r\na=x:\"q\"\r\n";
        let one = Down::Offer { sid: s, t: 5, sdp: sdp.into(), away: None };
        let today = r#"{"y":"offer","sid":"0123456789abcdef","t":5,"sdp":"v=0\r\na=x:\"q\"\r\n"}"#;
        assert_eq!(down_text(&one), today);
        for (away, word) in [(false, "false"), (true, "true")] {
            let two = Down::Offer { sid: s, t: 5, sdp: sdp.into(), away: Some(away) };
            assert_eq!(down_text(&two), format!("{},\"away\":{word}}}", today.trim_end_matches('}')));
        }
    }

    #[test]
    fn down_text_field_order() {
        let s = sid("0123456789abcdef");
        let offer = Down::Offer { sid: s, t: 5, sdp: "v=0\r\na=x:\"q\"\r\n".into(), away: None };
        assert_eq!(down_text(&offer), r#"{"y":"offer","sid":"0123456789abcdef","t":5,"sdp":"v=0\r\na=x:\"q\"\r\n"}"#);
        let no = Down::No { sid: s, t: 5, reason: NoReason::NoEncoder };
        assert_eq!(down_text(&no), r#"{"y":"no","sid":"0123456789abcdef","t":5,"r":"no_encoder"}"#);
        let no = Down::No { sid: s, t: 5, reason: NoReason::Error };
        assert_eq!(down_text(&no), r#"{"y":"no","sid":"0123456789abcdef","t":5,"r":"error"}"#);
        // The very texts the page's JSON.stringify makes: the vectors' offer and two no's.
        let vectors = vectors();
        let mut made = 0;
        for entry in list(&vectors, "sealed").iter().filter(|entry| entry["maker"] == "js" && entry["way"] == "down") {
            let plain = entry["plain"].as_str().unwrap();
            let Some(message) = down_of(plain) else { continue };
            assert_eq!(down_text(&message), plain);
            made += 1;
        }
        assert_eq!(made, 3);
    }

    /// The helper's message a vector's plain text holds, read with serde_json. Test data only.
    fn down_of(plain: &str) -> Option<Down> {
        let fields: Value = serde_json::from_str(plain).ok()?;
        let sid = sid(fields["sid"].as_str()?);
        let t = fields["t"].as_u64()?;
        match fields["y"].as_str()? {
            "offer" => Some(Down::Offer { sid, t, sdp: fields["sdp"].as_str()?.to_owned(), away: None }),
            "no" => {
                let reason = match fields["r"].as_str()? {
                    "no_encoder" => NoReason::NoEncoder,
                    "error" => NoReason::Error,
                    other => panic!("reason {other}"),
                };
                Some(Down::No { sid, t, reason })
            }
            _ => None,
        }
    }

    #[test]
    fn start_acceptance_table() {
        let start = T; // the process started here
        let now = T + 100;
        let s = |n: u8| Sid([n; 8]);
        let blank = Remembered::new(None, start);
        assert_eq!(accept_start(s(1), now, now, &blank), Ok(()));
        // Stale, and ahead: 60 s either way is the edge.
        assert_eq!(accept_start(s(1), now - 60, now, &blank), Ok(()));
        assert_eq!(accept_start(s(1), now + 60, now, &blank), Ok(()));
        assert_eq!(accept_start(s(1), now - 61, now, &blank), Err(Refusal::Stale));
        assert_eq!(accept_start(s(1), now + 61, now, &blank), Err(Refusal::Stale));
        // Before this process started, though fresh.
        let started_now = Remembered::new(None, now);
        assert_eq!(accept_start(s(1), now - 1, now, &started_now), Err(Refusal::BeforeStart));
        assert_eq!(accept_start(s(1), now, now, &started_now), Ok(()));
        // Not newer than the newest accepted, and equal to it.
        let mut memory = Remembered::new(None, start);
        memory.remember(s(1), now);
        assert_eq!(memory.newest_t, Some(now));
        assert_eq!(accept_start(s(2), now - 1, now, &memory), Err(Refusal::NotNewer));
        assert_eq!(accept_start(s(2), now, now, &memory), Err(Refusal::NotNewer));
        assert_eq!(accept_start(s(2), now + 1, now, &memory), Ok(()));
        // Replayed: a sid already accepted, even with a newer t.
        assert_eq!(accept_start(s(1), now + 1, now, &memory), Err(Refusal::Replayed));
        // The order: stale before anything else, then before the start, then not newer.
        assert_eq!(accept_start(s(1), now - 61, now, &memory), Err(Refusal::Stale));
        let late_start = Remembered { process_start: now + 5, ..memory.clone() };
        assert_eq!(accept_start(s(1), now, now, &late_start), Err(Refusal::BeforeStart));
        assert_eq!(accept_start(s(1), now, now, &memory), Err(Refusal::NotNewer));

        // The 65th sid pushes out the first.
        let mut memory = Remembered::new(None, start);
        for n in 0..=64 {
            memory.remember(s(n), start + 1 + u64::from(n));
        }
        assert_eq!(memory.seen.len(), SEEN_MOST);
        assert_eq!(accept_start(s(0), now, now, &memory), Ok(()));
        assert_eq!(accept_start(s(1), now, now, &memory), Err(Refusal::Replayed));
        assert_eq!(accept_start(s(64), now, now, &memory), Err(Refusal::Replayed));

        // A restart keeps the newest t (saved to disk), even after the clock went back; the
        // sids are forgotten.
        let newest = memory.newest_t.unwrap();
        let restarted = Remembered::new(Some(newest), newest - 30);
        assert!(restarted.seen.is_empty());
        assert_eq!(accept_start(s(9), newest - 10, newest - 5, &restarted), Err(Refusal::NotNewer));
        assert_eq!(accept_start(s(9), newest + 1, newest, &restarted), Ok(()));

        // A new pairing forgets both.
        memory.forget();
        assert_eq!(memory.newest_t, None);
        assert_eq!(accept_start(s(1), start + 2, now, &memory), Err(Refusal::Stale));
        assert_eq!(accept_start(s(1), now - 50, now, &memory), Ok(()));
    }

    #[test]
    fn answer_acceptance_table() {
        let s = sid("0123456789abcdef");
        let another = sid("fedcba9876543210");
        let now = T;
        assert_eq!(accept_answer(s, now, now, Some(s)), Ok(()));
        assert_eq!(accept_answer(s, now - 60, now, Some(s)), Ok(()));
        assert_eq!(accept_answer(s, now + 60, now, Some(s)), Ok(()));
        assert_eq!(accept_answer(s, now - 61, now, Some(s)), Err(Refusal::Stale));
        assert_eq!(accept_answer(s, now + 61, now, Some(s)), Err(Refusal::Stale));
        assert_eq!(accept_answer(s, now, now, None), Err(Refusal::NotWaiting));
        assert_eq!(accept_answer(another, now, now, Some(s)), Err(Refusal::NotWaiting));
        assert_eq!(accept_answer(another, now - 61, now, Some(s)), Err(Refusal::Stale));
        // Junk never uses up the first turn: the caller stops waiting after the first Ok.
        let mut waiting = Some(s);
        let mut taken = Vec::new();
        for (at, (sid, t)) in [(another, now), (s, now - 100), (s, now), (s, now)].into_iter().enumerate() {
            if accept_answer(sid, t, now, waiting).is_ok() {
                taken.push(at);
                waiting = None;
            }
        }
        assert_eq!(taken, [2]);
    }

    #[test]
    fn fresh_matches_the_vectors() {
        assert_eq!(FRESH_S, 60);
        let vectors = vectors();
        let cases = list(&vectors, "fresh");
        assert!(cases.len() >= 8);
        for case in cases {
            let (t, now) = (case["t"].as_u64().unwrap(), case["now"].as_u64().unwrap());
            assert_eq!(fresh(t, now), case["fresh"].as_bool().unwrap(), "{case}");
        }
        assert!(fresh(u64::MAX, u64::MAX - 60));
        assert!(!fresh(0, u64::MAX));
    }

    /// Prints the helper's entries for the vectors' "sealed" list, made the way the helper
    /// makes them: its own message texts, sealed with key A. They go at the end of the list,
    /// after the "js" ones, in the file's own layout. The lines are written straight to the
    /// output, which the test harness doesn't capture, so `screen.ps1 test -Ignored` shows them.
    #[test]
    #[ignore]
    fn print_sealed_vectors() {
        use std::io::Write;
        let vectors = vectors();
        let keys = keys_a();
        let js_offer = list(&vectors, "sealed")
            .iter()
            .find_map(|entry| match down_of(entry["plain"].as_str()?) {
                Some(Down::Offer { sdp, .. }) => Some(sdp),
                _ => None,
            })
            .unwrap();
        let a = sid("0123456789abcdef");
        let b = sid("89abcdef01234567");
        let plains = [
            (Way::Down, down_text(&Down::Offer { sid: a, t: T + 1, sdp: js_offer, away: None })),
            (Way::Down, down_text(&Down::No { sid: b, t: T + 60, reason: NoReason::NoEncoder })),
            (Way::Down, down_text(&Down::No { sid: b, t: T + 61, reason: NoReason::Error })),
            (Way::Up, r#"{"y":"start","sid":"0123456789abcdef","t":1765000000}"#.to_owned()),
            (Way::Up, "{\"y\":\"note\",\"text\":\"Gr\u{fc}\u{df}e, \u{753b}\u{9762} \u{2713} \u{1f5a5}\"}".to_owned()),
            (Way::Down, String::new()),
        ];
        let mut entries = Vec::new();
        for (way, plain) in plains {
            let body = seal(&keys, way, &plain).unwrap();
            assert_eq!(open(&keys, way, &body).as_deref(), Some(plain.as_str()));
            let name = if way == Way::Up { "up" } else { "down" };
            entries.push(format!(
                "    {{\n      \"maker\": \"rust\",\n      \"way\": \"{name}\",\n      \"plain\": {},\n      \"body\": \"{body}\"\n    }}",
                Value::from(plain),
            ));
        }
        let mut out = std::io::stdout().lock();
        writeln!(out, "\n-- rust entries for wake/screen-vectors.json --\n{}\n-- end --", entries.join(",\n")).unwrap();
    }
}
