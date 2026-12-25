//! The account that installed RigWake Screen. The install writes its id from the administrator's
//! own token into `screen-account.txt` in the data folder, one line; the core reads it to tell
//! the owner at the PC's screen from another account and from nobody, and serves only the owner's
//! desktop. The id itself goes nowhere else: not into a log line, a test or the repo. What the
//! log says is only `owner`, `other` or `none`, and an id's Debug form hides it.
//!
//! Design: "Another Windows user at the PC" under "Threats that change", in
//! docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md. Its build step 2 plan,
//! reading 5.

use std::fmt;

/// The most the account file may hold: an id of fifteen numbers, and room to spare.
pub const MOST: usize = 256;

/// The most numbers after the authority that an id may have, as Windows allows.
const MOST_PARTS: usize = 15;

/// An account's id, as numbers. Two ids are the same account when their numbers are.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountId {
    authority: u64,
    parts: Vec<u32>,
}

impl fmt::Debug for AccountId {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("AccountId(..)")
    }
}

impl AccountId {
    /// An id in Windows' text form: `S-1-`, the authority, then one to fifteen numbers, each
    /// split by `-`, in decimal with no sign, no space and no leading zero. None for anything
    /// else.
    pub fn parse(text: &str) -> Option<AccountId> {
        let mut numbers = text.strip_prefix("S-1-")?.split('-');
        let authority = number(numbers.next()?, (1 << 48) - 1)?;
        let parts = numbers.map(|part| number(part, u64::from(u32::MAX)).map(|part| part as u32)).collect::<Option<Vec<u32>>>()?;
        (1..=MOST_PARTS).contains(&parts.len()).then_some(AccountId { authority, parts })
    }
}

/// A number in decimal, no larger than `most`: digits only, and no leading zero but in 0 itself.
fn number(text: &str, most: u64) -> Option<u64> {
    let well_made = !text.is_empty() && text.len() <= 15 && text.bytes().all(|byte| byte.is_ascii_digit());
    if !well_made || (text.len() > 1 && text.starts_with('0')) {
        return None;
    }
    text.parse().ok().filter(|&value| value <= most)
}

/// The account file's bytes: one id, alone on its line, the line's end and a UTF-8 mark before
/// it allowed. Anything else, an empty file or a second line among it, is nothing.
pub fn read(bytes: &[u8]) -> Option<AccountId> {
    if bytes.len() > MOST {
        return None;
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let line = bytes.strip_suffix(b"\r\n").or_else(|| bytes.strip_suffix(b"\n")).unwrap_or(bytes);
    AccountId::parse(std::str::from_utf8(line).ok()?)
}

/// Who is at the PC's screen, as the log says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// The account that installed RigWake Screen.
    Owner,
    /// Another account, or anyone while no account is known.
    Other,
    /// Nobody is signed in.
    Nobody,
}

impl Who {
    pub fn word(self) -> &'static str {
        match self {
            Who::Owner => "owner",
            Who::Other => "other",
            Who::Nobody => "none",
        }
    }
}

/// The system's own account: its well-known id is authority 5, then 18.
const SYSTEM: (u64, u32) = (5, 18);

/// Whether an account, read from a token as Windows' text form, is the system's own. False when
/// the id could not be read or is not one.
pub fn is_system(text: Option<&str>) -> bool {
    text.and_then(AccountId::parse).is_some_and(|id| id.authority == SYSTEM.0 && id.parts == [SYSTEM.1])
}

impl AccountId {
    /// The id in Windows' text form, for the one place that needs it: the list of the core's wake
    /// event. Never for a log line.
    pub fn text(&self) -> String {
        let mut text = format!("S-1-{}", self.authority);
        for part in &self.parts {
            text.push('-');
            text.push_str(&part.to_string());
        }
        text
    }
}

/// Who `at_screen` is, against the account file's `known` id. With no known id nobody is the owner.
pub fn who(known: Option<&AccountId>, at_screen: Option<&AccountId>) -> Who {
    match (known, at_screen) {
        (_, None) => Who::Nobody,
        (Some(known), Some(at_screen)) if known == at_screen => Who::Owner,
        (_, Some(_)) => Who::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made-up ids of the well-known shapes only: the system's, Administrators' and Users'. No
    // real account's id is in any test.
    const SYSTEM: &str = "S-1-5-18";
    const ADMINISTRATORS: &str = "S-1-5-32-544";
    const USERS: &str = "S-1-5-32-545";

    fn id(text: &str) -> AccountId {
        AccountId::parse(text).expect("a made-up id")
    }

    #[test]
    fn the_account_file_is_one_id_or_nothing() {
        for text in [SYSTEM, ADMINISTRATORS, USERS] {
            assert_eq!(read(text.as_bytes()), Some(id(text)), "{text}");
            assert_eq!(read(format!("{text}\r\n").as_bytes()), Some(id(text)), "{text}");
            assert_eq!(read(format!("{text}\n").as_bytes()), Some(id(text)), "{text}");
            assert_eq!(read(format!("\u{feff}{text}\r\n").as_bytes()), Some(id(text)), "{text}");
        }
        assert_ne!(id(ADMINISTRATORS), id(USERS));
        assert_ne!(id(SYSTEM), id(ADMINISTRATORS));
        // Fifteen numbers after the authority, and the largest of each.
        assert!(AccountId::parse("S-1-5-1-2-3-4-5-6-7-8-9-10-11-12-13-14-15").is_some());
        assert!(AccountId::parse("S-1-281474976710655-4294967295").is_some());
        assert!(AccountId::parse("S-1-0-0").is_some());

        let long = format!("{SYSTEM}{}", " ".repeat(MOST));
        for bytes in [
            &b""[..],
            b"\r\n",
            b"\n",
            b"\xef\xbb\xbf",
            b"S-1-5-18\r\nS-1-5-32-544",
            b"S-1-5-18\r\nS-1-5-32-544\r\n",
            b"S-1-5-18\r\n\r\n",
            b"S-1-5-18\r",
            b"S-1-5-18\n\r\n",
            b" S-1-5-18",
            b"S-1-5-18 ",
            b"S-1-5-18\t",
            b"s-1-5-18",
            b"S-2-5-18",
            b"S-1-5",
            b"S-1",
            b"S-",
            b"S-1-5-018",
            b"S-1-05-18",
            b"S-1-5-+18",
            b"S-1-5--18",
            b"S-1-5-18-",
            b"S-1-5-4294967296",
            b"S-1-281474976710656-18",
            b"S-1-0x5-18",
            b"S-1-5-1-2-3-4-5-6-7-8-9-10-11-12-13-14-15-16",
            b"S-1-5-\xff",
            b"\xef\xbb\xbf\xef\xbb\xbfS-1-5-18",
            long.as_bytes(),
        ] {
            assert_eq!(read(bytes), None, "{bytes:?}");
        }
        // The id never shows in a Debug line.
        let shown = format!("{:?} {:?}", id(ADMINISTRATORS), Some(id(USERS)));
        assert!(!shown.contains("544") && !shown.contains("545") && !shown.contains("S-1"), "{shown}");
    }

    #[test]
    fn the_owner_another_account_and_nobody_are_told_apart() {
        let owner = id(ADMINISTRATORS);
        assert_eq!(who(Some(&owner), Some(&id(ADMINISTRATORS))), Who::Owner);
        assert_eq!(who(Some(&owner), Some(&id(USERS))), Who::Other);
        assert_eq!(who(Some(&owner), Some(&id(SYSTEM))), Who::Other);
        assert_eq!(who(Some(&owner), None), Who::Nobody);
        // No account file, or one that can't be read: whoever is there is another account.
        assert_eq!(who(None, Some(&id(ADMINISTRATORS))), Who::Other);
        assert_eq!(who(None, None), Who::Nobody);
        let words: Vec<&str> = [Who::Owner, Who::Other, Who::Nobody].into_iter().map(Who::word).collect();
        assert_eq!(words, ["owner", "other", "none"]);
    }

    #[test]
    fn the_system_is_told_by_its_well_known_id_only() {
        assert!(is_system(Some(SYSTEM)));
        for other in [ADMINISTRATORS, USERS, "S-1-5-19", "S-1-5-20", "S-1-5-18-1", "S-1-1-18", "S-1-5-180", "s-1-5-18", " S-1-5-18", ""] {
            assert!(!is_system(Some(other)), "{other}");
        }
        assert!(!is_system(None));
        // The text form gives back what was read, and only for the wake event's list.
        for text in [SYSTEM, ADMINISTRATORS, USERS, "S-1-5-1-2-3-4-5-6-7-8-9-10-11-12-13-14-15", "S-1-281474976710655-4294967295"] {
            assert_eq!(id(text).text(), text);
        }
    }
}
