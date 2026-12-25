//! The ntfy client: publishes a message, and reads a channel's JSON stream until the
//! server ends it or a `Canceller` does. HTTP or HTTPS, through Windows' own WinHTTP.

use std::ffi::c_void;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH, WINHTTP_DISABLE_AUTHENTICATION,
    WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_AUTOLOGON_POLICY,
    WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::core::PCWSTR;

pub use crate::signal::budget::LimitKind;

/// A line of the stream longer than this is dropped.
pub const MAX_LINE: usize = 65_536;

/// A channel's name, checked: 1 to 64 of `A-Z a-z 0-9 - _`, as ntfy allows. So a name
/// from pairing data or the phone can't reach another path or add to the query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel(String);

impl Channel {
    /// The name, if it is one ntfy allows; None otherwise.
    pub fn new(name: &str) -> Option<Channel> {
        let allowed = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
        if (1..=64).contains(&name.len()) && name.bytes().all(allowed) {
            Some(Channel(name.to_string()))
        } else {
            None
        }
    }

    /// The name as it goes into a path.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How far back a new stream reaches: 1 to 9999 seconds. Written as ntfy reads it, "30s".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Since(u16);

impl Since {
    /// `n` seconds, if `n` is 1 to 9999; None otherwise.
    pub fn seconds(n: u16) -> Option<Since> {
        (1..=9999).contains(&n).then_some(Since(n))
    }
}

impl fmt::Display for Since {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}s", self.0)
    }
}

/// What a reconnect asks for, so a message sent while the stream was down isn't lost.
pub const CATCH_UP: Since = Since(30);

/// Which of ntfy's two limits a 429 answer's body names. Code 42908 is the daily message
/// quota; anything else, also a body that is missing or isn't JSON, is the short-term
/// limit. The same rule as `kindOf429` in logic.js, numbers compared as JavaScript does.
pub fn kind_of_429(body: &str) -> LimitKind {
    let code = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| value.get("code").and_then(serde_json::Value::as_f64));
    if code == Some(42_908.0) { LimitKind::Daily } else { LimitKind::Rate }
}

/// Where an ntfy server is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    /// The path before the channel's name: empty for ntfy.sh, "/dev-ntfy" for the stand-in.
    pub prefix: String,
}

// The channel and `since` go into the path as they are. Both are checked types, so
// nothing but a name ntfy allows and a number of seconds can get there.
impl Base {
    /// The path a message for `channel` is posted to.
    pub fn publish_path(&self, channel: &Channel) -> String {
        format!("{}/{}", self.prefix, channel.as_str())
    }

    /// The path of a channel's JSON stream, reaching back `since` if given.
    pub fn stream_path(&self, channel: &Channel, since: Option<Since>) -> String {
        match since {
            Some(since) => format!("{}/{}/json?since={}", self.prefix, channel.as_str(), since),
            None => format!("{}/{}/json", self.prefix, channel.as_str()),
        }
    }
}

/// Reads a base address such as "https://ntfy.sh" or "http://127.0.0.1:5178/dev-ntfy".
/// The host is a plain name or an IPv4 address: letters, digits, `-` and `.` only.
pub fn parse_base(url: &str) -> Result<Base, String> {
    // Visible ASCII only. A zero byte would cut a name short where it is handed to
    // Windows, so the name checked here and the name used there would differ.
    if !url.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("the address holds a space or a character that isn't plain ASCII".to_string());
    }
    let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(format!("{url} doesn't start with http:// or https://"));
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    let (host, port) = match authority.rsplit_once(':') {
        // Digits only, and not 0, which Windows reads as "the usual port".
        Some((host, port)) => match port.parse::<u16>() {
            Ok(number) if number != 0 && port.bytes().all(|byte| byte.is_ascii_digit()) => (host, number),
            _ => return Err(format!("bad port in {url}")),
        },
        None => (authority, if secure { 443 } else { 80 }),
    };
    // A list of what may be in a host, not of what may not: a `?`, a `#`, a second `:`
    // or a user name before an `@` all end here.
    if host.is_empty() || !host.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.') {
        return Err(format!("bad host in {url}"));
    }
    if path.contains(['?', '#']) {
        return Err(format!("{url} must not have a query"));
    }
    Ok(Base { secure, host: host.to_string(), port, prefix: path.trim_end_matches('/').to_string() })
}

/// Cuts a byte stream into lines. A line may arrive in several pieces.
#[derive(Default)]
pub struct LineSplitter {
    partial: Vec<u8>,
    too_long: bool,
    completed: u64,
}

impl LineSplitter {
    /// Takes the next bytes and gives the lines they complete, without their line ends.
    /// Empty lines, and lines over `MAX_LINE`, are dropped.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        for &byte in bytes {
            if byte != b'\n' {
                if self.partial.len() < MAX_LINE {
                    self.partial.push(byte);
                } else {
                    self.too_long = true;
                }
                continue;
            }
            self.completed += 1;
            if self.partial.last() == Some(&b'\r') {
                self.partial.pop();
            }
            if !self.partial.is_empty() && !self.too_long {
                lines.push(String::from_utf8_lossy(&self.partial).into_owned());
            }
            self.partial.clear();
            self.too_long = false;
        }
        lines
    }

    /// How many lines have ended so far, kept or dropped (empty, or too long).
    pub fn completed(&self) -> u64 {
        self.completed
    }

    /// Takes the next bytes of a stream: `on_line` once for each line they end, kept or
    /// dropped, then `on_message` with the text of each message among them.
    pub fn feed(&mut self, bytes: &[u8], on_line: &mut dyn FnMut(), on_message: &mut dyn FnMut(String)) {
        let before = self.completed;
        let lines = self.push(bytes);
        for _ in before..self.completed {
            on_line();
        }
        for line in lines {
            if let Some(message) = message_of(&line) {
                on_message(message);
            }
        }
    }
}

/// The message text of one line of the JSON stream, if the line is a message.
/// Open and keep-alive lines, and anything that isn't JSON, give None.
pub fn message_of(line: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    if value.get("event")?.as_str()? != "message" {
        return None;
    }
    Some(value.get("message")?.as_str()?.to_string())
}

/// Why talking to ntfy failed.
#[derive(Debug, PartialEq)]
pub enum NtfyError {
    /// The server couldn't be reached, or the connection broke. The text says where.
    Network(String),
    /// The server answered with this status instead of 200 (and it wasn't a 429).
    Status(u16),
    /// The server answered 429: one of its limits was reached.
    Limited(LimitKind),
    /// A `Canceller` ended the stream.
    Cancelled,
}

/// Ends a stream that is waiting, from another thread. Clones share one state, and a
/// cancel lasts: a stream started with a cancelled `Canceller` ends before it is sent.
#[derive(Clone, Default)]
pub struct Canceller(Arc<Mutex<CancelState>>);

/// What a `Canceller` and the stream it ends share. Each side changes it only under the
/// lock, so exactly one of them closes the request handle.
#[derive(Default)]
struct CancelState {
    /// The stream's request, from when it is made until the stream ends or a cancel
    /// closes it. Whoever takes it out of here owns its closing.
    request: Option<RawRequest>,
    /// The reader is in a WinHTTP call on the request, or about to make one.
    in_call: bool,
    cancelled: bool,
}

/// A WinHTTP request handle, kept only so another thread can close it.
struct RawRequest(*mut c_void);

// SAFETY: a WinHTTP handle may be used from any thread. This one is only closed through
// it, once, by `Canceller::cancel` under the lock.
unsafe impl Send for RawRequest {}

impl Canceller {
    /// Ends the stream: at once if the reader is waiting in WinHTTP, else before its next
    /// call. Also from inside one of the stream's own callbacks.
    pub fn cancel(&self) {
        let mut state = self.state();
        state.cancelled = true;
        if state.in_call {
            if let Some(RawRequest(request)) = state.request.take() {
                // SAFETY: the handle is still open: the reader closes it only after taking
                // it out of the state (in `Exchange`'s drop), and it was still here. Taken
                // out, it is closed only here. The reader is in a call on it, or about to
                // make one (see `Exchange::call` for that moment). Closing the request
                // handle is how WinHTTP lets another thread end a pending call; the call
                // then fails, and the reader makes no further call once it sees `cancelled`.
                let _ = unsafe { WinHttpCloseHandle(request) };
            }
        }
    }

    /// True once `cancel` was called on this `Canceller` or a clone of it.
    pub fn is_cancelled(&self) -> bool {
        self.state().cancelled
    }

    fn state(&self) -> MutexGuard<'_, CancelState> {
        // Nothing done under the lock can leave the state half changed, so a panic
        // elsewhere while it was held doesn't make it unusable.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Publishes one message to a channel.
pub fn publish(base: &Base, channel: &Channel, body: &str) -> Result<(), NtfyError> {
    let body = body.as_bytes();
    let length = u32::try_from(body.len()).map_err(|_| NtfyError::Network("the message is too big".into()))?;
    let exchange = Exchange::open(base, "POST", &base.publish_path(channel), PUBLISH_TIMES, None)?;
    exchange.call("sending the message", |request| {
        // SAFETY: the request is open, and there are no headers of our own. WinHTTP keeps
        // the body's pointer and may send it again (after a challenge, say) until the
        // response has been received or the request is closed, so its `length` bytes must
        // live that long, not only through this call. They do: `body` is borrowed for the
        // whole function, and both `answer()` and the closing of the handles happen in it.
        unsafe { WinHttpSendRequest(request, None, Some(body.as_ptr().cast()), length, length, 0) }
    })?;
    exchange.answer()
}

/// Stage 3: the one request for the PC's outside address (`signal/ask.rs`). One POST of `body` as
/// plain text to `base`'s path, with every request's careful settings and `ASK_TIMES`; the body of
/// a 200 answer, at most `most` bytes of it. Any other status is `Status`, and none of its body is
/// read. A cancel ends it as `Cancelled`.
#[cfg(any(feature = "dev", feature = "inject"))]
pub fn post_text(base: &Base, body: &str, most: usize, cancel: &Canceller) -> Result<Vec<u8>, NtfyError> {
    let body = body.as_bytes();
    let length = u32::try_from(body.len()).map_err(|_| NtfyError::Network("the body is too big".into()))?;
    let path = if base.prefix.is_empty() { "/" } else { base.prefix.as_str() };
    let exchange = Exchange::open(base, "POST", path, ASK_TIMES, Some(cancel))?;
    let headers: Vec<u16> = TEXT_PLAIN.encode_utf16().collect();
    exchange.call("sending the request", |request| {
        // SAFETY: the request is open (see `Exchange::call`). The header line is given with its
        // length and lives through the function, as `body` does: WinHTTP may keep both pointers
        // until the answer is received, and `status()` and the closing of the handles happen here.
        unsafe { WinHttpSendRequest(request, Some(&headers), Some(body.as_ptr().cast()), length, length, 0) }
    })?;
    match exchange.status()? {
        200 => exchange.body(most),
        status => Err(NtfyError::Status(u16::try_from(status).unwrap_or(u16::MAX))),
    }
}

/// The one header of the outside request's own: the body is plain text, as the function wants.
#[cfg(any(feature = "dev", feature = "inject"))]
const TEXT_PLAIN: &str = "Content-Type: text/plain";

/// Reads a channel's stream, reaching back `since` if given. It blocks. `on_line` is
/// called for every line that ends (the dead-stream clock), then `on_message` with each
/// message's text. Ok when the server ends the stream; `Err(Cancelled)` once `cancel` is
/// cancelled, also from inside a callback (the stream then ends before its next read).
pub fn subscribe(
    base: &Base,
    channel: &Channel,
    since: Option<Since>,
    cancel: &Canceller,
    on_line: &mut dyn FnMut(),
    on_message: &mut dyn FnMut(String),
) -> Result<(), NtfyError> {
    let path = base.stream_path(channel, since);
    let exchange = Exchange::open(base, "GET", &path, SUBSCRIBE_TIMES, Some(cancel))?;
    exchange.call("asking for the stream", |request| {
        // SAFETY: the request is open (see `Exchange::call`); no headers and no body.
        unsafe { WinHttpSendRequest(request, None, None, 0, 0, 0) }
    })?;
    exchange.answer()?;

    let mut splitter = LineSplitter::default();
    let mut buffer = vec![0u8; READ_CHUNK];
    loop {
        let mut available = 0u32;
        exchange.call("waiting for the stream", |request| {
            // SAFETY: the request is open (see `Exchange::call`) and its answer received;
            // the call writes one u32 to `available`, which lives through it. It waits
            // until bytes are there or the stream ended.
            unsafe { WinHttpQueryDataAvailable(request, &mut available) }
        })?;
        if available == 0 {
            return Ok(());
        }
        let wanted = available.min(READ_CHUNK as u32);
        let mut read = 0u32;
        exchange.call("reading the stream", |request| {
            // SAFETY: the request is open (see `Exchange::call`); `buffer` holds
            // READ_CHUNK bytes, at least `wanted`, and lives through the call; the call
            // writes one u32 to `read`.
            unsafe { WinHttpReadData(request, buffer.as_mut_ptr().cast(), wanted, &mut read) }
        })?;
        if read == 0 {
            return Ok(());
        }
        splitter.feed(&buffer[..(read as usize).min(READ_CHUNK)], on_line, on_message);
    }
}

/// The name WinHTTP sends as the program's agent.
const AGENT: &str = "rigwake-screen";
/// The time limits, in milliseconds. The stream has a keep-alive line every 45 s.
const RESOLVE_MS: i32 = 5_000;
const CONNECT_MS: i32 = 5_000;
const SEND_MS: i32 = 10_000;
const PUBLISH_RECEIVE_MS: i32 = 15_000;
const SUBSCRIBE_RECEIVE_MS: i32 = 90_000;

/// The four time limits WinHTTP keeps for a request, in milliseconds: finding the host, connecting,
/// sending, and waiting for the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times {
    pub resolve: i32,
    pub connect: i32,
    pub send: i32,
    pub receive: i32,
}

const PUBLISH_TIMES: Times = Times { resolve: RESOLVE_MS, connect: CONNECT_MS, send: SEND_MS, receive: PUBLISH_RECEIVE_MS };
const SUBSCRIBE_TIMES: Times = Times { resolve: RESOLVE_MS, connect: CONNECT_MS, send: SEND_MS, receive: SUBSCRIBE_RECEIVE_MS };
/// Stage 3, the outside address: 2 s for each part, and `signal/ask.rs` ends the whole ask at 2 s.
#[cfg(any(feature = "dev", feature = "inject"))]
pub const ASK_TIMES: Times = Times { resolve: 2_000, connect: 2_000, send: 2_000, receive: 2_000 };
/// The most bytes read from the stream in one turn.
const READ_CHUNK: usize = 8_192;
/// The most bytes read from the body of a 429 answer, which says which limit it is.
const ERROR_BODY_MOST: usize = 4_096;

/// What every request is opened with (full access, build step 2, reading 13). The installed core
/// runs as the system, and its requests must not be steered or answered with the system's own
/// sign-in by whoever runs the home network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// No proxy, for every host: none named, none looked for on the network or in Windows'
    /// settings.
    pub access: WINHTTP_ACCESS_TYPE,
    /// Windows' sign-in policy for the request: never send the account's own sign-in, to any host.
    pub autologon: u32,
    /// Redirects are not followed.
    pub redirects_off: bool,
    /// WinHTTP's own answer to a server that asks for a sign-in is off. Without it, a 401 that
    /// names Negotiate gets a second request with the first step of a sign-in, which holds the
    /// PC's name, even under the strict sign-in policy (stage 3 step 1's review, finding 1).
    pub sign_in_handling_off: bool,
}

/// The settings of a request to `base`. The same for every host, the loopback included.
pub fn settings(_base: &Base) -> Settings {
    Settings {
        access: WINHTTP_ACCESS_TYPE_NO_PROXY,
        autologon: WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
        redirects_off: true,
        sign_in_handling_off: true,
    }
}

/// The features of WinHTTP the settings turn off, as Windows takes them.
fn features_off(settings: &Settings) -> u32 {
    let mut off = 0;
    if settings.redirects_off {
        off |= WINHTTP_DISABLE_REDIRECTS;
    }
    if settings.sign_in_handling_off {
        off |= WINHTTP_DISABLE_AUTHENTICATION;
    }
    off
}

/// Turns a Windows error into a network error: what failed, then Windows' words.
fn failed(what: &'static str) -> impl Fn(windows::core::Error) -> NtfyError {
    move |error| NtfyError::Network(format!("{what}: {error}"))
}

/// A string as zero-ended UTF-16, the form WinHTTP takes.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A WinHTTP handle. Dropping it closes it, unless it was disowned.
struct Handle(*mut c_void);

impl Handle {
    /// Takes the handle a WinHTTP call just returned. A null one is that call's failure:
    /// Windows' error is read at once, before anything else can change it.
    fn new(raw: *mut c_void, what: &'static str) -> Result<Handle, NtfyError> {
        if raw.is_null() {
            Err(failed(what)(windows::core::Error::from_thread()))
        } else {
            Ok(Handle(raw))
        }
    }

    /// Forgets the handle, which someone else has closed, so dropping it does nothing.
    fn disown(&mut self) {
        self.0 = std::ptr::null_mut();
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle came from WinHTTP and is not null, so it is still ours
            // (a handle closed elsewhere is disowned first); it is closed only here, once.
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// One request and the handles it needs, and the `Canceller` that may end it. The
/// fields drop in the order they are declared, so the request is closed first, then the
/// connection, then the session; before them, the drop takes the request back from the
/// canceller.
struct Exchange<'a> {
    request: Handle,
    _connection: Handle,
    _session: Handle,
    cancel: Option<&'a Canceller>,
}

impl<'a> Exchange<'a> {
    /// Opens a session, a connection and a request for `verb` on `path`, and hands the
    /// request to `cancel`, if given. Redirects are not followed: one comes back as its
    /// own 3xx status. A server that asks for a sign-in gets none: its 401 comes back as it
    /// is. Nothing goes out yet; a cancel before this ends it here.
    fn open(
        base: &Base,
        verb: &str,
        path: &str,
        times: Times,
        cancel: Option<&'a Canceller>,
    ) -> Result<Exchange<'a>, NtfyError> {
        let settings = settings(base);
        let agent = wide(AGENT);
        // SAFETY: `agent` is zero-ended and lives through the call; no proxy names; no
        // flags, so the session works in blocking mode.
        let session = Handle::new(
            unsafe { WinHttpOpen(PCWSTR(agent.as_ptr()), settings.access, PCWSTR::null(), PCWSTR::null(), 0) },
            "opening a WinHTTP session",
        )?;
        // SAFETY: the session is open; the call only stores the four limits, which the
        // connection and the request made from it then use.
        unsafe { WinHttpSetTimeouts(session.0, times.resolve, times.connect, times.send, times.receive) }
            .map_err(failed("setting the time limits"))?;

        let host = wide(&base.host);
        // SAFETY: the session is open; `host` is zero-ended and lives through the call.
        let connection = Handle::new(
            unsafe { WinHttpConnect(session.0, PCWSTR(host.as_ptr()), base.port, 0) },
            "connecting to the server",
        )?;

        let verb = wide(verb);
        let path = wide(path);
        let flags = if base.secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        // SAFETY: the connection is open; `verb` and `path` are zero-ended and live
        // through the call; HTTP/1.1, no referrer, and no accept types (a null list).
        let request = Handle::new(
            unsafe {
                WinHttpOpenRequest(
                    connection.0,
                    PCWSTR(verb.as_ptr()),
                    PCWSTR(path.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    std::ptr::null(),
                    flags,
                )
            },
            "opening the request",
        )?;

        let off = features_off(&settings);
        if off != 0 {
            let feature = off.to_ne_bytes();
            // SAFETY: the request is open; the option takes one u32, given as its four bytes,
            // which live through the call.
            unsafe { WinHttpSetOption(Some(request.0.cast_const()), WINHTTP_OPTION_DISABLE_FEATURE, Some(&feature)) }
                .map_err(failed("turning off redirects and the sign-in handling"))?;
        }
        let policy = settings.autologon.to_ne_bytes();
        // SAFETY: the request is open; the option takes one u32, given as its four bytes, which
        // live through the call.
        unsafe { WinHttpSetOption(Some(request.0.cast_const()), WINHTTP_OPTION_AUTOLOGON_POLICY, Some(&policy)) }
            .map_err(failed("setting the sign-in policy"))?;

        let mut exchange = Exchange { request, _connection: connection, _session: session, cancel: None };
        if let Some(cancel) = cancel {
            let mut state = cancel.state();
            if state.cancelled {
                return Err(NtfyError::Cancelled);
            }
            state.request = Some(RawRequest(exchange.request.0));
            exchange.cancel = Some(cancel);
        }
        Ok(exchange)
    }

    /// Makes one WinHTTP call on the request. With a `Canceller`, the call is not made
    /// once it was cancelled, and a cancel while the call runs closes the request, which
    /// ends the call; either way the result is `Cancelled`. So the handle `call` gets is
    /// open when the call starts, unless a cancel comes in the moment between `in_call`
    /// being set and WinHTTP taking the handle: then WinHTTP is handed a handle closed a
    /// moment before. That moment is a few instructions long (design.md R1);
    /// `cancel_at_random_moments_never_crashes` cancels at random moments to show it does
    /// no harm.
    fn call(
        &self,
        what: &'static str,
        call: impl FnOnce(*mut c_void) -> windows::core::Result<()>,
    ) -> Result<(), NtfyError> {
        let Some(cancel) = self.cancel else {
            return call(self.request.0).map_err(failed(what));
        };
        {
            let mut state = cancel.state();
            if state.cancelled {
                return Err(NtfyError::Cancelled);
            }
            state.in_call = true;
        }
        let result = call(self.request.0);
        let mut state = cancel.state();
        state.in_call = false;
        if state.cancelled {
            return Err(NtfyError::Cancelled);
        }
        result.map_err(failed(what))
    }

    /// Waits for the answer to a sent request and checks its status. A 429 is `Limited`,
    /// with the kind its body names; anything else but 200 is `Status`.
    fn answer(&self) -> Result<(), NtfyError> {
        match self.status()? {
            200 => Ok(()),
            // Only a 429's body changes what is returned, so only its body is read.
            429 => {
                let body = self.body(ERROR_BODY_MOST)?;
                Err(NtfyError::Limited(kind_of_429(&String::from_utf8_lossy(&body))))
            }
            status => Err(NtfyError::Status(u16::try_from(status).unwrap_or(u16::MAX))),
        }
    }

    /// Waits for the answer to a sent request, and reads its status. No byte of the body is read.
    fn status(&self) -> Result<u32, NtfyError> {
        self.call("waiting for the answer", |request| {
            // SAFETY: the request is open (see `call`) and was sent; the reserved argument
            // must be null.
            unsafe { WinHttpReceiveResponse(request, std::ptr::null_mut()) }
        })?;
        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        self.call("reading the status", |request| {
            // SAFETY: the request is open (see `call`) and its answer received; asked as a
            // number, the status is written as one u32 into `status`, whose size is
            // `size`; both live through the call. No header name and no index.
            unsafe {
                WinHttpQueryHeaders(
                    request,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some((&mut status as *mut u32).cast()),
                    &mut size,
                    std::ptr::null_mut(),
                )
            }
        })?;
        Ok(status)
    }

    /// Reads the answer's body, at most `most` bytes of it. A network failure ends the
    /// reading early, and what came before it is kept; a cancel is `Cancelled`.
    fn body(&self, most: usize) -> Result<Vec<u8>, NtfyError> {
        let mut body = vec![0u8; most];
        let mut have = 0;
        while have < most {
            let wanted = u32::try_from(most - have).unwrap_or(u32::MAX);
            let mut read = 0u32;
            let done = self.call("reading the answer", |request| {
                // SAFETY: the request is open (see `call`) and its answer received;
                // `body[have..]` holds at least `wanted` bytes and lives through the call,
                // which writes one u32 to `read`.
                unsafe { WinHttpReadData(request, body[have..].as_mut_ptr().cast(), wanted, &mut read) }
            });
            match done {
                Err(NtfyError::Cancelled) => return Err(NtfyError::Cancelled),
                Err(_) => break,
                Ok(()) if read == 0 => break,
                Ok(()) => have += (read as usize).min(most - have),
            }
        }
        body.truncate(have);
        Ok(body)
    }
}

impl Drop for Exchange<'_> {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel {
            let mut state = cancel.state();
            state.in_call = false;
            // A cancel that closed the request took it out of the state first.
            if state.request.take().is_none() {
                self.request.disown();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::mpsc::{self, Receiver, TryRecvError};
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn a_base_address_is_read() {
        let dev = Base { secure: false, host: "127.0.0.1".into(), port: 5178, prefix: "/dev-ntfy".into() };
        assert_eq!(parse_base("http://127.0.0.1:5178/dev-ntfy"), Ok(dev.clone()));
        assert_eq!(parse_base("http://127.0.0.1:5178/dev-ntfy/"), Ok(dev));
        assert_eq!(parse_base("https://ntfy.sh"), Ok(Base { secure: true, host: "ntfy.sh".into(), port: 443, prefix: String::new() }));
        assert_eq!(parse_base("http://example.test").unwrap().port, 80);
    }

    #[test]
    fn a_bad_base_address_is_refused() {
        for bad in ["", "ntfy.sh", "ftp://ntfy.sh", "http://", "http://:80", "http://a:b", "http://a:99999", "http://a/x?y=1", "http://u@a"] {
            assert!(parse_base(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_odd_host_or_port_is_refused() {
        for bad in [
            "http://a?y=1",
            "http://a#f",
            "http://a:80:90",
            "https://evil.test\0x",
            "http://a b",
            "http://a_b",
            "http://\u{e9}.test",
            "http://a/x y",
            "http://a/x\0y",
            "http://a:0",
            "http://a:+80",
            "http://a:",
        ] {
            assert!(parse_base(bad).is_err(), "{bad:?}");
        }
        let fine = parse_base("http://my-host.example.test:8080/x/y").unwrap();
        assert_eq!((fine.host.as_str(), fine.port, fine.prefix.as_str()), ("my-host.example.test", 8080, "/x/y"));
    }

    #[test]
    fn no_request_asks_for_a_proxy_or_sends_a_sign_in() {
        // Every host gets the same: the real server, the local stand-in, and any other.
        for url in ["https://ntfy.sh", "http://127.0.0.1:5178/dev-ntfy", "http://example.test:8080/x"] {
            let base = parse_base(url).unwrap();
            let settings = settings(&base);
            assert_eq!(settings.access, WINHTTP_ACCESS_TYPE_NO_PROXY, "{url}");
            assert_eq!(settings.access.0, 1, "{url}: Windows' number for no proxy");
            assert_eq!(settings.autologon, WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH, "{url}");
            assert_eq!(settings.autologon, 2, "{url}: Windows' number for never sending a sign-in");
            assert!(settings.redirects_off, "{url}");
            assert!(settings.sign_in_handling_off, "{url}");
            assert_eq!(features_off(&settings), WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_AUTHENTICATION, "{url}");
        }
        // The request is opened with these settings and no other: the code before the tests names
        // no other kind of proxy, and hands Windows the settings' own values.
        let source = include_str!("ntfy.rs");
        let code = &source[..source.find("#[cfg(test)]").expect("the tests")];
        for other in ["AUTOMATIC_PROXY", "DEFAULT_PROXY", "NAMED_PROXY", "WINHTTP_OPTION_PROXY", "AUTOLOGON_SECURITY_LEVEL_LOW", "AUTOLOGON_SECURITY_LEVEL_MEDIUM"] {
            assert!(!code.contains(other), "{other}");
        }
        assert_eq!(code.matches("WinHttpOpen(").count(), 1);
        assert!(code.contains("WinHttpOpen(PCWSTR(agent.as_ptr()), settings.access,"));
        assert!(code.contains("WINHTTP_OPTION_AUTOLOGON_POLICY, Some(&policy)"));
        assert!(code.contains("let policy = settings.autologon.to_ne_bytes();"));
        assert_eq!(code.matches("let settings = settings(base);").count(), 1);
        // Redirects and WinHTTP's own sign-in handling are turned off in one place, for every request.
        assert_eq!(code.matches("WINHTTP_OPTION_DISABLE_FEATURE, Some(&feature)").count(), 1);
        assert!(code.contains("let off = features_off(&settings);"));
        assert!(!code.contains("#[cfg(feature = \"dev\")]\nuse windows"), "the sign-in switch is in every build");
    }

    #[test]
    fn channel_names_are_checked() {
        let longest = "x".repeat(64);
        for good in ["a", "A_b-9", "rws-devUp00000000000000000", "rws-AbCdEfGhIjKlMnOpQrSt_-", longest.as_str()] {
            assert_eq!(Channel::new(good).map(|channel| channel.as_str().to_string()), Some(good.to_string()), "{good}");
        }
        let too_long = "x".repeat(65);
        for bad in [
            "",
            too_long.as_str(),
            "a.b",
            "..",
            "a/b",
            "a b",
            "a?b",
            "a#b",
            "a%20b",
            "a+b",
            "a=b",
            "a&b",
            "ab\n",
            "a\0b",
            "\u{e9}t\u{e9}",
        ] {
            assert_eq!(Channel::new(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn since_is_seconds_1_to_9999() {
        assert_eq!(Since::seconds(0), None);
        assert_eq!(Since::seconds(1).map(|since| since.to_string()), Some("1s".to_string()));
        assert_eq!(Since::seconds(30), Some(CATCH_UP));
        assert_eq!(CATCH_UP.to_string(), "30s");
        assert_eq!(Since::seconds(9999).map(|since| since.to_string()), Some("9999s".to_string()));
        assert_eq!(Since::seconds(10_000), None);
        assert_eq!(Since::seconds(u16::MAX), None);
    }

    #[test]
    fn the_paths_take_checked_names() {
        let dev = parse_base("http://127.0.0.1:5178/dev-ntfy").unwrap();
        let down = Channel::new("rws-proof-down").unwrap();
        let up = Channel::new("rws-proof-up").unwrap();
        assert_eq!(dev.publish_path(&down), "/dev-ntfy/rws-proof-down");
        assert_eq!(dev.stream_path(&up, None), "/dev-ntfy/rws-proof-up/json");
        assert_eq!(dev.stream_path(&up, Some(CATCH_UP)), "/dev-ntfy/rws-proof-up/json?since=30s");
        assert_eq!(dev.stream_path(&up, Since::seconds(9999)), "/dev-ntfy/rws-proof-up/json?since=9999s");
        let real = parse_base("https://ntfy.sh").unwrap();
        assert_eq!(real.stream_path(&Channel::new("abc").unwrap(), None), "/abc/json");
        assert_eq!(real.publish_path(&Channel::new("abc").unwrap()), "/abc");
        // A name that would reach another path, or add to the query, never becomes a Channel.
        for bad in ["abc/json", "abc?since=all", "../abc", "abc#x"] {
            assert_eq!(Channel::new(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_429_body_tells_daily_from_rate() {
        // ntfy's two 429 bodies: 42908 is the daily message quota, 42901 too many at once.
        assert_eq!(kind_of_429(r#"{"code":42908,"http":429,"error":"limit reached: daily message quota reached"}"#), LimitKind::Daily);
        assert_eq!(kind_of_429(r#"{"code":42901,"http":429,"error":"limit reached: too many requests"}"#), LimitKind::Rate);
        assert_eq!(kind_of_429(" {\"code\": 42908}\n"), LimitKind::Daily);
        // Numbers compare as JavaScript compares them, as logic.js does.
        assert_eq!(kind_of_429(r#"{"code":42908.0}"#), LimitKind::Daily);
        // Anything else is the short-term limit, also a body that is missing or broken.
        for other in [
            "",
            "not json",
            "null",
            "42908",
            "[42908]",
            r#"{"code":"42908"}"#,
            r#"{"code":42908.5}"#,
            r#"{"error":"limit reached"}"#,
            r#"{"code":42908} trailing"#,
            r#"{"http":429,"detail":{"code":42908}}"#,
        ] {
            assert_eq!(kind_of_429(other), LimitKind::Rate, "{other}");
        }
    }

    #[test]
    fn completed_lines_count_dropped_ones_too() {
        let mut splitter = LineSplitter::default();
        assert_eq!(splitter.completed(), 0);
        // A kept line, then an empty one that is dropped: both ended.
        assert_eq!(splitter.push(b"a\n\r\n"), ["a"]);
        assert_eq!(splitter.completed(), 2);
        // A line too long to keep still ends, and counts.
        assert_eq!(splitter.push(&vec![b'x'; MAX_LINE + 1]), Vec::<String>::new());
        assert_eq!(splitter.completed(), 2);
        assert_eq!(splitter.push(b"\n"), Vec::<String>::new());
        assert_eq!(splitter.completed(), 3);
        // Bytes without a line end are not a line yet.
        assert_eq!(splitter.push(b"{\"event\":\"keepalive\""), Vec::<String>::new());
        assert_eq!(splitter.completed(), 3);
        assert_eq!(splitter.push(b"}\n\n\n"), ["{\"event\":\"keepalive\"}"]);
        assert_eq!(splitter.completed(), 6);
    }

    #[test]
    fn lines_are_cut_whole_or_in_pieces() {
        let mut splitter = LineSplitter::default();
        assert_eq!(splitter.push(b"a\nbc\n"), ["a", "bc"]);
        assert_eq!(splitter.push(b"{\"x\":"), Vec::<String>::new());
        assert_eq!(splitter.push(b"1}\n{\"y\""), ["{\"x\":1}"]);
        assert_eq!(splitter.push(b":2}\n"), ["{\"y\":2}"]);
    }

    #[test]
    fn line_ends_and_empty_lines_are_dropped() {
        let mut splitter = LineSplitter::default();
        assert_eq!(splitter.push(b"a\r\n\r\n\nb\r\n"), ["a", "b"]);
    }

    #[test]
    fn a_character_split_across_pieces_survives() {
        let mut splitter = LineSplitter::default();
        assert_eq!(splitter.push(&[b'a', 0xC3]), Vec::<String>::new());
        assert_eq!(splitter.push(&[0xA9, b'\n']), ["a\u{e9}"]);
    }

    #[test]
    fn a_line_that_is_too_long_is_dropped() {
        let mut splitter = LineSplitter::default();
        assert_eq!(splitter.push(&vec![b'x'; MAX_LINE + 10]), Vec::<String>::new());
        assert_eq!(splitter.push(b"\nok\n"), ["ok"]);
    }

    #[test]
    fn a_line_at_the_limit_is_kept_and_a_longer_one_in_pieces_is_dropped() {
        let mut splitter = LineSplitter::default();
        let mut at_the_limit = vec![b'x'; MAX_LINE];
        at_the_limit.push(b'\n');
        assert_eq!(splitter.push(&at_the_limit).len(), 1);
        assert_eq!(splitter.push(&vec![b'x'; MAX_LINE]), Vec::<String>::new());
        assert_eq!(splitter.push(b"x"), Vec::<String>::new());
        assert_eq!(splitter.push(b"\nok\n"), ["ok"]);
    }

    #[test]
    fn feed_tells_of_every_line_before_its_messages() {
        let mut splitter = LineSplitter::default();
        let seen = RefCell::new(Vec::new());
        let mut feed = |bytes: &[u8]| {
            splitter.feed(bytes, &mut || seen.borrow_mut().push("line".to_string()), &mut |message| {
                seen.borrow_mut().push(message)
            })
        };
        feed(b"{\"event\":\"open\"}\n\n{\"event\":\"message\",\"message\":\"hi\"}\n{\"event\":\"mess");
        assert_eq!(*seen.borrow(), ["line", "line", "line", "hi"]);
        seen.borrow_mut().clear();
        feed(b"age\",\"message\":\"two\"}\n");
        assert_eq!(*seen.borrow(), ["line", "two"]);
    }

    #[test]
    fn a_stream_cancelled_first_never_starts() {
        assert!(!Canceller::default().is_cancelled());
        let cancel = Canceller::default();
        let clone = cancel.clone();
        clone.cancel();
        assert!(cancel.is_cancelled());
        // The cancel is seen before the request goes out, so nothing is sent and no
        // server is needed: nothing listens on this port.
        let base = parse_base("http://127.0.0.1:9/nowhere").unwrap();
        let channel = Channel::new("rws-test-never").unwrap();
        let mut lines = 0;
        let result = subscribe(&base, &channel, None, &cancel, &mut || lines += 1, &mut |_| {});
        assert_eq!(result, Err(NtfyError::Cancelled));
        assert_eq!(lines, 0);
    }

    #[test]
    fn only_message_lines_give_a_message() {
        assert_eq!(message_of(r#"{"id":"dev1","time":1,"event":"open","topic":"t"}"#), None);
        assert_eq!(message_of(r#"{"id":"dev2","time":1,"event":"keepalive","topic":"t"}"#), None);
        assert_eq!(
            message_of(r#"{"id":"dev3","time":1,"event":"message","topic":"t","message":"{\"y\":\"start\"}"}"#),
            Some(r#"{"y":"start"}"#.to_string())
        );
        for bad in ["", "not json", r#"{"event":"message"}"#, r#"{"event":"message","message":5}"#] {
            assert_eq!(message_of(bad), None, "{bad}");
        }
    }

    /// The local server (wake/tools/serve-app.mjs), which the ignored tests need.
    const LOCAL: &str = "http://127.0.0.1:5178/dev-ntfy";

    /// A channel of this test run's own.
    fn test_channel(name: &str) -> Channel {
        Channel::new(&format!("rws-test-{name}-{}", std::process::id())).unwrap()
    }

    /// Runs `subscribe` on a thread of its own. The first receiver hears of each line,
    /// the second gets what `subscribe` returned.
    fn subscribe_aside(channel: Channel, cancel: Canceller) -> (Receiver<()>, Receiver<Result<(), NtfyError>>) {
        let base = parse_base(LOCAL).unwrap();
        let (line, lines) = mpsc::channel();
        let (end, ended) = mpsc::channel();
        thread::spawn(move || {
            let mut on_line = || {
                let _ = line.send(());
            };
            let result = subscribe(&base, &channel, None, &cancel, &mut on_line, &mut |_| {});
            let _ = end.send(result);
        });
        (lines, ended)
    }

    /// Needs the local server on 127.0.0.1:5178.
    #[test]
    #[ignore]
    fn a_published_message_comes_back_on_the_stream() {
        let base = parse_base(LOCAL).unwrap();
        let channel = test_channel("echo");
        let body = r#"{"y":"ping"}"#;
        publish(&base, &channel, body).expect("publish");
        let cancel = Canceller::default();
        let mut got = None;
        // Cancelled from inside the callback: the stream ends before its next read.
        let result = subscribe(&base, &channel, Some(CATCH_UP), &cancel, &mut || {}, &mut |message| {
            got = Some(message);
            cancel.cancel();
        });
        assert_eq!(result, Err(NtfyError::Cancelled));
        assert_eq!(got.as_deref(), Some(body));
    }

    /// Needs the local server on 127.0.0.1:5178.
    #[test]
    #[ignore]
    fn a_quiet_subscription_is_cancelled_within_a_second() {
        let cancel = Canceller::default();
        let (lines, ended) = subscribe_aside(test_channel("quiet"), cancel.clone());
        // The open line: the stream is up, and the reader waits in WinHTTP for more.
        lines.recv_timeout(Duration::from_secs(5)).expect("the open line");
        thread::sleep(Duration::from_millis(300));
        let asked = Instant::now();
        cancel.cancel();
        let result = ended.recv_timeout(Duration::from_secs(1)).expect("the stream ended within a second");
        assert_eq!(result, Err(NtfyError::Cancelled));
        assert!(cancel.is_cancelled());
        assert!(asked.elapsed() < Duration::from_secs(1));
    }

    /// Needs the local server on 127.0.0.1:5178. A cancel can come before the request
    /// is made, while it connects, while it waits for the answer or for a line, or
    /// between two calls; each must end the stream as `Cancelled`, at once.
    #[test]
    #[ignore]
    fn cancel_at_random_moments_never_crashes() {
        let channel = test_channel("random");
        // xorshift: made-up waits without a library, the same ones each run.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for round in 0..200 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let wait = Duration::from_micros(seed % 40_000);
            let cancel = Canceller::default();
            let (lines, ended) = subscribe_aside(channel.clone(), cancel.clone());
            // Every fourth round waits for the stream to be up first.
            if round % 4 == 0 {
                lines.recv_timeout(Duration::from_secs(5)).expect("the open line");
            }
            thread::sleep(wait);
            cancel.cancel();
            let result = ended.recv_timeout(Duration::from_secs(1));
            assert_eq!(result, Ok(Err(NtfyError::Cancelled)), "round {round}, after {wait:?}");
        }
    }

    /// Needs the local server too. ntfy's limit for a message is 4,096 bytes.
    #[test]
    #[ignore]
    fn a_message_over_the_limit_is_refused() {
        let base = parse_base(LOCAL).unwrap();
        let channel = Channel::new("rws-test-big").unwrap();
        assert_eq!(publish(&base, &channel, &"x".repeat(5000)), Err(NtfyError::Status(413)));
    }

    /// Needs the local server too. The body of an answer that isn't 200 (a 429's tells
    /// which limit it is) is read only as far as asked, and the rest can follow.
    #[test]
    #[ignore]
    fn an_error_body_is_read_up_to_the_limit() {
        let base = parse_base(LOCAL).unwrap();
        // The stand-in answers 404 "Not found" to a path with too many parts.
        let exchange = Exchange::open(&base, "GET", "/dev-ntfy/x/y/z", PUBLISH_TIMES, None).unwrap();
        // SAFETY: the request is open; no headers and no body.
        unsafe { WinHttpSendRequest(exchange.request.0, None, None, 0, 0, 0) }.unwrap();
        assert_eq!(exchange.answer(), Err(NtfyError::Status(404)));
        assert_eq!(exchange.body(4), Ok(b"Not ".to_vec()));
        assert_eq!(exchange.body(ERROR_BODY_MOST), Ok(b"found".to_vec()));
        assert_eq!(exchange.body(ERROR_BODY_MOST), Ok(Vec::new()));
    }

    /// The variable that lets the one check reach the real ntfy.sh. Only `screen.ps1
    /// ntfycheck` sets it, and only for its one call.
    const REAL_NTFY: &str = "RIGWAKE_REAL_NTFY";

    /// The check may reach the real ntfy.sh only when the variable is exactly "1".
    fn real_ntfy_allowed(value: Option<&str>) -> bool {
        value == Some("1")
    }

    /// A fresh throwaway channel, made the way a pairing's are: `rws-` and 16 random bytes
    /// as base64url, 22 characters.
    fn throwaway_channel() -> Channel {
        let mut bytes = [0u8; 16];
        crate::crypto::random(&mut bytes).expect("random bytes");
        Channel::new(&format!("rws-{}", crate::base64::encode_url(&bytes))).expect("a channel name")
    }

    /// What a stream running aside hears, in order.
    enum Got {
        Line,
        Message(String),
    }

    /// Runs `subscribe` on a thread of its own. The first receiver hears each line and each
    /// message, in order; the second gets what `subscribe` returned.
    fn stream_aside(
        base: &Base,
        channel: &Channel,
        since: Option<Since>,
        cancel: &Canceller,
    ) -> (Receiver<Got>, Receiver<Result<(), NtfyError>>) {
        let (base, channel, cancel) = (base.clone(), channel.clone(), cancel.clone());
        let (got, getting) = mpsc::channel();
        let (end, ended) = mpsc::channel();
        thread::spawn(move || {
            let line = got.clone();
            let mut on_line = || {
                let _ = line.send(Got::Line);
            };
            let mut on_message = |message| {
                let _ = got.send(Got::Message(message));
            };
            let result = subscribe(&base, &channel, since, &cancel, &mut on_line, &mut on_message);
            let _ = end.send(result);
        });
        (getting, ended)
    }

    /// How far back the real check's second channel looks: well past the longest the steps
    /// before it can take, so message 2 is caught up however slow the run was.
    const LOOK_BACK_SECONDS: u16 = 600;

    /// Why nothing came, when the stream is still up and only the wait ran out.
    const STILL_UP: &str = "nothing within the wait; the stream is still up";

    /// Why nothing came: what `subscribe` ended with, if it has ended. It sends its result
    /// before the stream's senders go, so once they have gone the result is there.
    fn why_nothing(ended: &Receiver<Result<(), NtfyError>>) -> String {
        match ended.try_recv() {
            Ok(result) => format!("the stream ended with {result:?}"),
            Err(TryRecvError::Empty) => STILL_UP.to_string(),
            Err(TryRecvError::Disconnected) => "the stream's thread ended without a result".to_string(),
        }
    }

    /// Waits up to `most` for the stream's first line, which says it is up. Else says why not.
    fn first_line(getting: &Receiver<Got>, ended: &Receiver<Result<(), NtfyError>>, most: Duration) -> Result<(), String> {
        match getting.recv_timeout(most) {
            Ok(Got::Line) => Ok(()),
            Ok(Got::Message(message)) => Err(format!("a message before the first line: {message:?}")),
            Err(_) => Err(why_nothing(ended)),
        }
    }

    /// The stream's next message within `most`, past any lines. Else says why none came.
    fn next_message(
        getting: &Receiver<Got>,
        ended: &Receiver<Result<(), NtfyError>>,
        most: Duration,
    ) -> Result<String, String> {
        let until = Instant::now() + most;
        loop {
            match getting.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Got::Message(message)) => return Ok(message),
                Ok(Got::Line) => {}
                Err(_) => return Err(why_nothing(ended)),
            }
        }
    }

    /// Drops the stream's connection: it ends as `Cancelled`, at once.
    fn drop_stream(cancel: &Canceller, ended: &Receiver<Result<(), NtfyError>>) {
        cancel.cancel();
        assert_eq!(ended.recv_timeout(Duration::from_secs(2)), Ok(Err(NtfyError::Cancelled)));
    }

    /// The one check of this client against the real ntfy.sh ("Testing" in the spec): the
    /// installed build's server, two fresh throwaway channels, and no pairing, session or
    /// video. Three messages are published and four seen. It prints how long the first
    /// request took (no proxy is looked for) and how long each
    /// message took to be seen. Ignored, and skipped as well unless RIGWAKE_REAL_NTFY is
    /// "1": only `screen.ps1 ntfycheck` runs it, with the owner there.
    #[test]
    #[ignore]
    fn the_client_works_against_the_real_ntfy() {
        if !real_ntfy_allowed(std::env::var(REAL_NTFY).ok().as_deref()) {
            println!("skipped: this check reaches the real ntfy.sh, and only screen.ps1 ntfycheck runs it");
            return;
        }
        let base = parse_base(crate::app::NTFY).expect("the installed build's server");
        let (first, second) = (throwaway_channel(), throwaway_channel());
        let wait = Duration::from_secs(20);
        let (one, two, three) = ("rigwake ntfy check 1", "rigwake ntfy check 2", "rigwake ntfy check 3");

        // The first request: the stream on the first channel. Windows looks for a proxy first.
        let cancel = Canceller::default();
        let asked = Instant::now();
        let (getting, ended) = stream_aside(&base, &first, None, &cancel);
        first_line(&getting, &ended, Duration::from_secs(60)).expect("the stream's first line");
        println!("first request, to the stream's first line: {} ms", asked.elapsed().as_millis());

        // A message published on it comes on the stream.
        let sent_one = Instant::now();
        publish(&base, &first, one).expect("message 1 published");
        println!("message 1 published in {} ms", sent_one.elapsed().as_millis());
        assert_eq!(next_message(&getting, &ended, wait).as_deref(), Ok(one));
        println!("message 1 seen {} ms after its publish began", sent_one.elapsed().as_millis());

        // A message on the second channel doesn't.
        let sent_two = Instant::now();
        publish(&base, &second, two).expect("message 2 published");
        println!("message 2 published in {} ms", sent_two.elapsed().as_millis());
        assert_eq!(next_message(&getting, &ended, Duration::from_secs(2)), Err(STILL_UP.to_string()), "the other channel's message");

        // The connection drops, and a message is published while nothing listens.
        drop_stream(&cancel, &ended);
        let sent_three = Instant::now();
        publish(&base, &first, three).expect("message 3 published");
        println!("message 3 published in {} ms, while not subscribed", sent_three.elapsed().as_millis());

        // Subscribed again with `since`, as the helper does: it catches up, in order.
        let cancel = Canceller::default();
        let asked = Instant::now();
        let (getting, ended) = stream_aside(&base, &first, Some(CATCH_UP), &cancel);
        first_line(&getting, &ended, wait).expect("the second stream's first line");
        println!("second request, to the stream's first line: {} ms", asked.elapsed().as_millis());
        let mut caught = Vec::new();
        while caught.last().map(String::as_str) != Some(three) {
            let message = next_message(&getting, &ended, wait).expect("message 3, caught up");
            println!("caught up \"{message}\" {} ms after subscribing again", asked.elapsed().as_millis());
            caught.push(message);
        }
        // Message 1 is inside the 30 s too, unless the steps above were slow.
        if sent_one.elapsed() < Duration::from_secs(25) {
            assert_eq!(caught, [one, three]);
        } else {
            assert!(!caught.iter().any(|message| message == two), "{caught:?}");
        }
        drop_stream(&cancel, &ended);

        // The second channel, never subscribed before, catches up its own message alone.
        // Message 2 may be older than the helper's 30 s by now on a slow run, so this one
        // stream looks back further: the step checks the channel, not the window.
        let cancel = Canceller::default();
        let asked = Instant::now();
        println!("message 2 is {} s old", sent_two.elapsed().as_secs());
        let (getting, ended) = stream_aside(&base, &second, Since::seconds(LOOK_BACK_SECONDS), &cancel);
        assert_eq!(next_message(&getting, &ended, wait).as_deref(), Ok(two));
        println!("caught up \"{two}\" {} ms after subscribing to the second channel", asked.elapsed().as_millis());
        assert_eq!(next_message(&getting, &ended, Duration::from_secs(2)), Err(STILL_UP.to_string()), "only its own message");
        drop_stream(&cancel, &ended);
        println!("done: 3 messages published, 4 seen");
    }

    /// A stream aside that has ended with `result` before its first line.
    fn ended_aside(result: Result<(), NtfyError>) -> (Receiver<Got>, Receiver<Result<(), NtfyError>>) {
        let (got, getting) = mpsc::channel();
        let (end, ended) = mpsc::channel();
        end.send(result).expect("the result kept");
        drop((got, end));
        (getting, ended)
    }

    #[test]
    fn the_real_ntfy_check_says_why_a_stream_failed() {
        let (getting, ended) = ended_aside(Err(NtfyError::Status(503)));
        let why = first_line(&getting, &ended, Duration::from_secs(1)).expect_err("no first line");
        assert!(why.contains("Status(503)"), "{why}");

        let (getting, ended) = ended_aside(Err(NtfyError::Network("the proxy search failed".into())));
        let why = next_message(&getting, &ended, Duration::from_secs(1)).expect_err("no message");
        assert!(why.contains("the proxy search failed"), "{why}");

        // A stream still up that hears nothing within the wait says so.
        let (got, getting) = mpsc::channel();
        let (end, ended) = mpsc::channel::<Result<(), NtfyError>>();
        assert_eq!(next_message(&getting, &ended, Duration::from_millis(50)), Err(STILL_UP.to_string()));
        assert_eq!(first_line(&getting, &ended, Duration::from_millis(50)), Err(STILL_UP.to_string()));
        drop((got, end));

        // The second channel's look back is a real `since`, so its stream catches up.
        assert!(Since::seconds(LOOK_BACK_SECONDS).is_some());
    }

    #[test]
    fn only_exactly_1_lets_the_check_reach_the_real_ntfy() {
        assert!(real_ntfy_allowed(Some("1")));
        for other in [None, Some(""), Some("0"), Some("true"), Some("yes"), Some(" 1"), Some("1 "), Some("11")] {
            assert!(!real_ntfy_allowed(other), "{other:?}");
        }
    }

    #[test]
    fn throwaway_channels_are_fresh_pairing_names() {
        let (first, second) = (throwaway_channel(), throwaway_channel());
        assert_ne!(first, second);
        for channel in [&first, &second] {
            assert!(channel.as_str().starts_with("rws-") && channel.as_str().len() == 26, "{channel:?}");
        }
        // The helper's own pairing check takes them as `u` and `d`.
        let text = crate::json::object(&[
            ("v", 1.into()),
            ("k", crate::base64::encode_url(&[0u8; 32]).into()),
            ("u", first.as_str().into()),
            ("d", second.as_str().into()),
        ]);
        let code = format!("{}{}", crate::pairing::PREFIX, crate::base64::encode_url(text.as_bytes()));
        let pairing = crate::pairing::parse_code(&code).expect("a pairing with the two names");
        assert_eq!((&pairing.up, &pairing.down), (&first, &second));
    }
}
