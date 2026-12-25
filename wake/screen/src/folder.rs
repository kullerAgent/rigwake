//! The check of the installed build's three folders: `%ProgramData%\RigWake`, `Screen` in it and
//! `log` in that. The install makes each one closed, its owner and its list set in the same call,
//! and nothing here or anywhere in the helper repairs one. The service and the core open each
//! folder after the folder it sits in, keep the handle open while they use it, and judge what they
//! read from that handle here (the read itself is src/local/folder.rs, installed build only).
//!
//! A folder passes only if it is a folder and no link, its owner is Administrators or the system,
//! and its list is protected (it takes nothing from the folder above) and holds exactly the
//! folder's entries. The list comes as Windows' text form of it, and Windows may write the same
//! list with its entries in another order, an account by its two letters or by its id, and a
//! right by its letters or by its number. So the text is parsed, and its entries are compared as
//! a set of (kind, flags, rights, account), never as a string. A text in a form the parser does
//! not know fails as `unread`, and an entry of any kind but an allow fails as `list`, so no new
//! form can pass by being misread.
//!
//! Design: "Files" and the ladder's rows "Read the bond's secret and play the phone" and "Plant a
//! folder or a link where the core writes", in
//! docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md. Its build step 2 plan
//! gives the lists in exact form (reading 3).

use std::io;
use std::path::{Path, PathBuf};

use crate::log::LogLine;

/// What stands in a folder's place, as read from the handle opened on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    /// A file where the folder should be.
    File,
    /// A link of any kind: anything Windows marks as a reparse point, a junction or a symbolic
    /// link among them. It is opened itself, never what it points at.
    Link,
    /// Nothing there.
    Missing,
    /// Something there that could not be opened, or whose kind could not be read.
    Unread,
}

/// Windows' attribute bits for a folder and for a reparse point.
const ATTRIBUTE_FOLDER: u32 = 0x0000_0010;
const ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

impl Kind {
    /// The kind from the attributes Windows gives for the handle. A reparse point is a link,
    /// whatever else it is.
    pub fn of_attributes(attributes: u32) -> Kind {
        if attributes & ATTRIBUTE_REPARSE_POINT != 0 {
            Kind::Link
        } else if attributes & ATTRIBUTE_FOLDER != 0 {
            Kind::Folder
        } else {
            Kind::File
        }
    }

    /// The kind when the place could not be opened: missing when Windows says nothing is there,
    /// unread on any other error.
    pub fn of_open_error(error: io::ErrorKind) -> Kind {
        if error == io::ErrorKind::NotFound { Kind::Missing } else { Kind::Unread }
    }
}

/// What was read of one folder: its kind, and its owner and list in Windows' text form (None
/// when that read failed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub kind: Kind,
    pub text: Option<String>,
}

/// The one fixed word for a folder, as the log says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    /// Nothing there, or a file in the folder's place.
    Missing,
    Link,
    /// Its owner is neither Administrators nor the system.
    Owner,
    /// Its list is open, not protected, or not exactly the folder's entries.
    List,
    /// It could not be opened or read, or its text is in a form the parser does not know.
    Unread,
}

impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Verdict::Ok => "ok",
            Verdict::Missing => "missing",
            Verdict::Link => "link",
            Verdict::Owner => "owner",
            Verdict::List => "list",
            Verdict::Unread => "unread",
        }
    }

    pub fn passed(self) -> bool {
        self == Verdict::Ok
    }
}

/// The three folders, each in the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    /// `%ProgramData%\RigWake`.
    RigWake,
    /// `RigWake\Screen`, the data folder: the pairing, the bond and the helper's own files.
    Screen,
    /// `Screen\log`: the logs, which anyone on the PC may read.
    Log,
}

impl Which {
    /// The order they are checked in: each after the folder it sits in.
    pub const ALL: [Which; 3] = [Which::RigWake, Which::Screen, Which::Log];

    /// The word for the log's `which`.
    pub fn word(self) -> &'static str {
        match self {
            Which::RigWake => "rigwake",
            Which::Screen => "screen",
            Which::Log => "log",
        }
    }

    /// The folder's path under ProgramData as Windows names it.
    pub fn path(self, program_data: &Path) -> PathBuf {
        let rigwake = program_data.join("RigWake");
        match self {
            Which::RigWake => rigwake,
            Which::Screen => rigwake.join("Screen"),
            Which::Log => rigwake.join("Screen").join("log"),
        }
    }

    /// The entries the folder's list holds, exactly. RigWake and Screen: the system and
    /// Administrators may do anything, in the folder and all it holds. The log folder: those two,
    /// and Users may list it and read what is in it.
    pub fn entries(self) -> &'static [Entry] {
        match self {
            Which::RigWake | Which::Screen => &CLOSED,
            Which::Log => &LOG,
        }
    }
}

/// An account as the list names it. Only the three the lists use are told apart; any other is
/// `Other`, which no list wants. Its id is not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Account {
    System,
    Administrators,
    Users,
    Other,
}

/// One entry of a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// The entry allows: its kind is `A`. Any other kind (a deny, an audit, an object's entry) is not.
    allow: bool,
    /// The entry's flags, as bits (`FLAGS`).
    flags: u16,
    /// The rights, as one number.
    rights: u32,
    account: Account,
    /// No object type is named: both of its two optional fields are empty.
    plain: bool,
}

// The entry flags, by their two letters.
const OI: u16 = 0x001;
const CI: u16 = 0x002;
const FLAGS: &[(&str, u16)] = &[
    ("OI", OI),
    ("CI", CI),
    ("NP", 0x004),
    ("IO", 0x008),
    ("ID", 0x010),
    ("SA", 0x020),
    ("FA", 0x040),
    ("TP", 0x080),
    ("CR", 0x100),
];

/// All rights on a file or a folder (`FA`).
const FILE_ALL: u32 = 0x001F_01FF;
/// A folder listed and read, what it holds read and run, and nothing written: `FR` and `FX`
/// together, as the log folder's list gives Users.
const READ_AND_LIST: u32 = 0x0012_00A9;

/// The rights by their letters, as Windows' text form writes them.
const RIGHTS: &[(&str, u32)] = &[
    ("GA", 0x1000_0000),
    ("GR", 0x8000_0000),
    ("GW", 0x4000_0000),
    ("GX", 0x2000_0000),
    ("RC", 0x0002_0000),
    ("SD", 0x0001_0000),
    ("WD", 0x0004_0000),
    ("WO", 0x0008_0000),
    ("RP", 0x0000_0010),
    ("WP", 0x0000_0020),
    ("CC", 0x0000_0001),
    ("DC", 0x0000_0002),
    ("LC", 0x0000_0004),
    ("SW", 0x0000_0008),
    ("LO", 0x0000_0080),
    ("DT", 0x0000_0040),
    ("CR", 0x0000_0100),
    ("FA", FILE_ALL),
    ("FR", 0x0012_0089),
    ("FW", 0x0012_0116),
    ("FX", 0x0012_00A0),
];

const fn allowed(rights: u32, account: Account) -> Entry {
    Entry { allow: true, flags: OI | CI, rights, account, plain: true }
}

/// `(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)`.
const CLOSED: [Entry; 2] = [allowed(FILE_ALL, Account::System), allowed(FILE_ALL, Account::Administrators)];
/// The same, and `(A;OICI;0x1200a9;;;BU)`.
const LOG: [Entry; 3] =
    [allowed(FILE_ALL, Account::System), allowed(FILE_ALL, Account::Administrators), allowed(READ_AND_LIST, Account::Users)];

/// The folder's word for what was read of it: its kind first, then whether its text can be read,
/// then its owner, then its list.
pub fn judge(which: Which, look: &Look) -> Verdict {
    match look.kind {
        Kind::Folder => {}
        Kind::File | Kind::Missing => return Verdict::Missing,
        Kind::Link => return Verdict::Link,
        Kind::Unread => return Verdict::Unread,
    }
    let Some(read) = look.text.as_deref().and_then(parse) else {
        return Verdict::Unread;
    };
    if !matches!(read.owner, Account::System | Account::Administrators) {
        return Verdict::Owner;
    }
    match read.list {
        Some(List::Entries { protected: true, entries }) if exactly(&entries, which.entries()) => Verdict::Ok,
        _ => Verdict::List,
    }
}

/// The list holds exactly the wanted entries, in any order: as many, each wanted one among them,
/// and each of them wanted. The wanted entries differ from one another, so no entry can stand
/// twice.
fn exactly(entries: &[Entry], wanted: &[Entry]) -> bool {
    entries.len() == wanted.len()
        && wanted.iter().all(|entry| entries.contains(entry))
        && entries.iter().all(|entry| wanted.contains(entry))
}

/// A folder's list as read.
#[derive(Debug, PartialEq, Eq)]
enum List {
    /// No list: Windows lets anyone do anything.
    Open,
    Entries { protected: bool, entries: Vec<Entry> },
}

/// What a folder's text says: its owner, and its list. No list part at all is no list, which is
/// open too.
#[derive(Debug)]
struct Read {
    owner: Account,
    list: Option<List>,
}

/// Parses Windows' text form of an owner and a list: parts `O:`, `G:`, `D:` and `S:`, each once
/// at most, in any order. The owner and the list are read; the group and the audit list are
/// passed over. None when the text is in any form not known here.
fn parse(text: &str) -> Option<Read> {
    if !text.is_ascii() {
        return None;
    }
    let bytes = text.as_bytes();
    let mut owner = None;
    let mut list = None;
    let mut seen = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let part = bytes[at];
        if bytes.get(at + 1) != Some(&b':') || seen.contains(&part) {
            return None;
        }
        seen.push(part);
        at += 2;
        match part {
            b'O' | b'G' => {
                let end = next_part(bytes, at);
                let account = account(&text[at..end])?;
                if part == b'O' {
                    owner = Some(account);
                }
                at = end;
            }
            b'D' | b'S' => {
                let end = bytes[at..].iter().position(|&byte| byte == b'(').map_or_else(|| next_part(bytes, at), |found| at + found);
                let end = end.min(next_part(bytes, at));
                let flags = &text[at..end];
                at = end;
                let mut entries = Vec::new();
                while bytes.get(at) == Some(&b'(') {
                    let close = at + bytes[at..].iter().position(|&byte| byte == b')')?;
                    let inside = &text[at + 1..close];
                    if inside.contains('(') {
                        return None;
                    }
                    if part == b'D' {
                        entries.push(entry(inside)?);
                    }
                    at = close + 1;
                }
                if part == b'D' {
                    list = Some(list_of(flags, entries)?);
                }
            }
            _ => return None,
        }
    }
    Some(Read { owner: owner?, list })
}

/// Where the next part starts at or after `from`: a part's letter and `:`. The end of the text when
/// none does.
fn next_part(bytes: &[u8], from: usize) -> usize {
    (from..bytes.len())
        .find(|&at| matches!(bytes[at], b'O' | b'G' | b'D' | b'S') && bytes.get(at + 1) == Some(&b':'))
        .unwrap_or(bytes.len())
}

/// The list from its flags and entries. `NO_ACCESS_CONTROL` is no list; `P` protects it, and
/// `AI` and `AR` only say how Windows passed it on.
fn list_of(flags: &str, entries: Vec<Entry>) -> Option<List> {
    let mut rest = flags;
    let mut protected = false;
    let mut open = false;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("NO_ACCESS_CONTROL") {
            open = true;
            rest = after;
        } else if let Some(after) = rest.strip_prefix("AI").or_else(|| rest.strip_prefix("AR")) {
            rest = after;
        } else if let Some(after) = rest.strip_prefix('P') {
            protected = true;
            rest = after;
        } else {
            return None;
        }
    }
    if open {
        // Windows writes no entries for no list; a text with both is not one it writes.
        return if entries.is_empty() { Some(List::Open) } else { None };
    }
    Some(List::Entries { protected, entries })
}

/// One entry, from the text between its brackets: six fields split by `;`, its kind, flags,
/// rights, the two object types and the account.
fn entry(text: &str) -> Option<Entry> {
    let fields: Vec<&str> = text.split(';').collect();
    let [kind, flags, rights, object, inherited_object, who] = fields[..] else {
        return None;
    };
    if kind.is_empty() || kind.len() > 2 || !kind.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return None;
    }
    Some(Entry {
        allow: kind == "A",
        flags: flags_of(flags)?,
        rights: rights_of(rights)?,
        account: account(who)?,
        plain: object.is_empty() && inherited_object.is_empty(),
    })
}

/// The entry's flags from their two letters each.
fn flags_of(text: &str) -> Option<u16> {
    letter_pairs(text, FLAGS).map(|bits| bits as u16)
}

/// The rights from a number (`0x` and hex digits, in either case) or from their letters.
fn rights_of(text: &str) -> Option<u32> {
    if let Some(digits) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        if digits.is_empty() || digits.len() > 8 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        return u32::from_str_radix(digits, 16).ok();
    }
    letter_pairs(text, RIGHTS).map(|bits| bits as u32)
}

/// The bits of a run of two-letter names from `names`, each name's bits added. None when a pair
/// is not in `names` or a letter is left over.
fn letter_pairs<T: Copy + Into<u64>>(text: &str, names: &[(&str, T)]) -> Option<u64> {
    if text.len() % 2 != 0 {
        return None;
    }
    let mut bits = 0u64;
    for at in (0..text.len()).step_by(2) {
        let pair = text.get(at..at + 2)?;
        let (_, value) = names.iter().find(|(name, _)| *name == pair)?;
        bits |= (*value).into();
    }
    Some(bits)
}

/// An account from its two letters or its id. The three the lists use are told apart; any other
/// well-made one is `Other`.
fn account(text: &str) -> Option<Account> {
    if text.len() == 2 && text.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Some(match text {
            "SY" => Account::System,
            "BA" => Account::Administrators,
            "BU" => Account::Users,
            _ => Account::Other,
        });
    }
    let numbers = id_numbers(text)?;
    Some(match numbers[..] {
        [5, 18] => Account::System,
        [5, 32, 544] => Account::Administrators,
        [5, 32, 545] => Account::Users,
        _ => Account::Other,
    })
}

/// An id's numbers after `S-1-`: the authority, then one to fifteen more, in decimal. None when it
/// is not well made.
fn id_numbers(text: &str) -> Option<Vec<u64>> {
    let rest = text.strip_prefix("S-1-")?;
    let numbers: Vec<u64> = rest
        .split('-')
        .map(|number| {
            if number.is_empty() || number.len() > 15 || !number.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            number.parse().ok()
        })
        .collect::<Option<_>>()?;
    (2..=16).contains(&numbers.len()).then_some(numbers)
}

/// Opens a folder's place and reads it. The real one is the installed build's
/// (src/local/folder.rs); the tests give made-up answers.
pub trait Reader {
    /// What stays open while the folder is used: the handle the folder was read from.
    type Kept;

    /// Opens `path`, with no link followed, and reads what is there. Something opened comes back
    /// with what keeps it open.
    fn read(&mut self, path: &Path) -> (Look, Option<Self::Kept>);
}

/// What the check found: each folder's word, up to the first that failed, and while all three
/// pass, their kept handles.
pub struct Checked<K> {
    pub said: Vec<(Which, Verdict)>,
    kept: Vec<K>,
}

impl<K> Checked<K> {
    /// All three folders passed.
    pub fn passed(&self) -> bool {
        self.said.len() == Which::ALL.len() && self.said.iter().all(|(_, verdict)| verdict.passed())
    }

    /// The log's `folder` line for each folder judged.
    pub fn lines(&self) -> Vec<LogLine> {
        self.said.iter().map(|&(which, verdict)| line(which, verdict)).collect()
    }

    /// The three kept handles, in the order of `Which::ALL`, when all three passed. Keep them
    /// for as long as the folders are used: while they are open, nobody can delete, rename or
    /// replace a folder.
    pub fn into_kept(self) -> Option<Vec<K>> {
        if self.passed() { Some(self.kept) } else { None }
    }
}

/// Checks the three folders under `program_data` in order, each after the folder it sits in, and
/// stops at the first that fails. A failed check keeps nothing open.
pub fn check<R: Reader>(reader: &mut R, program_data: &Path) -> Checked<R::Kept> {
    let mut said = Vec::new();
    let mut kept = Vec::new();
    if !program_data.is_absolute() {
        said.push((Which::RigWake, Verdict::Unread));
        return Checked { said, kept };
    }
    for which in Which::ALL {
        let (look, handle) = reader.read(&which.path(program_data));
        let verdict = match (judge(which, &look), handle) {
            (Verdict::Ok, Some(handle)) => {
                kept.push(handle);
                Verdict::Ok
            }
            // A folder that passed but is not held open can't be kept as it is.
            (Verdict::Ok, None) => Verdict::Unread,
            (verdict, _) => verdict,
        };
        said.push((which, verdict));
        if !verdict.passed() {
            break;
        }
    }
    Checked { said, kept }
}

/// The log's line for one folder: `folder` with `which`, `ok` and `why`, fixed words only.
pub fn line(which: Which, verdict: Verdict) -> LogLine {
    LogLine {
        event: "folder",
        fields: vec![("which", which.word().into()), ("ok", verdict.passed().into()), ("why", verdict.word().into())],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    /// The plan's lists in exact form, as Windows writes them with the owner and the group.
    const CLOSED_TEXT: &str = "O:BAG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
    const LOG_TEXT: &str = "O:BAG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";

    fn folder(text: &str) -> Look {
        Look { kind: Kind::Folder, text: Some(text.to_string()) }
    }

    fn verdict(which: Which, text: &str) -> Verdict {
        judge(which, &folder(text))
    }

    /// A made-up ProgramData; nothing is made or opened there.
    fn program_data() -> PathBuf {
        PathBuf::from(r"C:\Example\ProgramData")
    }

    /// A handle kept by the made-up reader: it counts itself closed when dropped.
    struct Handle(Rc<RefCell<u32>>);

    impl Drop for Handle {
        fn drop(&mut self) {
            *self.0.borrow_mut() += 1;
        }
    }

    /// A reader with a made-up answer for each path, which notes the paths it was asked and
    /// counts the handles it gave that were closed.
    struct MadeUp {
        answers: HashMap<PathBuf, Look>,
        asked: Vec<PathBuf>,
        closed: Rc<RefCell<u32>>,
        /// Gives no handle even for a folder it found.
        no_handle: bool,
    }

    impl MadeUp {
        fn new(rigwake: Look, screen: Look, log: Look) -> MadeUp {
            let answers = [(Which::RigWake, rigwake), (Which::Screen, screen), (Which::Log, log)]
                .into_iter()
                .map(|(which, look)| (which.path(&program_data()), look))
                .collect();
            MadeUp { answers, asked: Vec::new(), closed: Rc::new(RefCell::new(0)), no_handle: false }
        }

        fn good() -> MadeUp {
            MadeUp::new(folder(CLOSED_TEXT), folder(CLOSED_TEXT), folder(LOG_TEXT))
        }
    }

    impl Reader for MadeUp {
        type Kept = Handle;

        fn read(&mut self, path: &Path) -> (Look, Option<Handle>) {
            self.asked.push(path.to_path_buf());
            let look = self.answers.get(path).cloned().unwrap_or(Look { kind: Kind::Missing, text: None });
            let opened = !self.no_handle && !matches!(look.kind, Kind::Missing | Kind::Unread);
            (look, opened.then(|| Handle(Rc::clone(&self.closed))))
        }
    }

    #[test]
    fn a_folder_with_the_exact_list_and_owner_passes() {
        assert_eq!(verdict(Which::RigWake, CLOSED_TEXT), Verdict::Ok);
        assert_eq!(verdict(Which::Screen, CLOSED_TEXT), Verdict::Ok);
        assert_eq!(verdict(Which::Log, LOG_TEXT), Verdict::Ok);
        // The same lists as Windows may write them: the system as owner, no group, the entries in
        // another order, an account by its id, a right by its number in either case of letters or
        // by other letters, the flags in another order, and the protected list with or without
        // its other flags.
        for text in [
            "O:SYD:PAI(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)",
            "O:S-1-5-32-544D:P(A;CIOI;0x1f01ff;;;S-1-5-18)(A;OICI;0x1F01FF;;;BA)",
            "O:S-1-5-18G:S-1-5-18D:PAIAR(A;OICI;FA;;;S-1-5-32-544)(A;OICI;0x001f01ff;;;SY)",
            "D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)O:BA",
        ] {
            assert_eq!(verdict(Which::Screen, text), Verdict::Ok, "{text}");
            assert_eq!(verdict(Which::RigWake, text), Verdict::Ok, "{text}");
        }
        for text in [
            "O:SYD:PAI(A;OICI;FRFX;;;BU)(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)",
            "O:BAD:PAI(A;OICI;0x1200A9;;;S-1-5-32-545)(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
            "O:BAD:PAI(A;OICI;FXFR;;;BU)(A;OICI;FA;;;SY)(A;OICI;0x1f01ff;;;BA)",
        ] {
            assert_eq!(verdict(Which::Log, text), Verdict::Ok, "{text}");
        }
        // A folder's attributes say folder: the folder bit, with others beside it.
        assert_eq!(Kind::of_attributes(0x10), Kind::Folder);
        assert_eq!(Kind::of_attributes(0x10 | 0x2000 | 0x20), Kind::Folder);
        // The words, exactly as the log says them.
        let words: Vec<&str> = [Verdict::Ok, Verdict::Missing, Verdict::Link, Verdict::Owner, Verdict::List, Verdict::Unread]
            .into_iter()
            .map(Verdict::word)
            .collect();
        assert_eq!(words, ["ok", "missing", "link", "owner", "list", "unread"]);
    }

    #[test]
    fn another_owner_one_more_entry_an_inherited_entry_or_an_open_list_fails() {
        // Another owner: Users, by its letters or its id.
        assert_eq!(verdict(Which::Screen, "O:BUG:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"), Verdict::Owner);
        assert_eq!(verdict(Which::Screen, "O:S-1-5-32-545D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"), Verdict::Owner);
        assert_eq!(verdict(Which::Log, "O:BUD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)"), Verdict::Owner);
        for (text, why) in [
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;BU)", "one more entry"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)", "the log folder's reader entry"),
            ("O:BAD:PAI(A;OICIID;FA;;;SY)(A;OICI;FA;;;BA)", "an inherited entry"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BU)", "an entry for another account"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;S-1-5-32-545)", "another account by its id"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FR;;;BA)", "a narrower right"),
            ("O:BAD:PAI(A;OICI;GA;;;SY)(A;OICI;FA;;;BA)", "a generic right in place of the file's"),
            ("O:BAD:AI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", "no protected flag"),
            ("O:BAD:(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", "no flag at all"),
            ("O:BAD:PAI(D;OICI;FA;;;SY)(A;OICI;FA;;;BA)", "an allow turned into a deny"),
            ("O:BAD:PAI(AU;OICI;FA;;;SY)(A;OICI;FA;;;BA)", "an allow turned into an audit"),
            ("O:BAD:PAI(OA;OICI;FA;00000000-0000-0000-0000-000000000000;;SY)(A;OICI;FA;;;BA)", "an object's entry"),
            ("O:BAD:PAI(A;OICI;FA;00000000-0000-0000-0000-000000000000;;SY)(A;OICI;FA;;;BA)", "an object type named"),
            ("O:BAD:PAI(A;OI;FA;;;SY)(A;OICI;FA;;;BA)", "files only"),
            ("O:BAD:PAI(A;CI;FA;;;SY)(A;OICI;FA;;;BA)", "folders only"),
            ("O:BAD:PAI(A;OICINP;FA;;;SY)(A;OICI;FA;;;BA)", "one level only"),
            ("O:BAD:PAI(A;OICIIO;FA;;;SY)(A;OICI;FA;;;BA)", "for what it holds only"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;SY)", "the same entry twice in place of the other"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;BA)", "an entry twice"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)", "an entry missing"),
            ("O:BAD:PAI", "an empty list"),
            ("O:BAD:NO_ACCESS_CONTROL", "an open list"),
            ("O:BAD:PNO_ACCESS_CONTROL", "an open list, marked protected"),
            ("O:BAG:SY", "no list at all, which Windows reads as open"),
        ] {
            assert_eq!(verdict(Which::Screen, text), Verdict::List, "{why}: {text}");
            assert_eq!(verdict(Which::RigWake, text), Verdict::List, "{why}: {text}");
        }
        // The owner is judged before the list.
        assert_eq!(verdict(Which::Screen, "O:BUD:NO_ACCESS_CONTROL"), Verdict::Owner);
    }

    #[test]
    fn a_link_a_file_or_a_missing_folder_fails() {
        // A reparse point is a link, a folder or not; no folder bit is a file.
        assert_eq!(Kind::of_attributes(0x10 | 0x400), Kind::Link);
        assert_eq!(Kind::of_attributes(0x400), Kind::Link);
        assert_eq!(Kind::of_attributes(0x20), Kind::File);
        assert_eq!(Kind::of_attributes(0x80), Kind::File);
        assert_eq!(Kind::of_open_error(io::ErrorKind::NotFound), Kind::Missing);
        assert_eq!(Kind::of_open_error(io::ErrorKind::PermissionDenied), Kind::Unread);
        // The kind is judged first: the right list on a link, a file or nothing passes nothing.
        for which in Which::ALL {
            let text = if which == Which::Log { LOG_TEXT } else { CLOSED_TEXT };
            let as_kind = |kind| judge(which, &Look { kind, text: Some(text.to_string()) });
            assert_eq!(as_kind(Kind::Link), Verdict::Link);
            assert_eq!(as_kind(Kind::File), Verdict::Missing);
            assert_eq!(as_kind(Kind::Missing), Verdict::Missing);
            assert_eq!(judge(which, &Look { kind: Kind::Missing, text: None }), Verdict::Missing);
        }
        // In the check: the data folder a link, so the log folder in it is never opened.
        let mut reader = MadeUp::new(
            folder(CLOSED_TEXT),
            Look { kind: Kind::Link, text: Some(CLOSED_TEXT.to_string()) },
            folder(LOG_TEXT),
        );
        let checked = check(&mut reader, &program_data());
        assert_eq!(checked.said, [(Which::RigWake, Verdict::Ok), (Which::Screen, Verdict::Link)]);
        assert!(!checked.passed());
        assert_eq!(reader.asked, [Which::RigWake.path(&program_data()), Which::Screen.path(&program_data())]);
        // A missing log folder.
        let mut reader = MadeUp::new(folder(CLOSED_TEXT), folder(CLOSED_TEXT), Look { kind: Kind::Missing, text: None });
        let checked = check(&mut reader, &program_data());
        assert_eq!(checked.said.last(), Some(&(Which::Log, Verdict::Missing)));
        assert!(checked.into_kept().is_none());
    }

    #[test]
    fn the_parent_is_judged_as_the_folder_is() {
        // RigWake holds Screen, and its list is Screen's: a normal program can't make, rename or
        // replace anything in either.
        assert_eq!(Which::RigWake.entries(), Which::Screen.entries());
        assert_eq!(Which::RigWake.path(&program_data()), PathBuf::from(r"C:\Example\ProgramData\RigWake"));
        assert_eq!(Which::Screen.path(&program_data()), PathBuf::from(r"C:\Example\ProgramData\RigWake\Screen"));
        assert_eq!(Which::Log.path(&program_data()), PathBuf::from(r"C:\Example\ProgramData\RigWake\Screen\log"));
        let words: Vec<&str> = Which::ALL.into_iter().map(Which::word).collect();
        assert_eq!(words, ["rigwake", "screen", "log"]);

        // All three as the install made them: each opened after the one it sits in, and each
        // handle kept.
        let mut reader = MadeUp::good();
        let checked = check(&mut reader, &program_data());
        assert!(checked.passed());
        assert_eq!(checked.said, [(Which::RigWake, Verdict::Ok), (Which::Screen, Verdict::Ok), (Which::Log, Verdict::Ok)]);
        let asked: Vec<PathBuf> = Which::ALL.into_iter().map(|which| which.path(&program_data())).collect();
        assert_eq!(reader.asked, asked);
        let kept = checked.into_kept().expect("the three handles");
        assert_eq!(kept.len(), 3);
        assert_eq!(*reader.closed.borrow(), 0);
        drop(kept);
        assert_eq!(*reader.closed.borrow(), 3);

        // The parent with one more entry fails, though the data folder in it is right, and
        // nothing in it is opened.
        let mut reader = MadeUp::new(
            folder("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;BU)"),
            folder(CLOSED_TEXT),
            folder(LOG_TEXT),
        );
        let checked = check(&mut reader, &program_data());
        assert_eq!(checked.said, [(Which::RigWake, Verdict::List)]);
        assert_eq!(reader.asked, [Which::RigWake.path(&program_data())]);
        assert!(checked.into_kept().is_none());
        // Its owner, too.
        let mut reader = MadeUp::new(folder("O:BUD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"), folder(CLOSED_TEXT), folder(LOG_TEXT));
        assert_eq!(check(&mut reader, &program_data()).said, [(Which::RigWake, Verdict::Owner)]);

        // The log folder's parent is the data folder: a data folder with the log's list fails.
        let mut reader = MadeUp::new(folder(CLOSED_TEXT), folder(LOG_TEXT), folder(LOG_TEXT));
        let checked = check(&mut reader, &program_data());
        assert_eq!(checked.said, [(Which::RigWake, Verdict::Ok), (Which::Screen, Verdict::List)]);
        // A failed folder's handle is closed at once, and what the check had kept goes with it.
        assert_eq!(*reader.closed.borrow(), 1);
        drop(checked);
        assert_eq!(*reader.closed.borrow(), 2);

        // The lines say each folder judged, in fixed words.
        let mut reader = MadeUp::new(folder(CLOSED_TEXT), folder(CLOSED_TEXT), folder(CLOSED_TEXT));
        let checked = check(&mut reader, &program_data());
        let lines: Vec<String> = checked.lines().iter().map(|line| format!("{} {:?}", line.event, line.fields)).collect();
        assert_eq!(
            lines,
            [
                r#"folder [("which", String("rigwake")), ("ok", Bool(true)), ("why", String("ok"))]"#,
                r#"folder [("which", String("screen")), ("ok", Bool(true)), ("why", String("ok"))]"#,
                r#"folder [("which", String("log")), ("ok", Bool(false)), ("why", String("list"))]"#,
            ]
        );
    }

    #[test]
    fn users_may_read_the_log_folder_and_write_nothing() {
        // What Users get in the log folder: list it, read what it holds and its settings. No
        // right to write, add, delete, change the list or the owner, or a generic right.
        let users: Vec<&Entry> = Which::Log.entries().iter().filter(|entry| entry.account == Account::Users).collect();
        assert_eq!(users.len(), 1);
        let writes = 0x0000_0002 | 0x0000_0004 | 0x0000_0010 | 0x0000_0040 | 0x0000_0100 | 0x0001_0000 | 0x0004_0000 | 0x0008_0000;
        assert_eq!(users[0].rights & writes, 0);
        assert_eq!(users[0].rights & 0xF000_0000, 0);
        assert_eq!(users[0].rights, 0x0012_00A9);
        // No other folder gives Users anything.
        for which in [Which::RigWake, Which::Screen] {
            assert!(which.entries().iter().all(|entry| entry.account != Account::Users));
            assert_eq!(verdict(which, LOG_TEXT), Verdict::List);
        }
        // Users given more in the log folder: the folder fails.
        for (text, why) in [
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;BU)", "all rights"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFW;;;BU)", "read and write"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200ab;;;BU)", "a file added"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1201a9;;;BU)", "the settings written"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)(A;OICI;0x1200a9;;;WD)", "everyone too"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", "Users not at all"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;GR;;;BU)", "a generic right"),
        ] {
            assert_eq!(verdict(Which::Log, text), Verdict::List, "{why}: {text}");
        }
    }

    #[test]
    fn an_answer_that_cant_be_read_fails() {
        assert_eq!(judge(Which::Screen, &Look { kind: Kind::Unread, text: Some(CLOSED_TEXT.to_string()) }), Verdict::Unread);
        assert_eq!(judge(Which::Screen, &Look { kind: Kind::Folder, text: None }), Verdict::Unread);
        for (text, why) in [
            ("", "nothing"),
            ("garbage", "no part"),
            ("O:BAD:PAI(A;OICI;FA;;;SY", "an entry not closed"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA", "the last entry not closed"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)x(A;OICI;FA;;;BA)", "text between entries"),
            ("O:BAD:PAI((A;OICI;FA;;;SY))(A;OICI;FA;;;BA)", "an entry in an entry"),
            ("O:BAD:PAI(A;OICI;ZZ;;;SY)(A;OICI;FA;;;BA)", "a right of unknown letters"),
            ("O:BAD:PAI(A;OICI;F;;;SY)(A;OICI;FA;;;BA)", "half a right"),
            ("O:BAD:PAI(A;OICI;0x;;;SY)(A;OICI;FA;;;BA)", "a number with no digits"),
            ("O:BAD:PAI(A;OICI;0x1g;;;SY)(A;OICI;FA;;;BA)", "a number with a letter that is no digit"),
            ("O:BAD:PAI(A;OICI;0x1001f01ff;;;SY)(A;OICI;FA;;;BA)", "a number too long"),
            ("O:BAD:PAI(A;OIXX;FA;;;SY)(A;OICI;FA;;;BA)", "a flag of unknown letters"),
            ("O:BAD:PAI(A;OICI;FA;;SY)(A;OICI;FA;;;BA)", "an entry of five fields"),
            ("O:BAD:PAI(A;OICI;FA;;;SY;x)(A;OICI;FA;;;BA)", "an entry of seven fields"),
            ("O:BAD:PAI(;OICI;FA;;;SY)(A;OICI;FA;;;BA)", "an entry of no kind"),
            ("O:BAD:PAI(A;OICI;FA;;;)(A;OICI;FA;;;BA)", "an entry for nobody"),
            ("O:BAD:PAI(A;OICI;FA;;;S-1-5-x)(A;OICI;FA;;;BA)", "an account id not well made"),
            ("O:BAD:PAI(A;OICI;FA;;;sy)(A;OICI;FA;;;BA)", "an account's letters not as Windows writes them"),
            ("O:BAD:QQ(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", "a list flag of unknown letters"),
            ("O:BAO:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", "two owners"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)D:PAI(A;OICI;FA;;;BA)", "two lists"),
            ("O:D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", "an owner that is empty"),
            ("D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", "no owner"),
            ("O:S-1-5-x-544D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", "an owner's id not well made"),
            ("X:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", "a part of an unknown letter"),
            ("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)\u{e9}", "a letter outside ASCII"),
        ] {
            assert_eq!(verdict(Which::Screen, text), Verdict::Unread, "{why}: {text}");
        }

        // A reader that found a folder but kept no handle: the folder can't be held, so it fails.
        let mut reader = MadeUp::good();
        reader.no_handle = true;
        assert_eq!(check(&mut reader, &program_data()).said, [(Which::RigWake, Verdict::Unread)]);
        // A ProgramData that is not a full path: nothing is asked.
        let mut reader = MadeUp::good();
        assert_eq!(check(&mut reader, Path::new(r"Example\ProgramData")).said, [(Which::RigWake, Verdict::Unread)]);
        assert!(reader.asked.is_empty());
    }
}
