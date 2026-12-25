//! The key table: the 32 named keys the phone may send, and no others.
//! Design: "Keys" in docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//! The code on the wire is the key's scan code (set 1), with 0x80 added for an extended key. The
//! page knows each key by its W3C `code` name. No power, sleep, wake or media key is here, so the
//! phone can never ask for one. Each key also has Windows' virtual key, which only the read-back
//! after an up uses. Pure.

/// One named key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    /// The W3C `code` name the page knows it by.
    pub name: &'static str,
    /// The code on the wire.
    pub code: u8,
    /// Windows' virtual key for it: what its state is read back by after an up. Never sent: a
    /// named key goes by its scan code.
    pub vk: u16,
}

impl Key {
    /// The scan code (set 1), without the mark for an extended key.
    pub const fn scan(self) -> u8 {
        self.code & 0x7f
    }

    /// Whether the key is an extended one: Windows gets its scan code with the extended flag.
    pub const fn extended(self) -> bool {
        self.code & 0x80 != 0
    }
}

pub const LEFT_CTRL: u8 = 0x1d;
pub const LEFT_SHIFT: u8 = 0x2a;
pub const LEFT_ALT: u8 = 0x38;
pub const LEFT_WIN: u8 = 0xdb;
pub const BACKSPACE: u8 = 0x0e;
pub const SPACE: u8 = 0x39;

/// The two keys that open the lock picture, the only ones the helper ever presses by itself. The
/// phone names neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockKey {
    Ctrl,
    Space,
}

impl LockKey {
    pub const fn code(self) -> u8 {
        match self {
            LockKey::Ctrl => LEFT_CTRL,
            LockKey::Space => SPACE,
        }
    }

    /// Its name in the log.
    pub const fn word(self) -> &'static str {
        match self {
            LockKey::Ctrl => "ctrl",
            LockKey::Space => "space",
        }
    }
}

/// The only keys that can go down and up, or be held: Left Ctrl, Left Shift, Left Alt and Left
/// Win, lowest first. Every other key in the table is a tap only.
pub const MODIFIERS: [u8; 4] = [LEFT_CTRL, LEFT_SHIFT, LEFT_ALT, LEFT_WIN];

const fn key(name: &'static str, code: u8, vk: u16) -> Key {
    Key { name, code, vk }
}

/// The table, by code, lowest first. The last number is the key's virtual key. The four
/// modifiers have the left-hand ones, so a read of them says nothing about the right-hand keys.
pub const KEYS: [Key; 32] = [
    key("Escape", 0x01, 0x1b),
    key("Backspace", BACKSPACE, 0x08),
    key("Tab", 0x0f, 0x09),
    key("Enter", 0x1c, 0x0d),
    key("ControlLeft", LEFT_CTRL, 0xa2),
    key("ShiftLeft", LEFT_SHIFT, 0xa0),
    key("AltLeft", LEFT_ALT, 0xa4),
    key("Space", SPACE, 0x20),
    key("F1", 0x3b, 0x70),
    key("F2", 0x3c, 0x71),
    key("F3", 0x3d, 0x72),
    key("F4", 0x3e, 0x73),
    key("F5", 0x3f, 0x74),
    key("F6", 0x40, 0x75),
    key("F7", 0x41, 0x76),
    key("F8", 0x42, 0x77),
    key("F9", 0x43, 0x78),
    key("F10", 0x44, 0x79),
    key("F11", 0x57, 0x7a),
    key("F12", 0x58, 0x7b),
    key("Home", 0xc7, 0x24),
    key("ArrowUp", 0xc8, 0x26),
    key("PageUp", 0xc9, 0x21),
    key("ArrowLeft", 0xcb, 0x25),
    key("ArrowRight", 0xcd, 0x27),
    key("End", 0xcf, 0x23),
    key("ArrowDown", 0xd0, 0x28),
    key("PageDown", 0xd1, 0x22),
    key("Insert", 0xd2, 0x2d),
    key("Delete", 0xd3, 0x2e),
    key("MetaLeft", LEFT_WIN, 0x5b),
    key("ContextMenu", 0xdd, 0x5d),
];

/// The key with this wire code, if it is in the table.
pub fn by_code(code: u8) -> Option<Key> {
    KEYS.iter().copied().find(|key| key.code == code)
}

/// The key with this W3C `code` name, if it is in the table. Names are matched exactly.
pub fn by_name(name: &str) -> Option<Key> {
    KEYS.iter().copied().find(|key| key.name == name)
}

/// Whether the code is one of the four modifiers, the only keys that can be held.
pub fn is_modifier(code: u8) -> bool {
    MODIFIERS.contains(&code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// The shared vectors, which the page's tests and wake/tools/screen-vectors.mjs read too.
    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../screen-vectors.json")).unwrap()
    }

    #[test]
    fn the_table_is_the_shared_vectors_table() {
        let vectors = vectors();
        let table = vectors["inp"]["keys"].as_array().unwrap();
        assert_eq!(table.len(), KEYS.len());
        for (entry, key) in table.iter().zip(KEYS) {
            assert_eq!(entry["name"].as_str(), Some(key.name));
            assert_eq!(entry["code"].as_u64(), Some(u64::from(key.code)), "{}", key.name);
            assert_eq!(entry["scan"].as_u64(), Some(u64::from(key.scan())), "{}", key.name);
            assert_eq!(entry["extended"].as_bool(), Some(key.extended()), "{}", key.name);
        }
    }

    #[test]
    fn the_codes_go_up_and_none_is_there_twice() {
        assert!(KEYS.windows(2).all(|pair| pair[0].code < pair[1].code));
        for key in KEYS {
            assert_eq!(KEYS.iter().filter(|other| other.name == key.name).count(), 1, "{}", key.name);
        }
    }

    #[test]
    fn exactly_32_of_the_256_codes_are_keys() {
        let known: Vec<u8> = (0..=255u8).filter(|&code| by_code(code).is_some()).collect();
        assert_eq!(known, KEYS.map(|key| key.code).to_vec());
    }

    #[test]
    fn no_power_sleep_wake_media_or_browser_key_is_in_the_table() {
        // E0 5E power, E0 5F sleep, E0 63 wake; the media keys; the browser and mail keys.
        let out = [
            0xde, 0xdf, 0xe3, 0xa2, 0xa4, 0x90, 0x99, 0xa0, 0xae, 0xb0, 0xb2, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea,
            0xeb, 0xec, 0xed,
        ];
        for code in out {
            assert_eq!(by_code(code), None, "{code:#04x}");
        }
    }

    #[test]
    fn only_the_four_left_modifiers_can_be_held() {
        let held: Vec<u8> = (0..=255u8).filter(|&code| is_modifier(code)).collect();
        assert_eq!(held, MODIFIERS.to_vec());
        for code in MODIFIERS {
            assert!(by_code(code).is_some(), "{code:#04x} is in the table");
        }
        // The right-hand ones are not in the table at all: Right Ctrl, Right Shift, Right Alt, Right Win.
        for code in [0x9d, 0x36, 0xb8, 0xdc] {
            assert!(!is_modifier(code) && by_code(code).is_none(), "{code:#04x}");
        }
    }

    #[test]
    fn names_find_their_keys_exactly() {
        for key in KEYS {
            assert_eq!(by_name(key.name), Some(key));
        }
        assert_eq!(by_name("KeyA"), None);
        assert_eq!(by_name("escape"), None);
        assert_eq!(by_name("ControlRight"), None);
        assert_eq!(by_name(""), None);
    }

    #[test]
    fn scan_codes_and_the_extended_mark() {
        let home = by_name("Home").unwrap();
        assert_eq!((home.scan(), home.extended()), (0x47, true));
        let escape = by_name("Escape").unwrap();
        assert_eq!((escape.scan(), escape.extended()), (0x01, false));
        let win = by_code(LEFT_WIN).unwrap();
        assert_eq!((win.name, win.scan(), win.extended()), ("MetaLeft", 0x5b, true));
        assert_eq!(by_code(BACKSPACE).map(|key| key.name), Some("Backspace"));
    }
}
