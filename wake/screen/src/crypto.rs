//! The crypto calls, through Windows' own CNG and DPAPI, and nothing else: random
//! bytes, SHA-256, HMAC-SHA256, HMAC-SHA1 (the link check's signature, for the gate),
//! HKDF-SHA256 for one 32-byte block, AES-256-GCM, and
//! protecting and unprotecting data for the account the helper runs as (the system, in the
//! installed core), with no machine flag.
//!
//! CNG's algorithm pseudo-handles (Windows 10 and later) need nothing opened or closed;
//! only a key has a handle of its own.

use std::sync::atomic::{Ordering, compiler_fence};

use windows::Win32::Foundation::{HLOCAL, LocalFree, NTSTATUS};
use windows::Win32::Security::Cryptography::{
    BCRYPT_AES_GCM_ALG_HANDLE, BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO, BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
    BCRYPT_FLAGS, BCRYPT_HMAC_SHA1_ALG_HANDLE, BCRYPT_HMAC_SHA256_ALG_HANDLE, BCRYPT_KEY_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptDecrypt,
    BCryptDestroyKey, BCryptEncrypt, BCryptGenRandom, BCryptGenerateSymmetricKey, BCryptHash, CRYPT_INTEGER_BLOB,
    CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

/// A crypto call failed. The text says which, then Windows' words; never any data.
#[derive(Debug, Clone, PartialEq)]
pub struct CryptoError(pub String);

/// The length of an AES-GCM tag, which follows the cipher text.
const TAG: usize = 16;

/// Fills `out` with random bytes from the system's preferred generator.
pub fn random(out: &mut [u8]) -> Result<(), CryptoError> {
    // One call fills at most u32::MAX bytes.
    for part in out.chunks_mut(u32::MAX as usize) {
        // SAFETY: no algorithm handle, with the flag that asks for the system's own
        // generator; the call writes `part.len()` bytes into `part`, which lives through it.
        let status = unsafe { BCryptGenRandom(None, part, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
        check(status, "making random bytes")?;
    }
    Ok(())
}

/// SHA-256 of `data`: the bond's hashes. Windows' own, through the same call as the HMAC below.
pub fn sha256(data: &[u8]) -> Result<[u8; 32], CryptoError> {
    length(data.len(), "the hashed data")?;
    let mut hash = [0u8; 32];
    // SAFETY: the SHA-256 pseudo-handle needs nothing opened and takes no secret; the call
    // reads `data` and writes 32 bytes into `hash`, both living through it. The length fits a
    // u32 (checked above), so the library's conversion can't fail.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) };
    check(status, "computing a hash")?;
    Ok(hash)
}

/// HMAC-SHA256 of `data` under `key`.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<[u8; 32], CryptoError> {
    length(key.len(), "the HMAC key")?;
    length(data.len(), "the HMAC data")?;
    let mut mac = [0u8; 32];
    // SAFETY: the HMAC-SHA256 pseudo-handle needs nothing opened; the call reads `key`
    // and `data` and writes 32 bytes into `mac`, all three living through it. Both
    // lengths fit a u32 (checked above), so the library's conversion can't fail.
    let status = unsafe { BCryptHash(BCRYPT_HMAC_SHA256_ALG_HANDLE, Some(key), data, &mut mac) };
    check(status, "computing an HMAC")?;
    Ok(mac)
}

/// HMAC-SHA1 failed: one fixed error with no text (stage 3, step 1's review, note 9). The gate runs
/// this hash on a stranger's packet, so a failure makes and keeps nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HashFailed;

/// HMAC-SHA1 of `data` under `key`: the signature of a link check (RFC 8489, 14.5), which the
/// forwarded socket's gate checks (stage 3, plan reading 4).
/// Windows' own, through the same call as the HMAC above. It allocates nothing, a failure neither.
pub fn hmac_sha1(key: &[u8], data: &[u8]) -> Result<[u8; 20], HashFailed> {
    if u32::try_from(key.len()).is_err() || u32::try_from(data.len()).is_err() {
        return Err(HashFailed);
    }
    let mut mac = [0u8; 20];
    // SAFETY: the HMAC-SHA1 pseudo-handle needs nothing opened; the call reads `key` and `data`
    // and writes 20 bytes into `mac`, all three living through it. Both lengths fit a u32
    // (checked above), so the library's conversion can't fail.
    let status = unsafe { BCryptHash(BCRYPT_HMAC_SHA1_ALG_HANDLE, Some(key), data, &mut mac) };
    if status.is_err() {
        return Err(HashFailed);
    }
    Ok(mac)
}

/// HKDF-SHA256 with the all-zero salt, cut to 32 bytes: PRK = HMAC(32 zero bytes, ikm),
/// then OKM = HMAC(PRK, info || 0x01). One block is all 32 bytes need.
pub fn hkdf_sha256_32(ikm: &[u8], info: &[u8]) -> Result<[u8; 32], CryptoError> {
    let mut prk = hmac_sha256(&[0; 32], ikm)?;
    let mut block = Vec::with_capacity(info.len() + 1);
    block.extend_from_slice(info);
    block.push(1);
    let okm = hmac_sha256(&prk, &block);
    wipe(&mut prk);
    okm
}

/// Overwrites `bytes` with zeros in a way the compiler keeps, for key bytes once a key
/// handle holds them or they are no longer needed.
pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` comes from a `&mut u8`, so it is valid, aligned and not shared.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// An AES-256-GCM key held by CNG. Dropping it destroys the key.
pub struct AesGcmKey {
    handle: BCRYPT_KEY_HANDLE,
}

// SAFETY: a CNG key handle isn't tied to the thread that made it, so the key may move to
// another thread. It stays !Sync (the raw handle inside makes it so): one thread at a time.
unsafe impl Send for AesGcmKey {}

impl AesGcmKey {
    /// Makes a key from its 32 bytes. CNG keeps a copy of its own, so the caller may
    /// wipe theirs at once.
    pub fn new(key: &[u8; 32]) -> Result<AesGcmKey, CryptoError> {
        let mut handle = BCRYPT_KEY_HANDLE::default();
        // SAFETY: the AES-GCM pseudo-handle needs nothing opened; with no key object
        // buffer CNG allocates its own; the call reads the 32 bytes of `key` and writes
        // the new handle into `handle`, both living through it.
        let status = unsafe { BCryptGenerateSymmetricKey(BCRYPT_AES_GCM_ALG_HANDLE, &mut handle, None, key, 0) };
        check(status, "making an AES-GCM key")?;
        Ok(AesGcmKey { handle })
    }

    /// Encrypts `plain` and gives the cipher text followed by the 16-byte tag. `aad`
    /// is authenticated but not sent. The caller makes a fresh nonce for every call.
    pub fn seal(&self, nonce: &[u8; 12], aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let text_length = length(plain.len(), "the plain text")?;
        let mut sealed = vec![0u8; plain.len() + TAG];
        let (text, tag) = sealed.split_at_mut(plain.len());
        let info = mode_info(nonce, aad, tag.as_mut_ptr())?;
        let mut written = 0u32;
        // SAFETY: the key handle is live (it is destroyed only on drop). `info` points at
        // `nonce` and `aad`, which CNG only reads, and at `tag`, 16 bytes it writes; `plain`
        // is read and `text`, as long as `plain`, is written. All of them live through
        // the call, `text` and `tag` don't overlap, and every length fits a u32.
        let status = unsafe {
            BCryptEncrypt(
                self.handle,
                some(plain),
                Some((&raw const info).cast()),
                None,
                some_mut(text),
                &mut written,
                BCRYPT_FLAGS(0),
            )
        };
        check(status, "sealing with AES-GCM")?;
        if written != text_length {
            return Err(CryptoError(format!("sealing with AES-GCM: {written} bytes written, not {text_length}")));
        }
        Ok(sealed)
    }

    /// Decrypts `sealed` (the cipher text, then the tag) and checks it. A wrong tag,
    /// key, nonce or additional data, or an input shorter than a tag, gives None.
    pub fn open(&self, nonce: &[u8; 12], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
        let text_length = sealed.len().checked_sub(TAG)?;
        let (text, tag) = sealed.split_at(text_length);
        let expected = length(text_length, "the cipher text").ok()?;
        // CNG reads the tag through a pointer it may write through, so it gets a copy.
        let mut tag = <[u8; TAG]>::try_from(tag).ok()?;
        let info = mode_info(nonce, aad, tag.as_mut_ptr()).ok()?;
        let mut plain = vec![0u8; text_length];
        let mut written = 0u32;
        // SAFETY: the key handle is live. `info` points at `nonce`, `aad` and the copy of
        // the tag, which CNG reads; `text` is read and `plain`, as long as `text`, is
        // written. All of them live through the call, and every length fits a u32.
        let status = unsafe {
            BCryptDecrypt(
                self.handle,
                some(text),
                Some((&raw const info).cast()),
                None,
                some_mut(&mut plain),
                &mut written,
                BCRYPT_FLAGS(0),
            )
        };
        if status.is_ok() && written == expected {
            Some(plain)
        } else {
            wipe(&mut plain);
            None
        }
    }
}

impl Drop for AesGcmKey {
    fn drop(&mut self) {
        // SAFETY: the handle came from BCryptGenerateSymmetricKey and is destroyed only
        // here, once.
        let _ = unsafe { BCryptDestroyKey(self.handle) };
    }
}

/// Unprotects a blob that DPAPI protected, for the account the helper runs as or for the whole
/// machine (the blob says which), with the same `entropy` (empty: none). Windows may never show a
/// prompt for it.
pub fn unprotect(blob: &[u8], entropy: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let input = borrowed(blob)?;
    let extra = borrowed(entropy)?;
    let mut output = LocalBlob::default();
    // SAFETY: `input` and `extra` point at `blob` and `entropy`, which DPAPI only reads
    // and which live through the call. No description is asked for and there is no
    // prompt. The output's bytes are allocated by Windows; `LocalBlob` frees them.
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            (!entropy.is_empty()).then_some(&raw const extra),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output.0,
        )
    }
    .map_err(failed("unprotecting"))?;
    Ok(output.bytes().to_vec())
}

/// Protects `data` for the account the helper runs as, with no machine flag, with `entropy`
/// (empty: none): the bond file, and in the tests the pairing file as today's Setup writes it.
pub fn protect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>, CryptoError> {
    protect_with(data, entropy, CRYPTPROTECT_UI_FORBIDDEN)
}

/// Protects `data` for the whole machine, with `entropy`: the pairing file alone, which the pairing
/// program writes as administrator and the core reads as the system (full access, build step 2,
/// Part K). Any account on this PC can unprotect it, so the data folder's list is its only guard.
/// The bond never takes this.
pub fn protect_for_machine(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>, CryptoError> {
    protect_with(data, entropy, CRYPTPROTECT_UI_FORBIDDEN | CRYPTPROTECT_LOCAL_MACHINE)
}

fn protect_with(data: &[u8], entropy: &[u8], flags: u32) -> Result<Vec<u8>, CryptoError> {
    let input = borrowed(data)?;
    let extra = borrowed(entropy)?;
    let mut output = LocalBlob::default();
    // SAFETY: as in `unprotect`: the inputs are only read and live through the call, no
    // description and no prompt, and `LocalBlob` frees what Windows allocated.
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            (!entropy.is_empty()).then_some(&raw const extra),
            None,
            None,
            flags,
            &mut output.0,
        )
    }
    .map_err(failed("protecting"))?;
    Ok(output.bytes().to_vec())
}

/// GCM's parameters for one call: the nonce, the additional data and where the tag is.
/// The pointers are into the caller's buffers, which must outlive the call that reads it.
fn mode_info(
    nonce: &[u8; 12],
    aad: &[u8],
    tag: *mut u8,
) -> Result<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO, CryptoError> {
    Ok(BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_ptr().cast_mut(),
        cbNonce: nonce.len() as u32,
        pbAuthData: if aad.is_empty() { std::ptr::null_mut() } else { aad.as_ptr().cast_mut() },
        cbAuthData: length(aad.len(), "the additional data")?,
        pbTag: tag,
        cbTag: TAG as u32,
        ..Default::default()
    })
}

/// A length as the u32 Windows takes; longer is refused, never cut.
fn length(bytes: usize, what: &'static str) -> Result<u32, CryptoError> {
    u32::try_from(bytes).map_err(|_| CryptoError(format!("{what} is too long")))
}

/// Bytes for a call that takes none as a null pointer.
fn some(bytes: &[u8]) -> Option<&[u8]> {
    (!bytes.is_empty()).then_some(bytes)
}

/// The same, for bytes the call writes.
fn some_mut(bytes: &mut [u8]) -> Option<&mut [u8]> {
    (!bytes.is_empty()).then_some(bytes)
}

/// Ok for a success status; otherwise what failed, then Windows' words.
fn check(status: NTSTATUS, what: &'static str) -> Result<(), CryptoError> {
    status.ok().map_err(failed(what))
}

/// Turns a Windows error into a crypto error: what failed, then Windows' words.
fn failed(what: &'static str) -> impl Fn(windows::core::Error) -> CryptoError {
    move |error| CryptoError(format!("{what}: {error}"))
}

/// A DPAPI blob that points at `bytes`, for a call that only reads it.
fn borrowed(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB, CryptoError> {
    Ok(CRYPT_INTEGER_BLOB { cbData: length(bytes.len(), "the data")?, pbData: bytes.as_ptr().cast_mut() })
}

/// A blob whose bytes DPAPI allocated. Dropping it wipes and frees them.
#[derive(Default)]
struct LocalBlob(CRYPT_INTEGER_BLOB);

impl LocalBlob {
    fn bytes(&mut self) -> &mut [u8] {
        if self.0.pbData.is_null() {
            return &mut [];
        }
        // SAFETY: DPAPI filled the blob: `pbData` points at `cbData` bytes it allocated,
        // which live until the drop below frees them; `&mut self` keeps them unshared.
        unsafe { std::slice::from_raw_parts_mut(self.0.pbData, self.0.cbData as usize) }
    }
}

impl Drop for LocalBlob {
    fn drop(&mut self) {
        if self.0.pbData.is_null() {
            return;
        }
        wipe(self.bytes());
        // SAFETY: DPAPI allocates its output with LocalAlloc; it is freed only here, once.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0.pbData.cast()))) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bytes from hex digits. Test data only.
    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
    }

    #[test]
    fn hmac_matches_rfc4231_case_2() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?").unwrap();
        assert_eq!(mac.to_vec(), hex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"));
    }

    #[test]
    fn hmac_sha1_matches_the_rfc_2202_vectors() {
        // RFC 2202, section 3: all seven test cases for HMAC-SHA-1, among them a key shorter than
        // the digest, keys longer than a block (hashed first), and data longer than a block.
        let mut key_4 = Vec::new();
        for byte in 1..=25u8 {
            key_4.push(byte);
        }
        let cases: [(Vec<u8>, Vec<u8>, &str); 7] = [
            (vec![0x0b; 20], b"Hi There".to_vec(), "b617318655057264e28bc0b6fb378c8ef146be00"),
            (b"Jefe".to_vec(), b"what do ya want for nothing?".to_vec(), "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"),
            (vec![0xaa; 20], vec![0xdd; 50], "125d7342b9ac11cd91a39af48aa17b4f63f175d3"),
            (key_4, vec![0xcd; 50], "4c9007f4026250c6bc8414f9bf50c86c2d7235da"),
            (vec![0x0c; 20], b"Test With Truncation".to_vec(), "4c1a03424b55e07fe7f27be1d58bb9324a9a5a04"),
            (
                vec![0xaa; 80],
                b"Test Using Larger Than Block-Size Key - Hash Key First".to_vec(),
                "aa4ae5e15272d00e95705637ce8a3b55ed402112",
            ),
            (
                vec![0xaa; 80],
                b"Test Using Larger Than Block-Size Key and Larger Than One Block-Size Data".to_vec(),
                "e8e99d0f45237d786d6bbaa7965c7808bbff1a91",
            ),
        ];
        for (n, (key, data, mac)) in cases.iter().enumerate() {
            assert_eq!(hmac_sha1(key, data).unwrap().to_vec(), hex(mac), "case {}", n + 1);
        }
        // Not the SHA-256 HMAC beside it, cut short.
        assert_ne!(hmac_sha1(b"Jefe", b"abc").unwrap()[..], hmac_sha256(b"Jefe", b"abc").unwrap()[..20]);
    }

    #[test]
    fn a_failed_hmac_sha1_is_one_fixed_error_with_no_text() {
        // Stage 3, step 1's review, note 9 (the step 2 plan's reading 21): the gate's hash, run on a
        // stranger's packet, makes no text when Windows' call fails. Its error is one value with no
        // field, so nothing is made or kept for it.
        let failed: Result<[u8; 20], HashFailed> = Err(HashFailed);
        assert_eq!(size_of::<HashFailed>(), 0);
        assert_eq!(format!("{failed:?}"), "Err(HashFailed)");
        // Its body names no text maker: no format!, no CryptoError, no `check` or `length` (both make
        // a text on a failure).
        let code = include_str!("crypto.rs");
        let start = code.find("pub fn hmac_sha1(").expect("the function");
        let end = start + code[start..].find("\n}").expect("its end");
        let body = &code[start..end];
        for word in ["format!", "CryptoError", "check(", "length(", "String", "to_string"] {
            assert!(!body.contains(word), "hmac_sha1 names {word}");
        }
    }

    #[test]
    fn sha256_matches_the_standards_examples() {
        // FIPS 180-2's examples: one block ("abc"), two blocks, and a million "a"s; and the
        // empty message, whose hash the standard's later editions print too.
        assert_eq!(sha256(b"").unwrap().to_vec(), hex("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"));
        assert_eq!(sha256(b"abc").unwrap().to_vec(), hex("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        let two_blocks = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(sha256(two_blocks).unwrap().to_vec(), hex("248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"));
        let million = vec![b'a'; 1_000_000];
        assert_eq!(sha256(&million).unwrap().to_vec(), hex("cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"));
        // A plain hash, not the HMAC beside it: no key, so not HMAC's value for an empty key.
        assert_ne!(sha256(b"abc").unwrap(), hmac_sha256(b"", b"abc").unwrap());
    }

    #[test]
    fn hkdf_matches_rfc5869_case_3() {
        // Case 3 has no salt (HKDF then uses 32 zero bytes, as we always do) and no info.
        let ikm = [0x0b; 22];
        let prk = hmac_sha256(&[0; 32], &ikm).unwrap();
        assert_eq!(prk.to_vec(), hex("19ef24a32c717b167f33a91d6f648bdf96596776afdb6377ac434c1c293ccb04"));
        // The case asks for 42 bytes; the first 32 are the first block.
        let okm = hkdf_sha256_32(&ikm, b"").unwrap();
        assert_eq!(okm.to_vec(), hex("8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d"));
    }

    #[test]
    fn gcm_matches_a_published_aes256_vector() {
        // Test case 16 of McGrew and Viega's GCM specification: a 256-bit key, a 96-bit
        // nonce, additional data, and a plain text that isn't a whole number of blocks.
        let key: [u8; 32] = hex("feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308").try_into().unwrap();
        let nonce: [u8; 12] = hex("cafebabefacedbaddecaf888").try_into().unwrap();
        let aad = hex("feedfacedeadbeeffeedfacedeadbeefabaddad2");
        let plain = hex(concat!(
            "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72",
            "1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
        ));
        let sealed = hex(concat!(
            "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa",
            "8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662",
            "76fc6ece0f4e1768cddf8853bb2d551b",
        ));
        let key = AesGcmKey::new(&key).unwrap();
        assert_eq!(key.seal(&nonce, &aad, &plain).unwrap(), sealed);
        assert_eq!(key.open(&nonce, &aad, &sealed), Some(plain));
    }

    #[test]
    fn gcm_refuses_a_changed_tag_or_ad() {
        let key = AesGcmKey::new(&[7; 32]).unwrap();
        let nonce = [9; 12];
        let sealed = key.seal(&nonce, b"rws1|up", b"some plain text").unwrap();
        assert_eq!(sealed.len(), 15 + 16);
        assert_eq!(key.open(&nonce, b"rws1|up", &sealed).as_deref(), Some(&b"some plain text"[..]));

        let mut tag_changed = sealed.clone();
        *tag_changed.last_mut().unwrap() ^= 1;
        assert_eq!(key.open(&nonce, b"rws1|up", &tag_changed), None);
        let mut text_changed = sealed.clone();
        text_changed[0] ^= 1;
        assert_eq!(key.open(&nonce, b"rws1|up", &text_changed), None);
        assert_eq!(key.open(&nonce, b"rws1|down", &sealed), None);
        assert_eq!(key.open(&nonce, b"", &sealed), None);
        assert_eq!(key.open(&[8; 12], b"rws1|up", &sealed), None);
        assert_eq!(AesGcmKey::new(&[6; 32]).unwrap().open(&nonce, b"rws1|up", &sealed), None);
        // Shorter than a tag, and a tag alone that is wrong.
        assert_eq!(key.open(&nonce, b"rws1|up", &sealed[..15]), None);
        assert_eq!(key.open(&nonce, b"rws1|up", &[0; 16]), None);

        // Nothing to hide still gets a tag, and opens to nothing.
        let empty = key.seal(&nonce, b"", b"").unwrap();
        assert_eq!(empty.len(), 16);
        assert_eq!(key.open(&nonce, b"", &empty), Some(Vec::new()));
    }

    #[test]
    fn random_fills_and_differs() {
        let mut first = [0u8; 32];
        let mut second = [0u8; 32];
        random(&mut first).unwrap();
        random(&mut second).unwrap();
        assert_ne!(first, [0; 32]);
        assert_ne!(first, second);
        random(&mut []).unwrap();
    }

    #[test]
    fn protect_then_unprotect_round_trips() {
        let data = b"rigwake-screen:a pairing code stands here";
        let blob = protect(data, b"rigwake-screen pairing v1").unwrap();
        assert!(!blob.windows(data.len()).any(|part| part == data), "the blob holds the data in clear");
        assert_eq!(unprotect(&blob, b"rigwake-screen pairing v1").unwrap(), data);
        // Without entropy on both sides too.
        assert_eq!(unprotect(&protect(data, b"").unwrap(), b"").unwrap(), data);
    }

    /// The flags a protected blob keeps, at their place in its head: after its version, provider,
    /// master key version and master key (4 + 16 + 4 + 16 bytes).
    fn blob_flags(blob: &[u8]) -> u32 {
        u32::from_le_bytes(blob[40..44].try_into().unwrap())
    }

    /// The pairing file's protection is for the machine: the blob says so, and it reads back with
    /// the entropy only. The bond's protection keeps no machine flag.
    #[test]
    fn protect_for_machine_sets_the_machine_flag_and_round_trips() {
        let data = b"rigwake-screen:a made-up pairing code stands here";
        let blob = protect_for_machine(data, b"rigwake-screen pairing v1").unwrap();
        assert!(!blob.windows(data.len()).any(|part| part == data), "the blob holds the data in clear");
        assert_ne!(blob_flags(&blob) & CRYPTPROTECT_LOCAL_MACHINE, 0, "no machine flag");
        assert_eq!(unprotect(&blob, b"rigwake-screen pairing v1").unwrap(), data);
        assert!(unprotect(&blob, b"rigwake-screen pairing v2").is_err());
        assert_eq!(blob_flags(&protect(data, b"rigwake-screen pairing v1").unwrap()) & CRYPTPROTECT_LOCAL_MACHINE, 0);
    }

    #[test]
    fn unprotect_refuses_other_entropy() {
        let blob = protect(b"secret", b"rigwake-screen pairing v1").unwrap();
        assert!(unprotect(&blob, b"rigwake-screen pairing v2").is_err());
        assert!(unprotect(&blob, b"").is_err());
        let mut changed = blob.clone();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        assert!(unprotect(&changed, b"rigwake-screen pairing v1").is_err());
        assert!(unprotect(b"not a protected blob", b"rigwake-screen pairing v1").is_err());
        assert!(unprotect(b"", b"").is_err());
    }

    #[test]
    fn wipe_zeroes_every_byte() {
        let mut key = [0xa5u8; 32];
        wipe(&mut key);
        assert_eq!(key, [0; 32]);
    }
}
