//! The log: one JSON object per line in `screen.log`, kept under 1 MB, and in the
//! development build on standard output too. A thread of its own, "log", does the writing,
//! so a slow disk never holds up the session. Every text that goes in is scrubbed of
//! anything shaped like an address first.

use std::cell::Cell;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::json;
use crate::mode::Mode;

/// The most `screen.log` holds. A line that would take it past this first cuts the file to
/// its newest half.
pub const LOG_MOST: u64 = 1_000_000;

/// The helper's log. The installed build keeps it in the log folder, `Screen\log`, which only the
/// system writes and anyone on the PC may read; the development build in its own folder.
pub const SCREEN_LOG: &str = "screen.log";
/// The service's log, beside the helper's in the log folder.
pub const SERVICE_LOG: &str = "service.log";

/// One thing worth logging: what happened, and a few fields about it. Never content: no
/// keys, message bodies, descriptions or addresses.
#[derive(Debug, Clone, PartialEq)]
pub struct LogLine {
    pub event: &'static str,
    pub fields: Vec<(&'static str, Value)>,
}

/// `narrow`: how the first act of the service and of the core went, libraries from System32 only and
/// the extension points off. It is done before the mode's log opens, so it is that log's first line:
/// the mode's word, and Windows' number when a call failed, 0 when none did.
pub fn narrow_line(mode: Mode, narrowed: Result<(), u32>) -> LogLine {
    let word = mode.word().trim_start_matches('-');
    LogLine { event: "narrow", fields: vec![("mode", word.into()), ("ok", narrowed.is_ok().into()), ("err", narrowed.err().unwrap_or(0).into())] }
}

/// The way into the log thread. Clones share the thread; it ends once every clone is gone.
#[derive(Clone)]
pub struct Log {
    lines: Sender<Said>,
}

/// One line on its way to the log thread.
struct Said {
    text: String,
    /// It counts against the desktop's allowance (`DeskLines`).
    desk: bool,
}

/// The allowance of the desktop's own lines. A permission prompt writes about a dozen of them, there
/// and back. This many may come at once, and one more each `DESK_EVERY`; once none is left, none is
/// written until `DESK_AGAIN` are free. So a desktop that changes back and forth all day writes about
/// 1 MB, and the log keeps what came before it for longer.
pub const DESK_BURST: u32 = 300;
/// How long until one more desktop line is free.
pub const DESK_EVERY: Duration = Duration::from_secs(10);
/// How many must be free before lines are written again after some were left out.
pub const DESK_AGAIN: u32 = 30;

/// What becomes of one desktop line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Takes {
    /// It is written.
    Line,
    /// It is left out, the first one: one line says so.
    Held,
    /// It is left out.
    Nothing,
    /// It is written, after a line that says how many were left out.
    Again(u64),
}

/// The desktop's lines counted against their allowance. Pure: the time is handed in.
struct DeskLines {
    free: u32,
    /// When the last free line was added.
    added: Instant,
    left_out: u64,
}

impl DeskLines {
    fn new(now: Instant) -> DeskLines {
        DeskLines { free: DESK_BURST, added: now, left_out: 0 }
    }

    /// One line wants to be written at `now`.
    fn take(&mut self, now: Instant) -> Takes {
        while self.free < DESK_BURST && now.saturating_duration_since(self.added) >= DESK_EVERY {
            self.free += 1;
            self.added += DESK_EVERY;
        }
        if self.free == DESK_BURST {
            self.added = now;
        }
        let needed = if self.left_out == 0 { 1 } else { DESK_AGAIN };
        if self.free < needed {
            self.left_out += 1;
            return if self.left_out == 1 { Takes::Held } else { Takes::Nothing };
        }
        self.free -= 1;
        match std::mem::take(&mut self.left_out) {
            0 => Takes::Line,
            left_out => Takes::Again(left_out),
        }
    }
}

/// A line that tells a change of desktop: what the watcher saw, the threads' moves, the capture opened
/// there, the second read of the lock and the stop key's sets. A press of the stop key always goes in.
fn of_the_desk(line: &LogLine) -> bool {
    match line.event {
        "desktop" | "desk_change" | "desk_move" | "capture" | "lock_again" => true,
        "hotkey" => !line.fields.iter().any(|(name, value)| *name == "what" && value == "pressed"),
        _ => false,
    }
}

/// The desktop's lines are left out from here on.
fn held_line() -> LogLine {
    LogLine { event: "desk_lines", fields: vec![("what", "held".into())] }
}

/// The desktop's lines are written again, after `left_out` that were not.
fn again_line(left_out: u64) -> LogLine {
    LogLine { event: "desk_lines", fields: vec![("what", "again".into()), ("left_out", left_out.into())] }
}

impl Log {
    /// Opens `file` to add to it (made if it isn't there) and starts the thread "log",
    /// which writes each line to it and, with `stdout`, to standard output as well. A
    /// folder that isn't there is an error here, before any thread starts.
    pub fn start(file: PathBuf, stdout: bool) -> io::Result<(Log, JoinHandle<()>)> {
        let writer = open(&file)?;
        let (lines, inbox) = mpsc::channel();
        let handle = thread::Builder::new().name("log".into()).spawn(move || write_lines(&file, writer, stdout, inbox))?;
        Ok((Log { lines }, handle))
    }

    /// Writes one line: the time ("at", whole seconds since 1970, UTC), the event, then the
    /// fields in their order, every text in them scrubbed. A log that has ended takes it
    /// and does nothing. The desktop's lines have an allowance (`DeskLines`).
    pub fn line(&self, line: &LogLine) {
        let _ = self.lines.send(Said { text: text(line, unix_now()), desk: of_the_desk(line) });
    }
}

/// The line's JSON text, at the time given.
fn text(line: &LogLine, at: u64) -> String {
    let mut fields = Vec::with_capacity(line.fields.len() + 2);
    fields.push(("at", Value::from(at)));
    fields.push(("event", Value::from(line.event)));
    fields.extend(line.fields.iter().map(|(name, value)| (*name, scrubbed(value))));
    json::object(&fields)
}

/// The value with every text in it scrubbed, at any depth.
fn scrubbed(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(scrub(text)),
        Value::Array(items) => Value::Array(items.iter().map(scrubbed).collect()),
        Value::Object(fields) => Value::Object(fields.iter().map(|(name, value)| (name.clone(), scrubbed(value))).collect()),
        other => other.clone(),
    }
}

/// Seconds since 1970, UTC. A clock set before 1970 reads as 0.
fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// Opens the log file to add to its end, making it if it isn't there.
fn open(file: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(file)
}

/// The log thread: each line to standard output (with `stdout`) and to the file, cutting
/// the file first when the line would take it past `LOG_MOST`. A write that fails is
/// skipped; the log goes on.
fn write_lines(path: &Path, file: File, stdout: bool, inbox: Receiver<Said>) {
    let mut file = Some(file);
    let mut desk_lines = DeskLines::new(Instant::now());
    let allowed = inbox.into_iter().flat_map(move |said| {
        let own = |line: LogLine| Some(text(&line, unix_now()));
        let (before, line) = match said.desk.then(|| desk_lines.take(Instant::now())) {
            None | Some(Takes::Line) => (None, Some(said.text)),
            Some(Takes::Held) => (own(held_line()), None),
            Some(Takes::Nothing) => (None, None),
            Some(Takes::Again(left_out)) => (own(again_line(left_out)), Some(said.text)),
        };
        before.into_iter().chain(line)
    });
    for text in allowed {
        let mut line = text.into_bytes();
        line.push(b'\n');
        if stdout {
            // The lock keeps the line whole beside other threads' output.
            let mut out = io::stdout().lock();
            let _ = out.write_all(&line);
            let _ = out.flush();
        }
        let size = file.as_ref().and_then(|writer| writer.metadata().ok()).map_or(0, |about| about.len());
        if file.is_none() || size + line.len() as u64 > LOG_MOST {
            // Closed while it is cut, then opened again at its new end.
            drop(file.take());
            let _ = cut(path, LOG_MOST / 2);
            file = open(path).ok();
        }
        if let Some(writer) = file.as_mut() {
            // One write a line, so a panic's line (written straight to the file) can't land
            // in the middle of it.
            let _ = writer.write_all(&line);
        }
    }
}

/// Cuts `file` to at most its newest `keep` bytes, starting at the start of a line. A file
/// of `keep` bytes or fewer is left as it is.
pub fn cut(file: &Path, keep: u64) -> io::Result<()> {
    let bytes = fs::read(file)?;
    let Ok(keep) = usize::try_from(keep) else {
        return Ok(());
    };
    if bytes.len() <= keep {
        return Ok(());
    }
    let from = bytes.len() - keep;
    let start = if bytes[from - 1] == b'\n' {
        from
    } else {
        // Inside a line: keep from the next one. None in reach: keep nothing.
        bytes[from..].iter().position(|&byte| byte == b'\n').map_or(bytes.len(), |at| from + at + 1)
    };
    fs::write(file, &bytes[start..])
}

/// The exit code of a core that a panic ended (full access, build step 2, reading 14). It is the
/// code Rust gives a program whose main thread panicked, so the service reads both alike: a fall.
pub const PANIC_CODE: i32 = 101;

/// Set once, in the core's mode: a panic ends the program.
static PANIC_ENDS: AtomicBool = AtomicBool::new(false);
/// The log file the panic lines go to, straight, as the hook was given it.
static PANIC_FILE: OnceLock<PathBuf> = OnceLock::new();

thread_local! {
    /// How deep this thread is inside a place that catches a panic to undo what it holds first
    /// (`catching`).
    static CATCHING: Cell<u32> = const { Cell::new(0) };
}

/// For the installed build, which has no console: a panic's text goes straight into the
/// log file, as a line of its own, scrubbed. The panic is then handled as before. With `ends`
/// (the core's mode), the program then ends with `PANIC_CODE`, at once when no place catches the
/// panic, and after that place's own work when one does (`catching`, `caught`).
pub fn install_panic_hook(file: PathBuf, ends: bool) {
    let _ = PANIC_FILE.set(file.clone());
    PANIC_ENDS.store(ends, Ordering::SeqCst);
    let before = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let thread = thread::current().name().unwrap_or("unnamed").to_string();
        let place = info.location().map(|at| (at.file(), at.line()));
        let payload = info.payload();
        let message = payload.downcast_ref::<&str>().copied().or_else(|| payload.downcast_ref::<String>().map(String::as_str));
        write_now(&file, &panic_line(&thread, place, FREE_TEXT.then(|| message).flatten()));
        before(info);
        if hook_ends(PANIC_ENDS.load(Ordering::SeqCst), CATCHING.with(Cell::get)) {
            std::process::exit(PANIC_CODE);
        }
    }));
}

/// Whether a line may hold free text: a panic's own message, a library's words. Never in the
/// installed build, whose log every account on the PC may read (step 2's security review, finding
/// 5); there a line holds fixed words and numbers only. The development build's log is the user's.
pub const FREE_TEXT: bool = cfg!(not(feature = "inject"));

/// The line a panic writes: the thread's name, the source file's name without its folders and the
/// line, and `said`, the panic's own message, only where free text may go (`FREE_TEXT`), scrubbed
/// as every line is. Never a path: a library's file is under the build account's own folder.
fn panic_line(thread: &str, place: Option<(&str, u32)>, said: Option<&str>) -> LogLine {
    let mut fields = vec![("thread", Value::from(plain_word(thread)))];
    match place {
        Some((file, line)) => {
            let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
            fields.push(("file", plain_word(name).into()));
            fields.push(("line", line.into()));
        }
        None => fields.push(("file", "unknown".into())),
    }
    if let Some(said) = said {
        fields.push(("text", said.to_string().into()));
    }
    LogLine { event: "panic", fields }
}

/// `text` when it is one plain word of the program's own (a thread's or a source file's name:
/// letters, digits, `-`, `_` and `.`, at most 64), else "other".
fn plain_word(text: &str) -> String {
    let plain = !text.is_empty() && text.len() <= 64 && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte));
    if plain { text.to_string() } else { "other".to_string() }
}

/// The line a place that caught a panic writes when the panic then ends the program: the place's
/// fixed word.
fn caught_line(place: &'static str) -> LogLine {
    LogLine { event: "panic_end", fields: vec![("place", place.into()), ("code", PANIC_CODE.into())] }
}

/// Whether the hook ends the program at once: in the core's mode, when no place on this thread
/// catches the panic.
fn hook_ends(ends: bool, catching: u32) -> bool {
    ends && catching == 0
}

/// One line straight into the file, in one write, past the log thread.
fn write_now(file: &Path, line: &LogLine) {
    let mut bytes = text(line, unix_now()).into_bytes();
    bytes.push(b'\n');
    if let Ok(mut out) = open(file) {
        let _ = out.write_all(&bytes);
    }
}

/// Runs `work` in a place that catches a panic to undo what it holds first: the input thread's
/// release of every key, the link's and the video's ends. In the core's mode the hook writes its
/// line and leaves the end to the place, which calls `caught` once its own work is done.
pub fn catching<R>(work: impl FnOnce() -> R) -> thread::Result<R> {
    CATCHING.with(|depth| depth.set(depth.get() + 1));
    let result = panic::catch_unwind(AssertUnwindSafe(work));
    CATCHING.with(|depth| depth.set(depth.get().saturating_sub(1)));
    result
}

/// A place caught a panic and has done its own work: in the core's mode it writes its line and the
/// program ends with `PANIC_CODE`. In every other mode nothing happens, and the place goes on as
/// before.
pub fn caught(place: &'static str) {
    if !PANIC_ENDS.load(Ordering::SeqCst) {
        return;
    }
    if let Some(file) = PANIC_FILE.get() {
        write_now(file, &caught_line(place));
    }
    std::process::exit(PANIC_CODE);
}

/// What stands in for an address in a scrubbed text.
const ADDRESS: &str = "<address>";

/// Windows' number in an error of the standard library's, for a line that holds no text: 0 when
/// the error came from no call of Windows'.
pub fn os_number(error: &io::Error) -> u32 {
    error.raw_os_error().and_then(|number| u32::try_from(number).ok()).unwrap_or(0)
}

/// The standard library's fixed word for the kind of `error`, as `PermissionDenied`.
fn kind_word(error: &io::Error) -> String {
    format!("{:?}", error.kind())
}

/// An error of the standard library's for a line (step 2's security review, finding 5): its kind's
/// fixed word and Windows' number (`os_number`), never its text, which can hold a path.
pub fn io_fields(error: &io::Error) -> [(&'static str, Value); 2] {
    [("kind", kind_word(error).into()), ("err", os_number(error).into())]
}

/// `text` with everything shaped like an IPv4 or IPv6 address replaced by "<address>". It
/// errs on the side of hiding: a version with four numbers is hidden too. What follows an
/// address, such as a port, stays.
pub fn scrub(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    // Addresses are ASCII, so every cut below falls between characters.
    let mut copied = 0;
    let mut at = 0;
    while at < bytes.len() {
        match address_at(bytes, at) {
            Some(end) => {
                out.push_str(&text[copied..at]);
                out.push_str(ADDRESS);
                copied = end;
                at = end;
            }
            None => at += 1,
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// The end of the address that starts at `at`, IPv6 or IPv4, if one does.
fn address_at(bytes: &[u8], at: usize) -> Option<usize> {
    let ipv6 = if ipv6_may_start(bytes, at) { ipv6_at(bytes, at) } else { None };
    ipv6.or_else(|| if ipv4_may_start(bytes, at) { ipv4_at(bytes, at) } else { None })
}

/// An IPv4 address may start at `at`: a digit, not right after another digit or after a
/// dot that follows a digit (so "1.2.3.4.5" isn't read from its second number).
fn ipv4_may_start(bytes: &[u8], at: usize) -> bool {
    let before = |back: usize| at.checked_sub(back).map(|index| bytes[index]);
    bytes[at].is_ascii_digit()
        && !before(1).is_some_and(|byte| byte.is_ascii_digit())
        && !(before(1) == Some(b'.') && before(2).is_some_and(|byte| byte.is_ascii_digit()))
}

/// An IPv6 address may start at `at`: a hex digit or ':', not right after a letter, a
/// digit, '_', ':' or '.', so a word like "str0m::rtc" isn't read as one.
fn ipv6_may_start(bytes: &[u8], at: usize) -> bool {
    let first = bytes[at];
    (first.is_ascii_hexdigit() || first == b':')
        && !at.checked_sub(1).map(|index| bytes[index]).is_some_and(|byte| byte.is_ascii_alphanumeric() || b"_:.".contains(&byte))
}

/// The end of the IPv4 address at `at`, if there is one: four numbers of one to three
/// digits, split by dots, with no digit or ".digit" right after.
fn ipv4_at(bytes: &[u8], at: usize) -> Option<usize> {
    let end = dotted_quad(bytes, at)?;
    let digit = |index: usize| bytes.get(index).is_some_and(|byte| byte.is_ascii_digit());
    if digit(end) || (bytes.get(end) == Some(&b'.') && digit(end + 1)) {
        return None;
    }
    Some(end)
}

/// The end of four numbers of one to three digits split by dots, starting at `at`.
fn dotted_quad(bytes: &[u8], at: usize) -> Option<usize> {
    let mut index = at;
    for part in 0..4 {
        if part > 0 {
            if bytes.get(index) != Some(&b'.') {
                return None;
            }
            index += 1;
        }
        let digits = bytes[index.min(bytes.len())..].iter().take(4).take_while(|byte| byte.is_ascii_digit()).count();
        if !(1..=3).contains(&digits) {
            return None;
        }
        index += digits;
    }
    Some(index)
}

/// The end of the IPv6 address at `at`, if there is one: groups of one to four hex digits
/// split by ':', with one "::" at most; eight groups without it, one to seven with it; the
/// last two groups may be written as an IPv4 address; a zone ("%12") may follow. Right after
/// it there must be no letter, digit or '_', and no ':' or '.' that goes on with more.
fn ipv6_at(bytes: &[u8], at: usize) -> Option<usize> {
    let hex = |index: usize| bytes.get(index).is_some_and(|byte| byte.is_ascii_hexdigit());
    let double = |index: usize| bytes.get(index) == Some(&b':') && bytes.get(index + 1) == Some(&b':');
    let mut index = at;
    let mut groups = 0;
    let mut shortened = false;
    if double(index) {
        shortened = true;
        index += 2;
    } else if bytes[index] == b':' {
        return None;
    }
    loop {
        let digits = bytes[index.min(bytes.len())..].iter().take(5).take_while(|byte| byte.is_ascii_hexdigit()).count();
        if digits == 0 || digits > 4 {
            break;
        }
        if bytes.get(index + digits) == Some(&b'.') {
            // An IPv4 address as the last two groups, or the address ends before this.
            if let Some(end) = dotted_quad(bytes, index) {
                groups += 2;
                index = end;
            }
            break;
        }
        groups += 1;
        index += digits;
        if double(index) && !shortened {
            shortened = true;
            index += 2;
        } else if bytes.get(index) == Some(&b':') && hex(index + 1) {
            index += 1;
        } else {
            break;
        }
    }
    let whole = if shortened { (1..=7).contains(&groups) } else { groups == 8 };
    if !whole {
        return None;
    }
    if bytes.get(index) == Some(&b'%') {
        let zone = bytes[index + 1..].iter().take_while(|byte| byte.is_ascii_alphanumeric()).count();
        if zone > 0 {
            index += 1 + zone;
        }
    }
    let goes_on = match bytes.get(index) {
        None => false,
        Some(&byte) if byte.is_ascii_alphanumeric() || byte == b'_' => true,
        Some(b':') => hex(index + 1),
        Some(b'.') => bytes.get(index + 1).is_some_and(|byte| byte.is_ascii_digit()),
        Some(_) => false,
    };
    (!goes_on).then_some(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// A folder of the test's own under the temp folder, removed when the test ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let path = std::env::temp_dir().join(format!("rigwake-screen-test-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("a temp folder");
            Folder(path)
        }

        fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn unix_now() -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).expect("after 1970").as_secs()
    }

    #[test]
    fn lines_are_json_with_the_time() {
        // "at" first, then the event, then the fields in their order.
        let line = LogLine { event: "offer", fields: vec![("session", 3.into()), ("bytes", 1234.into())] };
        assert_eq!(text(&line, 1_796_774_400), r#"{"at":1796774400,"event":"offer","session":3,"bytes":1234}"#);
        assert_eq!(text(&LogLine { event: "quit", fields: vec![] }, 0), r#"{"at":0,"event":"quit"}"#);
        // Every text in a line is scrubbed, in lists and objects too.
        let line = LogLine {
            event: "closed",
            fields: vec![
                ("reason", "failed: no route to 192.0.2.7:5000".into()),
                ("tried", json!(["198.51.100.20", { "from": "[2001:db8::1]:9" }, 4])),
            ],
        };
        assert_eq!(
            text(&line, 7),
            r#"{"at":7,"event":"closed","reason":"failed: no route to <address>:5000","tried":["<address>",{"from":"[<address>]:9"},4]}"#
        );

        // Through the thread into the file: one JSON object a line, with the time it was said.
        let folder = Folder::new("log-lines");
        let file = folder.file("screen.log");
        let before = unix_now();
        let (log, thread) = Log::start(file.clone(), false).expect("the log starts");
        log.line(&LogLine { event: "start", fields: vec![("session", 1.into())] });
        let other = log.clone();
        other.line(&LogLine { event: "connected", fields: vec![] });
        drop(log);
        drop(other);
        thread.join().expect("the log thread ends once every sender is gone");
        // A second run adds to the same file.
        let (log, thread) = Log::start(file.clone(), false).expect("the log starts again");
        log.line(&LogLine { event: "quit", fields: vec![] });
        drop(log);
        thread.join().expect("the second log thread ends");
        let after = unix_now();

        let written = fs::read_to_string(&file).expect("the log file");
        assert!(written.ends_with('\n'), "{written}");
        let lines: Vec<&str> = written.lines().collect();
        assert_eq!(lines.len(), 3, "{written}");
        for (line, event) in lines.iter().zip(["start", "connected", "quit"]) {
            assert!(line.starts_with(r#"{"at":"#), "{line}");
            let value: Value = serde_json::from_str(line).expect("each line is JSON");
            let at = value["at"].as_u64().expect("whole seconds");
            assert!((before..=after).contains(&at), "{at} is not in {before}..={after}");
            assert_eq!(value["event"], event);
        }
        assert!(lines[0].ends_with(r#","event":"start","session":1}"#), "{}", lines[0]);

        // A folder that isn't there is an error at the start, not a silent thread.
        assert!(Log::start(folder.file("missing").join("screen.log"), false).is_err());
    }

    #[test]
    fn the_file_is_cut_to_its_newest_half_past_1_mb() {
        let folder = Folder::new("log-cut");

        // `cut` by itself: at most the newest `keep` bytes, from the start of a line.
        let file = folder.file("small.log");
        let lines: Vec<String> = (0..100).map(|n| format!("line {n:03}\n")).collect(); // 9 bytes each
        let whole = lines.concat();
        fs::write(&file, &whole).expect("written");
        cut(&file, 900).expect("cut");
        assert_eq!(fs::read_to_string(&file).expect("read"), whole, "a file within `keep` stays as it is");
        // The newest 100 bytes start inside line 88, so the cut moves on to line 89.
        cut(&file, 100).expect("cut");
        assert_eq!(fs::read_to_string(&file).expect("read"), lines[89..].concat());
        // The newest 99 bytes start exactly at line 89.
        fs::write(&file, &whole).expect("written");
        cut(&file, 99).expect("cut");
        assert_eq!(fs::read_to_string(&file).expect("read"), lines[89..].concat());
        // Nothing but part of one line in reach: nothing is kept.
        fs::write(&file, "a long line without its end").expect("written");
        cut(&file, 5).expect("cut");
        assert_eq!(fs::read(&file).expect("read").len(), 0);
        assert!(cut(&folder.file("missing.log"), 5).is_err());

        // The log thread: a file just under the limit, then one more line passes it.
        let file = folder.file("screen.log");
        let filler = |n: usize| format!("filler {n:06} {}\n", "x".repeat(83)); // 98 bytes each
        let count = (LOG_MOST as usize - 20) / 98 + 1;
        let full: String = (0..count).map(filler).collect();
        assert!(full.len() as u64 > LOG_MOST - 20 && full.len() as u64 <= LOG_MOST);
        fs::write(&file, &full).expect("written");
        let (log, thread) = Log::start(file.clone(), false).expect("the log starts");
        log.line(&LogLine { event: "newest", fields: vec![("more", "x".repeat(20).into())] });
        drop(log);
        thread.join().expect("the log thread ends");

        let kept = fs::read_to_string(&file).expect("the log file");
        let lines: Vec<&str> = kept.lines().collect();
        let last = lines.last().expect("a line");
        let value: Value = serde_json::from_str(last).expect("the newest line is JSON");
        assert_eq!(value["event"], "newest");
        assert!(kept.len() as u64 <= LOG_MOST / 2 + last.len() as u64 + 1, "{} bytes kept", kept.len());
        assert!(kept.len() as u64 >= LOG_MOST / 2 - 98, "{} bytes kept", kept.len());
        // What is left of the old file is whole lines, the newest ones, in order.
        let old = &lines[..lines.len() - 1];
        for (at, line) in old.iter().enumerate() {
            assert_eq!(format!("{line}\n"), filler(count - old.len() + at));
        }
    }

    /// A desktop that changes back and forth without end may not write without end: its lines have an
    /// allowance, and two lines of fixed words and a number say when some were left out.
    #[test]
    fn the_desktops_lines_have_an_allowance_and_the_rest_are_counted() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        assert_eq!((DESK_BURST, DESK_EVERY, DESK_AGAIN), (300, Duration::from_secs(10), 30));
        let mut lines = DeskLines::new(at(0));
        for n in 0..DESK_BURST {
            assert_eq!(lines.take(at(0)), Takes::Line, "{n}");
        }
        assert_eq!(lines.take(at(1)), Takes::Held);
        for _ in 0..99 {
            assert_eq!(lines.take(at(2)), Takes::Nothing);
        }
        // It stays so until a good part is free again: 30 lines, one each 10 s.
        assert_eq!(lines.take(at(299)), Takes::Nothing);
        assert_eq!(lines.take(at(300)), Takes::Again(101));
        for _ in 0..29 {
            assert_eq!(lines.take(at(300)), Takes::Line);
        }
        assert_eq!(lines.take(at(300)), Takes::Held);
        // After a quiet time the whole allowance is back, and no more than it.
        assert_eq!(lines.take(at(100_000)), Takes::Again(1));
        for _ in 1..DESK_BURST {
            assert_eq!(lines.take(at(100_000)), Takes::Line);
        }
        assert_eq!(lines.take(at(100_000)), Takes::Held);
        // A day of changes without end: at most the first 300, one each 10 s and the two lines of each
        // wait.
        let mut lines = DeskLines::new(at(0));
        let written = (0..86_400u64).filter(|&second| lines.take(at(second)) != Takes::Nothing).count();
        assert!(written < 10_000, "{written}");

        // Which lines count: the desktop's, the moves' and the stop key's sets. Never a press.
        let said = |event: &'static str, what: Option<&'static str>| LogLine { event, fields: what.map(|what| ("what", what.into())).into_iter().collect() };
        for event in ["desktop", "desk_change", "desk_move", "capture", "lock_again"] {
            assert!(of_the_desk(&said(event, None)), "{event}");
        }
        assert!(of_the_desk(&said("hotkey", Some("registered"))) && of_the_desk(&said("hotkey", Some("made_room"))));
        assert!(!of_the_desk(&said("hotkey", Some("pressed"))));
        for event in ["ctl_ended", "ctl_granted", "stop_first", "panic", "started", "signed_in"] {
            assert!(!of_the_desk(&said(event, Some("registered"))), "{event}");
        }

        // Through the thread: 400 changes and one press.
        let folder = Folder::new("log-desk");
        let file = folder.file("screen.log");
        let (log, thread) = Log::start(file.clone(), false).expect("the log starts");
        for _ in 0..400 {
            log.line(&said("desktop", None));
        }
        log.line(&said("hotkey", Some("pressed")));
        drop(log);
        thread.join().expect("the log thread ends");
        let written = fs::read_to_string(&file).expect("the log file");
        let lines: Vec<&str> = written.lines().collect();
        assert_eq!(lines.len(), 302, "{written}");
        assert!(lines[300].ends_with(r#","event":"desk_lines","what":"held"}"#), "{}", lines[300]);
        assert!(lines[301].ends_with(r#","event":"hotkey","what":"pressed"}"#), "{}", lines[301]);
        assert_eq!(text(&again_line(7), 9), r#"{"at":9,"event":"desk_lines","what":"again","left_out":7}"#);
    }

    #[test]
    fn a_panic_in_the_core_writes_its_line_and_ends_the_program() {
        // Rust's own code for a program whose main thread panicked: the service reads both as a fall.
        assert_eq!(PANIC_CODE, 101);
        // In the core's mode the hook ends the program at once, unless a place on the thread catches
        // the panic to undo what it holds first; then that place ends it. In every other mode, never.
        assert!(hook_ends(true, 0));
        assert!(!hook_ends(true, 1));
        assert!(!hook_ends(true, 2));
        assert!(!hook_ends(false, 0));
        assert!(!hook_ends(false, 1));
        // The lines: the thread's name, the source file's name and line, and in the development
        // build the panic's own message, scrubbed; the place's fixed word and the code.
        assert_eq!(
            text(&panic_line("session", Some((r"C:\Example\src\app.rs", 12)), Some("boom at 192.0.2.7")), 9),
            r#"{"at":9,"event":"panic","thread":"session","file":"app.rs","line":12,"text":"boom at <address>"}"#
        );
        assert_eq!(text(&caught_line("input"), 9), r#"{"at":9,"event":"panic_end","place":"input","code":101}"#);
        // Step 2's security review, finding 5: the installed build's panic line holds no path and no
        // message, as its log is one every account on the PC may read. A library's file is under
        // the build account's own folder: only its name goes in.
        assert_eq!(FREE_TEXT, cfg!(not(feature = "inject")));
        assert_eq!(
            text(&panic_line("face-read", Some(("/home/example/.cargo/registry/src/x/windows-0.1/src/lib.rs", 7)), None), 9),
            r#"{"at":9,"event":"panic","thread":"face-read","file":"lib.rs","line":7}"#
        );
        assert_eq!(
            text(&panic_line("session", Some((r"C:\Users\Example Name\.cargo\registry\src\x\mod.rs", 3)), None), 9),
            r#"{"at":9,"event":"panic","thread":"session","file":"mod.rs","line":3}"#
        );
        // A name that is not one plain word goes in as "other"; no place at all as "unknown".
        for odd in ["a name", "naïve.rs", "a\"b.rs", "", &"x".repeat(65)] {
            let said = text(&panic_line(odd, Some((odd, 1)), None), 9);
            assert_eq!(said, r#"{"at":9,"event":"panic","thread":"other","file":"other","line":1}"#, "{odd:?}");
        }
        assert_eq!(text(&panic_line("log", None, None), 9), r#"{"at":9,"event":"panic","thread":"log","file":"unknown"}"#);
        // The hook passes the message on only where free text may go, and never the panic's whole
        // text, which starts with the file's path.
        let hook = include_str!("log.rs");
        let hook = &hook[hook.find("pub fn install_panic_hook").expect("the hook")..hook.find("\nfn panic_line").expect("the line")];
        assert!(hook.contains("FREE_TEXT.then("), "{hook}");
        assert!(!hook.contains("info.to_string()"), "{hook}");
        // A place that catches is counted while it runs, nested too, and the count goes back after a
        // panic.
        let depth = || CATCHING.with(Cell::get);
        assert_eq!(depth(), 0);
        let inner = catching(|| {
            let outer_depth = depth();
            let inner = catching(depth).expect("no panic");
            (outer_depth, inner)
        });
        assert_eq!(inner.ok(), Some((1, 2)));
        assert_eq!(depth(), 0);
        let panicked = catching(|| -> u8 { panic!("a made-up panic") });
        assert!(panicked.is_err());
        assert_eq!(depth(), 0);
        // Outside the core's mode a caught panic ends nothing: the place goes on as before.
        assert!(!PANIC_ENDS.load(Ordering::SeqCst));
        caught("input");
        // A line goes straight into the file, whole, past the log thread.
        let folder = Folder::new("panic-line");
        let file = folder.file("screen.log");
        write_now(&file, &panic_line("input", None, Some("x")));
        write_now(&file, &caught_line("input"));
        let written = fs::read_to_string(&file).expect("the file");
        let lines: Vec<Value> = written.lines().map(|line| serde_json::from_str(line).expect("JSON")).collect();
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0]["event"].as_str(), lines[1]["event"].as_str()), (Some("panic"), Some("panic_end")));
        // The places that catch today go through `catching` and end with `caught` after their own
        // work: the input thread's release of every key, the link's end and the video's.
        for (file, source) in [
            ("input/thread.rs", include_str!("input/thread.rs")),
            ("link/rtc.rs", include_str!("link/rtc.rs")),
            ("video/worker.rs", include_str!("video/worker.rs")),
        ] {
            let code = &source[..source.find("\nmod tests {").expect("the tests")];
            assert!(!code.contains("catch_unwind"), "{file} catches a panic outside log::catching");
            assert!(code.contains("log::catching("), "{file}");
            assert!(code.contains("log::caught(\""), "{file}");
        }
    }

    /// Step 2's security review, finding 5: an error of the standard library's goes into a line as
    /// its kind's fixed word and Windows' number, never as its text.
    #[test]
    fn an_error_goes_in_as_its_kind_and_windows_number_and_no_text() {
        let fields = |error: io::Error| text(&LogLine { event: "save_failed", fields: io_fields(&error).to_vec() }, 9);
        assert_eq!(fields(io::Error::from_raw_os_error(5)), r#"{"at":9,"event":"save_failed","kind":"PermissionDenied","err":5}"#);
        assert_eq!(fields(io::Error::from_raw_os_error(112)), r#"{"at":9,"event":"save_failed","kind":"StorageFull","err":112}"#);
        // Text of its own, a path in it or not: only the kind, and 0 for Windows' number.
        assert_eq!(fields(io::Error::other(r"C:\Users\Example\secret.txt")), r#"{"at":9,"event":"save_failed","kind":"Other","err":0}"#);
        assert_eq!(fields(io::Error::new(io::ErrorKind::NotFound, "x")), r#"{"at":9,"event":"save_failed","kind":"NotFound","err":0}"#);
        // Each kind is one plain word.
        for kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::Other, io::ErrorKind::TimedOut, io::ErrorKind::OutOfMemory] {
            let word = kind_word(&io::Error::from(kind));
            assert!(!word.is_empty() && word.bytes().all(|byte| byte.is_ascii_alphanumeric()), "{word}");
        }
    }

    #[test]
    fn scrub_hides_addresses() {
        for (text, scrubbed) in [
            ("192.0.2.7", "<address>"),
            ("from 198.51.100.20:5000 to 203.0.113.9.", "from <address>:5000 to <address>."),
            ("127.0.0.1", "<address>"),
            ("peer=192.0.2.255, then", "peer=<address>, then"),
            ("x203.0.113.1y", "x<address>y"),
            ("the end.192.0.2.7", "the end.<address>"),
            ("::1", "<address>"),
            ("[::1]:5178", "[<address>]:5178"),
            ("2001:db8::1", "<address>"),
            ("2001:db8:0:0:0:0:0:1", "<address>"),
            ("2001:DB8::A:B", "<address>"),
            ("2001:db8::", "<address>"),
            ("(2001:db8::7%12)", "(<address>)"),
            ("::ffff:192.0.2.1", "<address>"),
            ("2001:db8::1: refused", "<address>: refused"),
            ("é 192.0.2.7 ü, 2001:db8::2 ☺", "é <address> ü, <address> ☺"),
        ] {
            assert_eq!(scrub(text), scrubbed, "{text}");
            assert_eq!(scrub(scrubbed), scrubbed, "{scrubbed} stays as it is");
        }
        // What isn't shaped like an address stays.
        for text in [
            "",
            "no numbers here",
            "<address>",
            "str0m::rtc::RtcError",
            "Error::Io(dead)",
            "at 12:34:56",
            "version 0.26.0",
            "1.2.3.4.5",
            "10 frames in 1.5 s",
            "a:b and dead:beef",
            "::",
            "1:2:3:4:5:6:7:8:9",
            "sid 0123456789abcdef",
            "2001:db8::12345",
        ] {
            assert_eq!(scrub(text), text);
        }
    }
}
