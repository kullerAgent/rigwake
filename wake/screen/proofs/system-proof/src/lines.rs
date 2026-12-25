// The log lines of Proof S, built as plain text: one JSON object a line. Pure: no Windows call, no
// file and no clock here. Each line holds its step, its ms since the start, and only numbers, yes or
// no (JSON true or false) and the fixed words of this file. No name, title, key, path or address.
// A field that could not be read is left out: the reader then says its row was not seen.
// The reader: wake/tools/system-proof-read.mjs. Plan:
// docs/superpowers/plans/2026-12-19-rigwake-screen-full-access-proof-s.md, "The log".

use rigwake_screen::input::target::NORMAL_DESKTOP;
use rigwake_screen::video::nvenc::EncoderError;
use rigwake_screen::video::source::{GpuError, SourceError};

// The secure desktop's name and the screen saver's, as Windows gives them. Only compared, never
// written: a desktop goes into a line as one of the five words below.
const SECURE_NAME: &str = "Winlogon";
const SAVER_NAME: &str = "Screen-saver";

// A desktop, as one of the five fixed words. Unread: the input desktop could not be read just then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desk {
    Default,
    Winlogon,
    Screensaver,
    Other,
    Unread,
}

impl Desk {
    pub fn word(self) -> &'static str {
        match self {
            Desk::Default => "default",
            Desk::Winlogon => "winlogon",
            Desk::Screensaver => "screensaver",
            Desk::Other => "other",
            Desk::Unread => "unread",
        }
    }

    // The word for a desktop's name, by its exact name. A name that could not be read is unread.
    pub fn of(name: Option<&str>) -> Desk {
        match name {
            Some(name) if name == NORMAL_DESKTOP => Desk::Default,
            Some(SECURE_NAME) => Desk::Winlogon,
            Some(SAVER_NAME) => Desk::Screensaver,
            Some(_) => Desk::Other,
            None => Desk::Unread,
        }
    }
}

// The fixed names of the threads the proof starts, and of its first thread. A panic's line gives
// its thread as one of these words; a thread with no name (in the service, the one Windows runs
// its main function on) is unnamed, and any other name other.
pub const THREAD_WATCHDOG: &str = "watchdog";
pub const THREAD_CAPTURE: &str = "capture";
pub const THREAD_CAPTURE_NEW: &str = "capture_new";
pub const THREAD_STOP_A: &str = "stop_a";
pub const THREAD_STOP_B: &str = "stop_b";
const THREADS: [&str; 6] = ["main", THREAD_WATCHDOG, THREAD_CAPTURE, THREAD_CAPTURE_NEW, THREAD_STOP_A, THREAD_STOP_B];

pub fn thread_word(name: Option<&str>) -> &'static str {
    match name {
        None => "unnamed",
        Some(name) => THREADS.iter().find(|word| **word == name).copied().unwrap_or("other"),
    }
}

// Why the probe ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Done,
    Timeout,
}

impl Why {
    fn word(self) -> &'static str {
        match self {
            Why::Done => "done",
            Why::Timeout => "timeout",
        }
    }
}

// What one try of the capture showed: each part as yes or no, the monitor's size, the first
// failure's number (0 when there was none), and whether a new thread made after the switch tried
// it (the second way, when the capture thread's own move or capture failed).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shot {
    pub opened: bool,
    pub encoder: bool,
    pub frame: bool,
    pub w: u32,
    pub h: u32,
    pub encoded: bool,
    pub err: i64,
    pub new_thread: bool,
}

impl Shot {
    // Keeps the first failure's number only: it says where the try went wrong.
    pub fn fail(&mut self, err: i64) {
        if self.err == 0 {
            self.err = err;
        }
    }
}

// ---- Error numbers ----

// Windows' number for a failed call, from its HRESULT: a Windows error (0x8007xxxx) as its own
// number, so 5 is access denied and 1314 a right not held; any other HRESULT as it is, a negative
// number.
pub fn win32_number(hresult: i32) -> i64 {
    let bits = hresult as u32;
    if bits & 0xFFFF_0000 == 0x8007_0000 { i64::from(bits & 0xFFFF) } else { i64::from(hresult) }
}

// Numbers of the proof's own, for a failure the helper's library gives with no Windows number. Each
// is a small negative number, which no HRESULT is.
pub const NO_FRESH_FRAME: i64 = -1;
pub const LOST: i64 = -2;
pub const DEVICE_LOST: i64 = -3;
pub const RESIZED: i64 = -4;
pub const REFUSED: i64 = -5;
pub const NO_MONITOR: i64 = -6;
pub const UNSUPPORTED: i64 = -7;
pub const NO_ENCODER: i64 = -8;
pub const NO_NUMBER: i64 = -9;

// The Windows number at the end of one of the library's error texts, which ends "(0x8007000E)" when
// Windows gave words, or "0x8007000E" when it gave none. NO_NUMBER when there is none. Only the
// number is kept: the words are never written.
pub fn number_in(text: &str) -> i64 {
    let text = text.trim_end().trim_end_matches(')');
    let Some(at) = text.rfind("0x") else { return NO_NUMBER };
    let digits = &text[at + 2..];
    if digits.len() != 8 {
        return NO_NUMBER;
    }
    match u32::from_str_radix(digits, 16) {
        Ok(bits) => win32_number(bits as i32),
        Err(_) => NO_NUMBER,
    }
}

pub fn gpu_number(error: &GpuError) -> i64 {
    match error {
        GpuError::NoMonitor => NO_MONITOR,
        GpuError::Unsupported(_) => UNSUPPORTED,
        GpuError::Other(text) => number_in(text),
    }
}

pub fn source_number(error: &SourceError) -> i64 {
    match error {
        SourceError::Lost => LOST,
        SourceError::DeviceLost => DEVICE_LOST,
        SourceError::Resized => RESIZED,
        SourceError::Refused => REFUSED,
        SourceError::Other(text) => number_in(text),
    }
}

pub fn encoder_number(error: &EncoderError) -> i64 {
    match error {
        EncoderError::NoEncoder(_) => NO_ENCODER,
        EncoderError::Failed(text) => number_in(text),
    }
}

// One line as it is built. Keys and words come from this file only, so nothing needs escaping.
struct Line(String);

impl Line {
    fn new(step: &str, ms: u64) -> Line {
        Line(format!("{{\"step\":\"{step}\",\"ms\":{ms}"))
    }

    fn yes(mut self, key: &str, value: bool) -> Line {
        self.0.push_str(&format!(",\"{key}\":{value}"));
        self
    }

    fn num(mut self, key: &str, value: i64) -> Line {
        self.0.push_str(&format!(",\"{key}\":{value}"));
        self
    }

    fn word(mut self, key: &str, value: &'static str) -> Line {
        self.0.push_str(&format!(",\"{key}\":\"{value}\""));
        self
    }

    fn maybe_yes(self, key: &str, value: Option<bool>) -> Line {
        match value {
            Some(value) => self.yes(key, value),
            None => self,
        }
    }

    fn maybe_num(self, key: &str, value: Option<i64>) -> Line {
        match value {
            Some(value) => self.num(key, value),
            None => self,
        }
    }

    fn yes_four(mut self, key: &str, values: [bool; 4]) -> Line {
        let [a, b, c, d] = values;
        self.0.push_str(&format!(",\"{key}\":[{a},{b},{c},{d}]"));
        self
    }

    fn num_four(mut self, key: &str, values: [i64; 4]) -> Line {
        let [a, b, c, d] = values;
        self.0.push_str(&format!(",\"{key}\":[{a},{b},{c},{d}]"));
        self
    }

    fn done(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

// ---- service.log ----

// Not one of the plan's steps: the service could not be handed to Windows (1063 when it was not
// started by Windows). The reader shows it as a note.
pub fn dispatch(ms: u64, err: i64) -> String {
    Line::new("dispatch", ms).num("err", err).done()
}

// Not one of the plan's steps: Windows would not take the service's controls, so it can't say it
// runs or stopped. The reader shows it as a note.
pub fn controls(ms: u64, err: i64) -> String {
    Line::new("controls", ms).num("err", err).done()
}

pub fn service_start(ms: u64, system: Option<bool>, session: Option<u32>) -> String {
    Line::new("service_start", ms).maybe_yes("system", system).maybe_num("session", session.map(i64::from)).done()
}

pub fn console(ms: u64, session: u32) -> String {
    Line::new("console", ms).num("session", i64::from(session)).done()
}

pub fn token(ms: u64, copied: bool, err: i64) -> String {
    Line::new("token", ms).yes("copied", copied).num("err", err).done()
}

pub fn set_session(ms: u64, ok: bool, err: i64) -> String {
    Line::new("set_session", ms).yes("ok", ok).num("err", err).done()
}

// The one child, the probe, started once: its try is always 1.
pub fn child(ms: u64, ok: bool, err: i64) -> String {
    Line::new("child", ms).word("which", "probe").yes("ok", ok).num("err", err).num("try", 1).done()
}

pub fn exit(ms: u64, code: Option<i64>) -> String {
    Line::new("exit", ms).word("which", "probe").maybe_num("code", code).done()
}

pub fn service_end(ms: u64) -> String {
    Line::new("service_end", ms).done()
}

// ---- probe.log ----

pub fn probe_start(ms: u64, system: Option<bool>, session: Option<u32>, console: u32) -> String {
    Line::new("probe_start", ms)
        .maybe_yes("system", system)
        .maybe_num("session", session.map(i64::from))
        .num("console", i64::from(console))
        .done()
}

pub fn capture(ms: u64, desk: Desk, shot: &Shot) -> String {
    Line::new("capture", ms)
        .word("desktop", desk.word())
        .yes("opened", shot.opened)
        .yes("encoder", shot.encoder)
        .yes("frame", shot.frame)
        .num("w", i64::from(shot.w))
        .num("h", i64::from(shot.h))
        .yes("encoded", shot.encoded)
        .num("err", shot.err)
        .yes("new_thread", shot.new_thread)
        .done()
}

// `again`: false for each stop thread's first line, true for the line of a thread that took its
// forms again after the other thread gave its own back.
pub fn hotkey(ms: u64, desk: Desk, on_desktop: bool, taken: [bool; 4], err: [i64; 4], again: bool) -> String {
    Line::new("hotkey", ms)
        .word("desktop", desk.word())
        .yes("on_desktop", on_desktop)
        .yes_four("taken", taken)
        .num_four("err", err)
        .yes("again", again)
        .done()
}

pub fn ready(ms: u64) -> String {
    Line::new("ready", ms).done()
}

pub fn desktop(ms: u64, now: Desk) -> String {
    Line::new("desktop", ms).word("now", now.word()).done()
}

pub fn moved(ms: u64, to: Desk, ok: bool, err: i64) -> String {
    Line::new("move", ms).word("to", to.word()).yes("ok", ok).num("err", err).done()
}

// Not one of the plan's steps: stop thread B could not move to the secure desktop. Its hotkey line
// then says on_desktop no; this gives Windows' number for the open or the move. Only written on a
// failure, and the reader shows it as a note.
pub fn stop_move(ms: u64, opened: bool, err: i64) -> String {
    Line::new("stop_move", ms).yes("opened", opened).num("err", err).done()
}

// `desk`: the desktop of the thread that heard it; `showing`: the desktop that took input just then.
pub fn heard(ms: u64, desk: Desk, showing: Desk, form: u32) -> String {
    Line::new("heard", ms).word("desktop", desk.word()).word("showing", showing.word()).num("form", i64::from(form)).done()
}

pub fn end(ms: u64, why: Why) -> String {
    Line::new("end", ms).word("why", why.word()).done()
}

// A panic: the step, the time, its thread as a fixed word and its source line as a number, and
// nothing of the panic's message or its file.
pub fn panic(ms: u64, thread: &'static str, line: Option<u32>) -> String {
    Line::new("panic", ms).word("thread", thread).maybe_num("line", line.map(i64::from)).done()
}
