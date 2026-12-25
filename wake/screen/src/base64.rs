//! Base64 in the two forms the helper needs: base64url without padding, for the
//! envelope and the pairing code, and the standard form with padding, for pointer
//! shapes, which the page reads with `atob`.

const URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `bytes` as base64url, without padding.
pub fn encode_url(bytes: &[u8]) -> String {
    encode(bytes, URL, false)
}

/// `bytes` as standard base64, with `=` padding.
pub fn encode_std(bytes: &[u8]) -> String {
    encode(bytes, STANDARD, true)
}

/// Reads base64url without padding. Anything but `A-Z a-z 0-9 - _` gives None, and so
/// does a length that leaves a lone character at the end. The bits past the last whole
/// byte are ignored, as `atob` does.
pub fn decode_url(text: &str) -> Option<Vec<u8>> {
    let text = text.as_bytes();
    if text.len() % 4 == 1 {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3 + 2);
    for group in text.chunks(4) {
        let mut bits = 0u32;
        for (at, &character) in group.iter().enumerate() {
            bits |= url_value(character)? << (18 - 6 * at);
        }
        let whole = [(bits >> 16) as u8, (bits >> 8) as u8, bits as u8];
        // Two characters hold one whole byte, three hold two, four hold three.
        bytes.extend_from_slice(&whole[..group.len() - 1]);
    }
    Some(bytes)
}

/// Each group of up to three bytes becomes four characters; a short last group
/// becomes two or three, then padding if asked for.
fn encode(bytes: &[u8], alphabet: &[u8; 64], pad: bool) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let mut bits = 0u32;
        for (at, &byte) in group.iter().enumerate() {
            bits |= u32::from(byte) << (16 - 8 * at);
        }
        for at in 0..4 {
            if at <= group.len() {
                text.push(char::from(alphabet[((bits >> (18 - 6 * at)) & 63) as usize]));
            } else if pad {
                text.push('=');
            }
        }
    }
    text
}

/// The six bits a base64url character stands for.
fn url_value(character: u8) -> Option<u32> {
    let value = match character {
        b'A'..=b'Z' => character - b'A',
        b'a'..=b'z' => character - b'a' + 26,
        b'0'..=b'9' => character - b'0' + 52,
        b'-' => 62,
        b'_' => 63,
        _ => return None,
    };
    Some(u32::from(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4648's test vectors: the text, then its standard form.
    const RFC4648: [(&str, &str); 7] = [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];

    #[test]
    fn url_round_trips() {
        for (plain, standard) in RFC4648 {
            let url = standard.trim_end_matches('=');
            assert_eq!(encode_url(plain.as_bytes()), url, "{plain}");
            assert_eq!(decode_url(url).as_deref(), Some(plain.as_bytes()), "{url}");
        }
        // The two characters that differ from the standard alphabet.
        assert_eq!(encode_url(&[0xfb, 0xff]), "-_8");
        assert_eq!(decode_url("-_8"), Some(vec![0xfb, 0xff]));
        // Every byte value, at every length up to 3 past a whole group.
        let bytes: Vec<u8> = (0..=255).collect();
        for length in 0..=bytes.len() {
            let text = encode_url(&bytes[..length]);
            assert_eq!(decode_url(&text).as_deref(), Some(&bytes[..length]), "{length}");
        }
    }

    #[test]
    fn url_refuses_padding_and_odd_lengths() {
        for bad in ["Zg==", "Zm8=", "Zm9vYg==", "Z", "Zm9vY", "=", "===="] {
            assert_eq!(decode_url(bad), None, "{bad}");
        }
        // The bits past the last whole byte are ignored, as `atob` does.
        assert_eq!(decode_url("Zh"), Some(b"f".to_vec()));
        assert_eq!(decode_url("Zm9"), Some(b"fo".to_vec()));
    }

    #[test]
    fn url_refuses_other_characters() {
        for bad in ["Zm9v+A", "Zm9v/A", "Zm 9v", "Zm9v\n", "Zm9v.A", "Zm9v\u{e9}", "Zm\09v"] {
            assert_eq!(decode_url(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn std_matches_rfc4648_vectors() {
        for (plain, standard) in RFC4648 {
            assert_eq!(encode_std(plain.as_bytes()), standard, "{plain}");
        }
        assert_eq!(encode_std(&[0xfb, 0xff]), "+/8=");
        assert_eq!(encode_std(&[0xfb, 0xff, 0xfe]), "+//+");
    }
}
