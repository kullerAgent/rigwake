//! The screen pairing: reading a `rigwake-screen:` code, and loading the one saved in
//! screen-pairing.bin (protected with DPAPI; for the whole machine when the pairing program,
//! pairmode.rs, writes it, so the core, which runs as the system, can open it), noticing when
//! that file appears, changes or goes. The pairing program makes a new pairing and its code's
//! text here too. The development build has a fixed pairing instead.
//!
//! Spec: "Pairing".

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::crypto::CryptoError;
use crate::signal::ntfy::Channel;
use crate::{base64, crypto, json};

/// What every screen pairing code starts with.
pub const PREFIX: &str = "rigwake-screen:";
/// DPAPI's optional entropy for the pairing file. The pairing program (pairmode.rs) protects the
/// file with these bytes, as RigWake Setup did before it.
pub const ENTROPY: &[u8] = b"rigwake-screen pairing v1";

/// The label of the pairing id: p = the first 16 bytes of HMAC-SHA256(k, "rws1 pairing id").
pub const ID_LABEL: &[u8] = b"rws1 pairing id";

/// The most the helper reads of the pairing file: a DPAPI blob of a few hundred bytes.
const MOST_READ: u64 = 64 * 1024;

const NOT_A_CODE: &str = "not a screen pairing code";
const NOT_BASE64URL: &str = "the code isn't base64url";
const NOT_FIELDS: &str = "the code isn't JSON with exactly v, k, u and d";
const NOT_VERSION_1: &str = "the code's version isn't 1";
const NOT_A_CHANNEL: &str = "a channel name isn't rws- and 22 base64url characters";
const SAME_CHANNELS: &str = "the two channel names are the same";
const NOT_A_KEY: &str = "the key isn't 32 bytes of base64url";

/// A screen pairing: the key both sides share and the two channel names. The key is wiped
/// when the pairing is dropped.
pub struct Pairing {
    /// `k`: 32 random bytes.
    pub key: [u8; 32],
    /// `u`: phone to PC.
    pub up: Channel,
    /// `d`: PC to phone.
    pub down: Channel,
}

impl Drop for Pairing {
    fn drop(&mut self) {
        crypto::wipe(&mut self.key);
    }
}

impl Pairing {
    /// The pairing id `p`: the first 16 bytes of HMAC-SHA256(k, "rws1 pairing id"), as 22
    /// base64url characters. It ties the bond file and the control file to this pairing and
    /// tells nothing about `k`. No log line holds it.
    pub fn id(&self) -> Result<String, CryptoError> {
        let mut mac = crypto::hmac_sha256(&self.key, ID_LABEL)?;
        let id = base64::encode_url(&mac[..16]);
        crypto::wipe(&mut mac);
        Ok(id)
    }
}

impl fmt::Debug for Pairing {
    /// Shows neither the key nor the channel names.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pairing").finish_non_exhaustive()
    }
}

/// Reads a code: the prefix, then base64url of UTF-8 JSON with exactly `v`, `k`, `u` and
/// `d`; `v` is 1, `k` is 32 bytes as base64url, `u` and `d` are `rws-` and 22 base64url
/// characters and differ. The reason for a refusal never holds any of the code.
pub fn parse_code(code: &str) -> Result<Pairing, &'static str> {
    let payload = code.strip_prefix(PREFIX).ok_or(NOT_A_CODE)?;
    let text = Secret(base64::decode_url(payload).ok_or(NOT_BASE64URL)?);
    let mut fields = std::str::from_utf8(&text.0)
        .ok()
        .and_then(|text| json::exact(text, &["v", "k", "u", "d"]))
        .ok_or(NOT_FIELDS)?;
    // Taken out first, so the key's text is wiped whichever check fails.
    let key_text = match fields.remove("k") {
        Some(Value::String(key)) => Some(Secret(key.into_bytes())),
        _ => None,
    };
    if fields.get("v").and_then(Value::as_u64) != Some(1) {
        return Err(NOT_VERSION_1);
    }
    let up = channel(&fields, "u")?;
    let down = channel(&fields, "d")?;
    if up == down {
        return Err(SAME_CHANNELS);
    }
    let key_text = key_text.ok_or(NOT_A_KEY)?;
    let key = std::str::from_utf8(&key_text.0).ok().and_then(base64::decode_url).map(Secret).ok_or(NOT_A_KEY)?;
    let key = <[u8; 32]>::try_from(key.0.as_slice()).map_err(|_| NOT_A_KEY)?;
    Ok(Pairing { key, up, down })
}

/// A channel name: `rws-` and 22 base64url characters (128 bits). Every such name is one
/// ntfy allows too. The bond file's two names are read by the same rule.
pub(crate) fn channel(fields: &Map<String, Value>, name: &str) -> Result<Channel, &'static str> {
    let text = fields.get(name).and_then(Value::as_str).ok_or(NOT_A_CHANNEL)?;
    let rest = text.strip_prefix("rws-").ok_or(NOT_A_CHANNEL)?;
    let base64url = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
    if rest.len() != 22 || !rest.bytes().all(base64url) {
        return Err(NOT_A_CHANNEL);
    }
    Channel::new(text).ok_or(NOT_A_CHANNEL)
}

/// Bytes that are wiped when dropped: the code's text and its key while they are read.
struct Secret(Vec<u8>);

impl Drop for Secret {
    fn drop(&mut self) {
        crypto::wipe(&mut self.0);
    }
}

/// A pairing code's text: the prefix, then base64url (no padding) of `{"v":1,"k":"…","u":"…","d":"…"}`,
/// the fields in that order with no spaces, as the shared vectors write it. The pairing program
/// (Part K) shows it as a QR code and writes it, protected, into the pairing file. It is wiped when
/// dropped, and Debug shows none of it: no log line, note or test output holds it.
pub struct CodeText(Vec<u8>);

impl CodeText {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for CodeText {
    fn drop(&mut self) {
        crypto::wipe(&mut self.0);
    }
}

impl fmt::Debug for CodeText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CodeText")
    }
}

/// A pairing's code text. Each piece that holds the key is wiped once it is used, and each buffer
/// has room for all it takes, so it is never moved and copied as it grows.
pub fn code_text(pairing: &Pairing) -> CodeText {
    let key = Secret(base64::encode_url(&pairing.key).into_bytes());
    let mut fields = Secret(Vec::with_capacity(160));
    fields.0.extend_from_slice(br#"{"v":1,"k":""#);
    fields.0.extend_from_slice(&key.0);
    fields.0.extend_from_slice(br#"","u":""#);
    fields.0.extend_from_slice(pairing.up.as_str().as_bytes());
    fields.0.extend_from_slice(br#"","d":""#);
    fields.0.extend_from_slice(pairing.down.as_str().as_bytes());
    fields.0.extend_from_slice(br#""}"#);
    let payload = Secret(base64::encode_url(&fields.0).into_bytes());
    let mut text = Vec::with_capacity(PREFIX.len() + payload.0.len());
    text.extend_from_slice(PREFIX.as_bytes());
    text.extend_from_slice(&payload.0);
    CodeText(text)
}

/// A new pairing: 32 random bytes for the key, and two channel names of 16 random bytes each,
/// which differ.
pub fn fresh() -> Result<Pairing, CryptoError> {
    let up = random_channel()?;
    let mut down = random_channel()?;
    while down == up {
        down = random_channel()?;
    }
    // The key is made in its place, so no copy of it is left behind; it is wiped with the pairing.
    let mut pairing = Pairing { key: [0; 32], up, down };
    crypto::random(&mut pairing.key)?;
    Ok(pairing)
}

/// `rws-` and 16 random bytes as 22 base64url characters.
fn random_channel() -> Result<Channel, CryptoError> {
    let mut bytes = [0u8; 16];
    crypto::random(&mut bytes)?;
    Channel::new(&format!("rws-{}", base64::encode_url(&bytes))).ok_or_else(|| CryptoError("a channel name ntfy refuses".into()))
}

/// What the pairing file holds.
#[derive(Debug)]
pub enum Loaded {
    /// There is no file: the helper stays idle and its icon says so.
    NotPaired,
    /// A good pairing.
    Paired(Pairing),
    /// A file that can't be used; the reason, which holds nothing of the file.
    Unusable(&'static str),
}

/// What the pairing file was at the last poll.
#[derive(PartialEq)]
enum Seen {
    Missing,
    /// The file's bytes as they are on disk, still protected.
    Bytes(Vec<u8>),
    Unreadable,
}

/// Watches the pairing file. The session thread polls it every 2 s.
pub struct Watcher {
    path: PathBuf,
    last: Option<Seen>,
}

impl Watcher {
    /// A watcher that hasn't looked yet: its first poll always says what it finds.
    pub fn new(path: PathBuf) -> Watcher {
        Watcher { path, last: None }
    }

    /// What the file holds now, if that changed since the last poll: it appeared, went, or
    /// its bytes changed. The file is unprotected only then. A file that can't be read for a
    /// moment after it was read once (Setup replacing it, say) changes nothing; the next poll
    /// tries again.
    pub fn poll(&mut self) -> Option<Loaded> {
        let now = read(&self.path);
        let passing = now == Seen::Unreadable && matches!(self.last, Some(Seen::Missing | Seen::Bytes(_)));
        if passing || self.last.as_ref() == Some(&now) {
            return None;
        }
        let loaded = match &now {
            Seen::Missing => Loaded::NotPaired,
            Seen::Bytes(blob) => load(blob),
            Seen::Unreadable => Loaded::Unusable("the pairing file can't be read"),
        };
        self.last = Some(now);
        Some(loaded)
    }
}

/// The file's bytes, at most one past `MOST_READ`.
fn read(path: &Path) -> Seen {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Seen::Missing,
        Err(_) => return Seen::Unreadable,
    };
    let mut bytes = Vec::new();
    match file.take(MOST_READ + 1).read_to_end(&mut bytes) {
        Ok(_) => Seen::Bytes(bytes),
        Err(_) => Seen::Unreadable,
    }
}

/// Unprotects the file's bytes and reads the code inside.
fn load(blob: &[u8]) -> Loaded {
    if blob.len() as u64 > MOST_READ {
        return Loaded::Unusable("the pairing file is too large");
    }
    let Ok(plain) = crypto::unprotect(blob, ENTROPY) else {
        return Loaded::Unusable("the pairing file can't be unprotected for this user");
    };
    let plain = Secret(plain);
    let Ok(code) = std::str::from_utf8(&plain.0) else {
        return Loaded::Unusable("the pairing file doesn't hold a code");
    };
    match parse_code(code) {
        Ok(pairing) => Loaded::Paired(pairing),
        Err(why) => Loaded::Unusable(why),
    }
}

/// The development pairing's code: key `rigwake-screen development key!!` (32 ASCII bytes),
/// u `rws-devUp00000000000000000`, d `rws-devDown000000000000000`. Public by design: only a
/// development build accepts it, and that build sends only the test pattern, to loopback.
/// The page's screen-logic.js holds the same literal; both are checked against the vectors.
#[cfg(feature = "dev")]
pub const DEVELOPMENT_CODE: &str = concat!(
    "rigwake-screen:eyJ2IjoxLCJrIjoiY21sbmQyRnJaUzF6WTNKbFpXNGdaR1YyWld4dmNHMWxiblFnYTJWNUlTRSIsInUiOiJyd3Mt",
    "ZGV2VXAwMDAwMDAwMDAwMDAwMDAwMCIsImQiOiJyd3MtZGV2RG93bjAwMDAwMDAwMDAwMDAwMCJ9",
);

/// The development bond: what the development build runs on from build step 2, so control can
/// be asked for with no bond made. Public by design, as the development code is: the secret `b`
/// is the 32 ASCII bytes `rigwake-screen development bond!`, the keys are made from it as from
/// a pairing's `k`, and the two channel names differ from the code's. The page's `DEV_BOND` holds
/// the same; both are checked against the vectors' `dev.bond`.
#[cfg(feature = "dev")]
pub fn development_bond() -> Pairing {
    // Both names are fixed and ntfy allows them (the test below reads them), so this never fails.
    let name = |text: &str| Channel::new(text).expect("a fixed channel name ntfy allows");
    Pairing {
        key: *b"rigwake-screen development bond!",
        up: name("rws-devBondUp0000000000000"),
        down: name("rws-devBondDown00000000000"),
    }
}

/// The development pairing, the one `DEVELOPMENT_CODE` holds.
#[cfg(feature = "dev")]
pub fn development() -> Pairing {
    // Both names are fixed and ntfy allows them (the test below reads them), so this never fails.
    let name = |text: &str| Channel::new(text).expect("a fixed channel name ntfy allows");
    Pairing {
        key: *b"rigwake-screen development key!!",
        up: name("rws-devUp00000000000000000"),
        down: name("rws-devDown000000000000000"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "dev")]
    use crate::envelope::Way;
    use crate::store::{TempFolder, write_replacing};
    use std::fs;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../screen-vectors.json")).unwrap()
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// Checks a pairing against a vector's `k`, `u` and `d`.
    fn assert_same(pairing: &Pairing, entry: &Value) {
        let channel = |name: &str| Channel::new(entry[name].as_str().unwrap()).unwrap();
        assert_eq!(hex(&pairing.key), entry["k"].as_str().unwrap());
        assert_eq!(pairing.up, channel("u"));
        assert_eq!(pairing.down, channel("d"));
    }

    fn code(entry: &Value) -> &str {
        entry["code"].as_str().unwrap()
    }

    /// The pairing file in a temporary folder, as Setup writes it: the code protected with
    /// our entropy, written to a temporary file and renamed into place.
    fn save(path: &Path, code: &str) {
        write_replacing(path, &crypto::protect(code.as_bytes(), ENTROPY).unwrap()).unwrap();
    }

    fn paired(loaded: Option<Loaded>, entry: &Value) {
        match loaded {
            Some(Loaded::Paired(pairing)) => assert_same(&pairing, entry),
            other => panic!("not paired: {other:?}"),
        }
    }

    #[test]
    fn reads_the_vector_codes() {
        let vectors = vectors();
        let good = vectors["pairing"].as_array().unwrap();
        assert!(good.len() >= 3);
        for entry in good {
            let pairing = parse_code(code(entry)).unwrap();
            assert_same(&pairing, entry);
            // Debug shows neither the key nor the channel names.
            let shown = format!("{pairing:?}");
            assert!(!shown.contains(pairing.up.as_str()) && !shown.contains(pairing.down.as_str()), "{shown}");
            assert!(!shown.contains("31") && !shown.contains(&hex(&pairing.key)), "{shown}");
        }
    }

    /// The pairing program's code: the vectors' first two codes are in exactly its form (the third
    /// has its fields in another order, with spaces, which the reader takes too).
    #[test]
    fn the_pairing_text_is_exactly_the_shared_vectors_form() {
        let vectors = vectors();
        for entry in &vectors["pairing"].as_array().unwrap()[..2] {
            let pairing = parse_code(code(entry)).unwrap();
            let text = code_text(&pairing);
            assert!(text.as_bytes() == code(entry).as_bytes(), "the code text differs from the vector's");
            assert_eq!(text.as_bytes().len(), 179);
            assert_eq!(format!("{text:?}"), "CodeText");
        }
    }

    /// A fresh pairing is random each time, its two names differ, and its code reads back as it.
    #[test]
    fn a_fresh_pairing_is_random_and_its_code_reads_back() {
        let first = fresh().unwrap();
        let second = fresh().unwrap();
        assert_ne!(first.key, second.key);
        assert_ne!(first.key, [0; 32]);
        assert_ne!(first.up, first.down);
        assert_ne!(first.up, second.up);
        for pairing in [&first, &second] {
            let text = code_text(pairing);
            assert_eq!(text.as_bytes().len(), 179);
            let read = parse_code(std::str::from_utf8(text.as_bytes()).unwrap()).unwrap();
            assert!(read.key == pairing.key && read.up == pairing.up && read.down == pairing.down);
        }
    }

    /// The pairing id: the first 16 bytes of HMAC-SHA256(k, "rws1 pairing id"), as 22 base64url
    /// characters. The same key always gives the same id, and each other key its own.
    #[test]
    fn the_pairing_id_is_16_bytes_of_the_keys_hmac() {
        assert_eq!(ID_LABEL, b"rws1 pairing id");
        let vectors = vectors();
        let mut ids: Vec<([u8; 32], String)> = Vec::new();
        for entry in vectors["pairing"].as_array().unwrap() {
            let pairing = parse_code(code(entry)).unwrap();
            let id = pairing.id().unwrap();
            assert_eq!(id.len(), 22, "{id}");
            assert!(id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'), "{id}");
            let mac = crypto::hmac_sha256(&pairing.key, b"rws1 pairing id").unwrap();
            assert_eq!(base64::decode_url(&id).unwrap(), mac[..16]);
            assert_eq!(pairing.id().unwrap(), id);
            // Nothing of k in it, in any of its forms.
            for form in [base64::encode_url(&pairing.key), hex(&pairing.key)] {
                for at in 0..=form.len() - 8 {
                    assert!(!id.contains(&form[at..at + 8]), "{id}");
                }
            }
            for (key, other) in &ids {
                assert_eq!(*key == pairing.key, *other == id, "{id}");
            }
            ids.push((pairing.key, id));
        }
        // The vectors hold two different keys at least.
        assert!(ids.iter().any(|(key, _)| *key != ids[0].0));
    }

    #[test]
    fn refuses_the_bad_codes() {
        let vectors = vectors();
        let bad = vectors["badPairing"].as_array().unwrap();
        assert!(bad.len() >= 20);
        let mut codes: Vec<String> = bad.iter().map(|entry| code(entry).to_owned()).collect();
        // The helper reads numbers strictly: a version of 1.0 is refused (the page would take it).
        let one_point_zero = br#"{"v":1.0,"k":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8","u":"rws-QEFCQ0RFRkdISUpLTE1OTw","d":"rws-UFFSU1RVVldYWVpbXF1eXw"}"#;
        codes.push(format!("{PREFIX}{}", base64::encode_url(one_point_zero)));
        codes.push(format!("{PREFIX}\u{e9}"));
        for code in &codes {
            let why = parse_code(code).unwrap_err();
            assert!(!why.is_empty());
            // The reason never holds any of the code.
            let payload = code.strip_prefix(PREFIX).unwrap_or(code);
            assert!(payload.len() < 4 || !why.contains(payload), "{why}");
        }
    }

    #[cfg(feature = "dev")]
    #[test]
    fn development_pairing_matches_the_vectors() {
        let vectors = vectors();
        let dev = &vectors["dev"];
        assert_eq!(DEVELOPMENT_CODE, dev["code"].as_str().unwrap());
        let pairing = development();
        assert_same(&pairing, dev);
        assert_eq!(&pairing.key, b"rigwake-screen development key!!");
        assert_eq!(pairing.up.as_str(), "rws-devUp00000000000000000");
        assert_eq!(pairing.down.as_str(), "rws-devDown000000000000000");
        // The code reads as the same pairing.
        assert_same(&parse_code(DEVELOPMENT_CODE).unwrap(), dev);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn development_bond_matches_the_vectors() {
        let vectors = vectors();
        let bond = &vectors["dev"]["bond"];
        let pairing = development_bond();
        assert_eq!(hex(&pairing.key), bond["b"].as_str().unwrap());
        assert_eq!(pairing.up.as_str(), bond["u"].as_str().unwrap());
        assert_eq!(pairing.down.as_str(), bond["d"].as_str().unwrap());
        // The keys a session under the bond uses: stage 1's derivation, with `b` in `k`'s place.
        for (way, name) in [(Way::Up, "up"), (Way::Down, "down")] {
            assert_eq!(hex(&crypto::hkdf_sha256_32(&pairing.key, way.info()).unwrap()), bond["keys"][name].as_str().unwrap(), "{name}");
        }
        // Public by design: 32 ASCII bytes that say what they are, and two channel names of
        // stage 1's form that start `rws-dev` and differ from the development code's.
        assert_eq!(&pairing.key, b"rigwake-screen development bond!");
        let code = development();
        for name in [pairing.up.as_str(), pairing.down.as_str()] {
            assert!(name.starts_with("rws-dev"), "{name}");
            assert!(name != code.up.as_str() && name != code.down.as_str(), "{name}");
        }
        assert_ne!(pairing.up, pairing.down);
    }

    #[test]
    fn a_protected_file_loads() {
        let vectors = vectors();
        let entry = &vectors["pairing"][0];
        let temp = TempFolder::new();
        let path = temp.path().join("screen-pairing.bin");
        save(&path, code(entry));
        // The file doesn't hold the code in clear.
        let blob = fs::read(&path).unwrap();
        assert!(!blob.windows(PREFIX.len()).any(|part| part == PREFIX.as_bytes()));
        let mut watcher = Watcher::new(path);
        paired(watcher.poll(), entry);
        assert!(watcher.poll().is_none());
    }

    #[test]
    fn a_file_protected_without_our_entropy_is_unusable() {
        let vectors = vectors();
        let good = code(&vectors["pairing"][0]);
        let bad = code(&vectors["badPairing"][13]); // v is 2
        let temp = TempFolder::new();
        let path = temp.path().join("screen-pairing.bin");
        let blobs = [
            crypto::protect(good.as_bytes(), b"").unwrap(),
            crypto::protect(good.as_bytes(), b"rigwake-screen pairing v2").unwrap(),
            b"not a protected blob".to_vec(),
            Vec::new(),
            crypto::protect(b"\xff\xfe not UTF-8", ENTROPY).unwrap(),
            crypto::protect(format!("{good}\n").as_bytes(), ENTROPY).unwrap(),
            vec![0; MOST_READ as usize + 1],
        ];
        for blob in blobs {
            write_replacing(&path, &blob).unwrap();
            let mut watcher = Watcher::new(path.clone());
            match watcher.poll() {
                Some(Loaded::Unusable(why)) => assert!(!why.contains(good.strip_prefix(PREFIX).unwrap()), "{why}"),
                other => panic!("not unusable: {other:?}"),
            }
        }
        // Protected with our entropy, but not a good code: unusable, for the code's reason.
        save(&path, bad);
        match Watcher::new(path.clone()).poll() {
            Some(Loaded::Unusable(why)) => assert_eq!(Err(why), parse_code(bad).map(|_| ())),
            other => panic!("not unusable: {other:?}"),
        }
    }

    #[test]
    fn the_watcher_sees_a_new_file_a_change_and_a_removal() {
        let vectors = vectors();
        let (a, b) = (&vectors["pairing"][0], &vectors["pairing"][1]);
        let temp = TempFolder::new();
        let path = temp.path().join("screen-pairing.bin");
        let mut watcher = Watcher::new(path.clone());
        // The first poll always says what it found; after that, only changes.
        assert!(matches!(watcher.poll(), Some(Loaded::NotPaired)));
        assert!(watcher.poll().is_none());
        save(&path, code(a));
        paired(watcher.poll(), a);
        assert!(watcher.poll().is_none());
        save(&path, code(b));
        paired(watcher.poll(), b);
        assert!(watcher.poll().is_none());
        // The same code saved again is a new file (DPAPI's blob differs each time): reported.
        save(&path, code(b));
        paired(watcher.poll(), b);
        fs::remove_file(&path).unwrap();
        assert!(matches!(watcher.poll(), Some(Loaded::NotPaired)));
        assert!(watcher.poll().is_none());
        fs::write(&path, b"broken").unwrap();
        assert!(matches!(watcher.poll(), Some(Loaded::Unusable(_))));
        assert!(watcher.poll().is_none());
        save(&path, code(a));
        paired(watcher.poll(), a);
        // The whole folder gone reads as not paired too.
        drop(temp);
        assert!(matches!(watcher.poll(), Some(Loaded::NotPaired)));
    }

    #[test]
    fn a_read_error_keeps_what_was_loaded() {
        use std::os::windows::fs::OpenOptionsExt;
        let vectors = vectors();
        let entry = &vectors["pairing"][0];
        let temp = TempFolder::new();
        let path = temp.path().join("screen-pairing.bin");
        save(&path, code(entry));
        let lock = || fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        // Unreadable at the first poll: unusable, said once.
        let mut watcher = Watcher::new(path.clone());
        let held = lock();
        assert!(matches!(watcher.poll(), Some(Loaded::Unusable(_))));
        assert!(watcher.poll().is_none());
        drop(held);
        paired(watcher.poll(), entry);
        // Unreadable for a moment after it loaded: nothing changes, and nothing after either.
        let held = lock();
        assert!(watcher.poll().is_none());
        drop(held);
        assert!(watcher.poll().is_none());
    }
}
