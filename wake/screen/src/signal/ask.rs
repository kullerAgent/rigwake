#![cfg(any(feature = "dev", feature = "inject"))]
//! Stage 3, the silent port way: the one request for the PC's outside address (the design's "The
//! PC's outside address", rule S7; plan reading 11). One POST through `ntfy.rs`'s own request
//! maker, with its careful settings as they are: no proxy looked for, no sign-in sent, no redirect
//! followed. 2 s in all, one try, at most 128 bytes of the answer read. Every decision about the
//! answer is `link/outside.rs`'s.
//!
//! From step 2 (the plan's readings 3 and 4) it is in both programs that run (the file's first
//! line). The installed build asks only the site's own function, by `https` at one fixed host,
//! `SITE_OUTSIDE`; no file and no message can change it (S7). The development build asks only the
//! stand-in on the local server, at 127.0.0.1 (rule 15). Its answer goes back to the session thread
//! as a note: the ask runs on a thread of its own.
//!
//! The site's host is written nowhere in the code. The installed build reads it as it is compiled,
//! from the one file beside the crate that git does not keep (`SITE_TEXT`), which RigWake Setup's
//! build reads too. A build without that file, or with a text that is not one plain `https`
//! address of a host, is not made. Once built, the host is as fixed as a written one.

use std::io;
use std::net::Ipv4Addr;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::link::outside::{ANSWER_MOST, Number, OutsideRule, Why, read_answer, request_body};
use crate::signal::ntfy::{self, Base, Canceller, NtfyError};

/// The site's address, as the one file holds it (its form: `site_len`). The installed build reads
/// the builder's own file, beside the crate, as it is compiled; with no such file it is not made.
/// RigWake Setup's build reads the same file, so the site the phone loads is the one that tells the
/// PC its address.
#[cfg(feature = "inject")]
const SITE_TEXT: &str = include_str!("../../../site-address.txt");
/// Every other build, the development one and the tests: a stand-in at a name no one can hold, so
/// they are made with no such file. Neither of them asks it: the development build asks the local
/// server alone.
#[cfg(not(feature = "inject"))]
const SITE_TEXT: &str = "https://rigwake.invalid";

/// How every address starts: `https`, and nothing before it.
const SITE_HEAD: &[u8] = b"https://";
/// The longest host name, and the longest of its labels.
const HOST_MOST: usize = 253;
const LABEL_MOST: usize = 63;

/// The length of the address in the file's text, or none when the text is not of the form:
/// `https://`, a host name, at most one line end, and nothing else. The host is two or more labels
/// with a dot between; each is small letters, digits and hyphens, with no hyphen first or last;
/// the last one starts with a letter, so no number address passes. So no path, no query, no user,
/// no port and no second line can be in it. A list of what may be there, not of what may not.
const fn site_len(text: &[u8]) -> Option<usize> {
    let mut end = text.len();
    if end > 0 && text[end - 1] == b'\n' {
        end -= 1;
        if end > 0 && text[end - 1] == b'\r' {
            end -= 1;
        }
    }
    if end <= SITE_HEAD.len() || end - SITE_HEAD.len() > HOST_MOST {
        return None;
    }
    let mut at = 0;
    while at < SITE_HEAD.len() {
        if text[at] != SITE_HEAD[at] {
            return None;
        }
        at += 1;
    }
    let (mut labels, mut start, mut letter_first) = (0, at, false);
    loop {
        if at == end || text[at] == b'.' {
            if at == start || at - start > LABEL_MOST || text[start] == b'-' || text[at - 1] == b'-' {
                return None;
            }
            letter_first = text[start].is_ascii_lowercase();
            labels += 1;
            if at == end {
                break;
            }
            start = at + 1;
        } else if !(text[at].is_ascii_lowercase() || text[at].is_ascii_digit() || text[at] == b'-') {
            return None;
        }
        at += 1;
    }
    if labels < 2 || !letter_first {
        return None;
    }
    Some(end)
}

/// The site's function, after the address.
const SITE_PATH: &str = "/api/outside";
/// The address's length in the file's text. A text that is not of the form stops the build here.
const SITE_LEN: usize = match site_len(SITE_TEXT.as_bytes()) {
    Some(len) => len,
    None => panic!("wake/site-address.txt must hold one line like https://your-site.example and nothing else"),
};
/// The address and the function's path, put together as the build is made.
const SITE_BYTES: [u8; SITE_LEN + SITE_PATH.len()] = {
    let (site, path) = (SITE_TEXT.as_bytes(), SITE_PATH.as_bytes());
    let mut bytes = [0; SITE_LEN + SITE_PATH.len()];
    let mut at = 0;
    while at < bytes.len() {
        bytes[at] = if at < SITE_LEN { site[at] } else { path[at - SITE_LEN] };
        at += 1;
    }
    bytes
};

/// The installed build's one outside address: the site's own function, by `https` only, at the
/// site's host and its usual port. A constant: nothing read as the program runs is part of it.
pub const SITE_OUTSIDE: &str = match std::str::from_utf8(&SITE_BYTES) {
    Ok(address) => address,
    Err(_) => panic!("the site's address is plain ASCII, so this can't be"),
};

/// The development build's one outside host: the stand-in for the site's function, on the local
/// server.
#[cfg(feature = "dev")]
pub const DEV_OUTSIDE: &str = "http://127.0.0.1:5178/dev-outside";

/// The whole ask, from the first step to the last byte read.
pub const ASK_WAIT: Duration = Duration::from_secs(2);

/// One POST of a fresh number's body to `base`, and the answer's body, at most `ANSWER_MOST` bytes
/// of it; or why not. Past `ASK_WAIT` the request is ended and the ask is a timeout.
pub fn ask(base: &Base, number: &Number) -> Result<Vec<u8>, Why> {
    let cancel = Canceller::default();
    let (done, finished) = mpsc::channel();
    let (base, number, request) = (base.clone(), number.clone(), cancel.clone());
    // The request on a thread of its own, so the wait for it can end at 2 s whatever WinHTTP is
    // doing: the cancel closes the request, which ends its call at once.
    let spawned = thread::Builder::new().name("outside-request".into()).spawn(move || {
        let _ = done.send(ntfy::post_text(&base, &request_body(&number), ANSWER_MOST, &request));
    });
    if spawned.is_err() {
        return Err(Why::Network);
    }
    match finished.recv_timeout(ASK_WAIT) {
        Ok(answered) => answered.map_err(why_of),
        Err(_) => {
            cancel.cancel();
            Err(Why::Timeout)
        }
    }
}

/// What a failed request is, as the `outside` line says it.
fn why_of(error: NtfyError) -> Why {
    match error {
        // Only the wait's own end cancels it.
        NtfyError::Cancelled => Why::Timeout,
        NtfyError::Network(_) => Why::Network,
        NtfyError::Status(_) | NtfyError::Limited(_) => Why::Status,
    }
}

/// The whole ask: a fresh number, the request, the strict read by `rule`. With no random bytes no
/// request is made, and the ask fails as the network.
pub fn ask_and_read(base: &Base, rule: OutsideRule) -> Result<Ipv4Addr, Why> {
    let number = Number::fresh().map_err(|_| Why::Network)?;
    let body = ask(base, &number)?;
    read_answer(&body, &number, rule)
}

/// Runs the whole ask on a thread of its own, and hands `answer` what it gave. The thread's start
/// failing is the caller's to answer.
pub fn ask_aside(base: Base, rule: OutsideRule, answer: impl FnOnce(Result<Ipv4Addr, Why>) + Send + 'static) -> io::Result<()> {
    thread::Builder::new().name("outside".into()).spawn(move || answer(ask_and_read(&base, rule))).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, Sender};
    use std::thread::JoinHandle;
    use std::time::Instant;

    use crate::signal::ntfy::parse_base;

    /// What the stand-in does with a request it heard.
    enum Reply {
        /// Answers with these bytes, and reads on for a further request on the same connection.
        Bytes(Vec<u8>),
        /// Answers nothing, and keeps the connection open until it stops.
        Hold,
        /// Closes the connection at once.
        Close,
    }

    /// A stand-in for the site's function that the test starts itself: 127.0.0.1 only, on a port
    /// Windows picks, for at most 10 s. It tells each request it heard, whole.
    struct StandIn {
        base: Base,
        heard: Receiver<Vec<u8>>,
        done: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl StandIn {
        fn start(reply: impl Fn(&[u8]) -> Reply + Send + 'static) -> StandIn {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a loopback port");
            listener.set_nonblocking(true).expect("not blocking");
            let port = listener.local_addr().expect("its port").port();
            let base = parse_base(&format!("http://127.0.0.1:{port}/dev-outside")).expect("a base");
            let (tell, heard) = mpsc::channel();
            let done = Arc::new(AtomicBool::new(false));
            let stop = Arc::clone(&done);
            let thread = thread::spawn(move || {
                let until = Instant::now() + Duration::from_secs(10);
                let mut held = Vec::new();
                while !stop.load(Ordering::Acquire) && Instant::now() < until {
                    match listener.accept() {
                        Ok((stream, _)) => serve(stream, &reply, &tell, &mut held),
                        Err(_) => thread::sleep(Duration::from_millis(5)),
                    }
                }
            });
            StandIn { base, heard, done, thread: Some(thread) }
        }

        /// Stops it, and gives every request it heard.
        fn stop(mut self) -> Vec<Vec<u8>> {
            self.done.store(true, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            self.heard.try_iter().collect()
        }
    }

    fn serve(mut stream: TcpStream, reply: &dyn Fn(&[u8]) -> Reply, tell: &Sender<Vec<u8>>, held: &mut Vec<TcpStream>) {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        while let Some(request) = read_request(&mut stream) {
            let _ = tell.send(request.clone());
            match reply(&request) {
                Reply::Bytes(bytes) => {
                    if stream.write_all(&bytes).is_err() {
                        return;
                    }
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                }
                Reply::Hold => {
                    held.push(stream);
                    return;
                }
                Reply::Close => return,
            }
        }
    }

    /// One request: its head, and as many bytes of body as its Content-Length says.
    fn read_request(stream: &mut TcpStream) -> Option<Vec<u8>> {
        let mut request = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            if let Some(end) = request.windows(4).position(|four| four == b"\r\n\r\n") {
                let length = header(&request[..end], "content-length").and_then(|value| value.parse::<usize>().ok()).unwrap_or(0);
                if request.len() >= end + 4 + length {
                    request.truncate(end + 4 + length);
                    return Some(request);
                }
            }
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return None,
                Ok(read) => request.extend_from_slice(&chunk[..read]),
            }
        }
    }

    /// The value of the header `name` (any case) in a request's head.
    fn header(head: &[u8], name: &str) -> Option<String> {
        let head = String::from_utf8_lossy(head);
        head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim().to_string())
        })
    }

    /// The request's body.
    fn body_of(request: &[u8]) -> &[u8] {
        let end = request.windows(4).position(|four| four == b"\r\n\r\n").expect("a head");
        &request[end + 4..]
    }

    /// An answer with this status, these headers, and this body.
    fn http(status: &str, headers: &[&str], body: &str) -> Vec<u8> {
        let mut answer = format!("HTTP/1.1 {status}\r\n");
        for line in headers {
            answer.push_str(line);
            answer.push_str("\r\n");
        }
        answer.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
        answer.into_bytes()
    }

    /// The function's answer to the request: its number echoed, as given by `number`, and `ip`.
    fn answering(ip: &'static str, number: fn(&str) -> String) -> impl Fn(&[u8]) -> Reply {
        move |request| {
            let body = String::from_utf8_lossy(body_of(request)).into_owned();
            let n = body.get(6..38).unwrap_or("").to_string();
            let json = format!("{{\"n\":\"{}\",\"ip\":\"{ip}\"}}", number(&n));
            Reply::Bytes(http("200 OK", &["Cache-Control: no-store", "Content-Type: application/json"], &json))
        }
    }

    fn same(n: &str) -> String {
        n.to_string()
    }

    /// The stand-in's "number" mode: every letter moved by one.
    fn moved(n: &str) -> String {
        n.chars().map(|letter| match letter {
            '9' => 'a',
            'f' => '0',
            other => char::from(other as u8 + 1),
        }).collect()
    }

    /// The code above the tests.
    fn code() -> &'static str {
        let text = include_str!("ask.rs");
        &text[..text.find("#[cfg(test)]").expect("the tests")]
    }

    #[test]
    fn the_ask_uses_no_proxy_no_sign_in_no_redirect_and_2_s() {
        // It goes through ntfy.rs's one request maker, whose settings are the careful ones
        // (`no_request_asks_for_a_proxy_or_sends_a_sign_in`), and names no WinHTTP call of its own.
        let code = code();
        assert!(!code.contains("WinHttp") && !code.contains("PROXY") && !code.contains("AUTOLOGON"), "a WinHTTP name of its own");
        assert_eq!(code.matches("ntfy::post_text(").count(), 1);
        assert!(code.contains("ntfy::post_text(&base, &request_body(&number), ANSWER_MOST, &request)"));
        let ntfy = include_str!("ntfy.rs");
        let ntfy = &ntfy[..ntfy.find("#[cfg(test)]").expect("the tests")];
        assert!(ntfy.contains("Exchange::open(base, \"POST\", path, ASK_TIMES, Some(cancel))?"));
        // Among them, WinHTTP's own answer to a server's request for a sign-in is off, for every
        // request of ntfy.rs, this one too. It is set once, where every request is opened.
        assert!(ntfy.contains("let off = features_off(&settings);"));
        assert_eq!(ntfy.matches("WINHTTP_OPTION_DISABLE_FEATURE, Some(").count(), 1);
        assert_eq!(ntfy::ASK_TIMES, ntfy::Times { resolve: 2_000, connect: 2_000, send: 2_000, receive: 2_000 });
        assert_eq!(ASK_WAIT, Duration::from_secs(2));

        // No redirect is followed: the place it names hears nothing, and the ask fails.
        let elsewhere = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a loopback port");
        elsewhere.set_nonblocking(true).expect("not blocking");
        let to = format!("Location: http://127.0.0.1:{}/dev-outside", elsewhere.local_addr().expect("its port").port());
        let stand_in = StandIn::start(move |_| Reply::Bytes(http("302 Found", &[to.as_str()], "")));
        assert_eq!(ask_and_read(&stand_in.base, OutsideRule::Loopback), Err(Why::Status));
        assert_eq!(stand_in.stop().len(), 1, "one request");
        assert!(elsewhere.accept().is_err(), "the redirect's place was asked");

        // No sign-in is sent: a server that asks for one gets the one request, with none in it.
        let stand_in = StandIn::start(|_| {
            Reply::Bytes(http("401 Unauthorized", &["WWW-Authenticate: Negotiate", "WWW-Authenticate: NTLM"], ""))
        });
        assert_eq!(ask_and_read(&stand_in.base, OutsideRule::Loopback), Err(Why::Status));
        let heard = stand_in.stop();
        let texts: Vec<String> = heard.iter().map(|request| String::from_utf8_lossy(request).into_owned()).collect();
        assert_eq!(heard.len(), 1, "one request: {texts:#?}");
        let head = &heard[0][..heard[0].len() - body_of(&heard[0]).len()];
        for name in ["authorization", "proxy-authorization", "cookie"] {
            assert_eq!(header(head, name), None, "{name}");
        }

        // 2 s in all: a server that never answers ends the ask as a timeout, at 2 s.
        let stand_in = StandIn::start(|_| Reply::Hold);
        let asked = Instant::now();
        assert_eq!(ask_and_read(&stand_in.base, OutsideRule::Loopback), Err(Why::Timeout));
        let took = asked.elapsed();
        assert!(took >= Duration::from_millis(1_900) && took < Duration::from_millis(2_600), "{took:?}");
        assert_eq!(stand_in.stop().len(), 1, "one try");
    }

    /// Exactly one request was heard, with no sign-in, proxy sign-in or cookie in its head.
    fn one_request_with_no_sign_in(heard: &[Vec<u8>], what: &str) {
        let texts: Vec<String> = heard.iter().map(|request| String::from_utf8_lossy(request).into_owned()).collect();
        assert_eq!(heard.len(), 1, "{what}: one request: {texts:#?}");
        let head = &heard[0][..heard[0].len() - body_of(&heard[0]).len()];
        for name in ["authorization", "proxy-authorization", "cookie"] {
            assert_eq!(header(head, name), None, "{what}: {name}");
        }
    }

    #[test]
    fn a_publish_or_a_stream_sends_no_sign_in_to_a_server_that_asks_for_one() {
        // The step's review, finding 1: every request of ntfy.rs has WinHTTP's own sign-in handling
        // off, not only the outside one. The stand-in plays a host that answers 401 and names
        // Negotiate and NTLM. It lives in this file's tests, as ntfy.rs names no listener.
        let asks = |_: &[u8]| {
            Reply::Bytes(http("401 Unauthorized", &["WWW-Authenticate: Negotiate", "WWW-Authenticate: NTLM"], ""))
        };
        let channel = ntfy::Channel::new("rws-test-sign-in").expect("a channel");

        let stand_in = StandIn::start(asks);
        assert_eq!(ntfy::publish(&stand_in.base, &channel, "{}"), Err(NtfyError::Status(401)));
        one_request_with_no_sign_in(&stand_in.stop(), "publish");

        let stand_in = StandIn::start(asks);
        let cancel = Canceller::default();
        let streamed = ntfy::subscribe(&stand_in.base, &channel, None, &cancel, &mut || {}, &mut |_| {});
        assert_eq!(streamed, Err(NtfyError::Status(401)));
        one_request_with_no_sign_in(&stand_in.stop(), "subscribe");
    }

    #[test]
    fn the_request_on_the_wire_is_one_post_of_the_body_alone() {
        let stand_in = StandIn::start(answering("127.0.0.1", same));
        assert_eq!(ask_and_read(&stand_in.base, OutsideRule::Loopback), Ok(Ipv4Addr::LOCALHOST));
        assert_eq!(ask_and_read(&stand_in.base, OutsideRule::Loopback), Ok(Ipv4Addr::LOCALHOST));
        let heard = stand_in.stop();
        assert_eq!(heard.len(), 2);
        let mut numbers = Vec::new();
        for request in &heard {
            let body = body_of(request);
            let head = &request[..request.len() - body.len()];
            assert!(head.starts_with(b"POST /dev-outside HTTP/1.1\r\n"), "{}", String::from_utf8_lossy(head));
            assert_eq!(header(head, "content-type").as_deref(), Some("text/plain"));
            assert_eq!(header(head, "content-length").as_deref(), Some("40"));
            for name in ["origin", "referer", "cookie", "authorization", "proxy-authorization"] {
                assert_eq!(header(head, name), None, "{name}");
            }
            let body = String::from_utf8_lossy(body).into_owned();
            assert!(body.starts_with("{\"n\":\"") && body.ends_with("\"}") && body.len() == 40, "{body}");
            assert!(body[6..38].bytes().all(|letter| matches!(letter, b'0'..=b'9' | b'a'..=b'f')), "{body}");
            numbers.push(body);
        }
        assert_ne!(numbers[0], numbers[1], "each ask has a new number");
    }

    #[test]
    fn each_wrong_answer_says_its_why() {
        let modes: [(Box<dyn Fn(&[u8]) -> Reply + Send>, Why); 6] = [
            (Box::new(answering("127.0.0.1", moved)), Why::Number),
            (Box::new(answering("192.0.2.1", same)), Why::Address),
            (Box::new(answering("v6", same)), Why::V6),
            (Box::new(|_: &[u8]| Reply::Bytes(http("503 Service Unavailable", &[], ""))), Why::Status),
            (Box::new(|_: &[u8]| Reply::Bytes(http("200 OK", &[], &"x".repeat(4_000)))), Why::Shape),
            (Box::new(|_: &[u8]| Reply::Close), Why::Network),
        ];
        for (reply, why) in modes {
            let stand_in = StandIn::start(reply);
            assert_eq!(ask_and_read(&stand_in.base, OutsideRule::Loopback), Err(why), "{why:?}");
            assert_eq!(stand_in.stop().len(), 1, "{why:?}: one try");
        }
    }

    #[test]
    fn the_ask_aside_hands_its_answer_back() {
        let stand_in = StandIn::start(answering("127.0.0.1", same));
        let (tell, told) = mpsc::channel();
        ask_aside(stand_in.base.clone(), OutsideRule::Loopback, move |asked| {
            let _ = tell.send(asked);
        })
        .expect("the thread");
        assert_eq!(told.recv_timeout(Duration::from_secs(3)), Ok(Ok(Ipv4Addr::LOCALHOST)));
        assert_eq!(stand_in.stop().len(), 1);
    }

    #[test]
    fn a_failed_request_is_its_word() {
        assert_eq!(why_of(NtfyError::Cancelled), Why::Timeout);
        assert_eq!(why_of(NtfyError::Network("connecting to the server: refused".into())), Why::Network);
        assert_eq!(why_of(NtfyError::Status(302)), Why::Status);
        assert_eq!(why_of(NtfyError::Limited(ntfy::LimitKind::Rate)), Why::Status);
    }

    #[test]
    fn this_file_names_one_host_the_loopback_stand_in() {
        assert_eq!(
            parse_base(DEV_OUTSIDE),
            Ok(Base { secure: false, host: "127.0.0.1".into(), port: 5178, prefix: "/dev-outside".into() })
        );
        let code = code();
        assert_eq!(code.matches("\"http://127.0.0.1:5178/dev-outside\"").count(), 1);
        // The stand-in behind dev: the line before it is the gate.
        let at = code.find("pub const DEV_OUTSIDE").expect("the stand-in");
        assert!(code[..at].trim_end().ends_with("#[cfg(feature = \"dev\")]"), "the stand-in is behind dev");
        let outside = include_str!("../link/outside.rs");
        assert!(!outside.contains("http"), "the pure part names no host");
    }

    /// The shared table of the address file's form (`wake/site-address-vectors.json`): each good
    /// text with its host, and each bad text with why (no host).
    fn table() -> Vec<(String, Option<String>, String)> {
        let table: serde_json::Value = serde_json::from_str(include_str!("../../../site-address-vectors.json")).expect("the table");
        let text = |entry: &serde_json::Value, name: &str| entry[name].as_str().expect("a text").to_string();
        let good = table["good"].as_array().expect("the good ones").iter().map(|entry| (text(entry, "text"), Some(text(entry, "host")), "good".to_string()));
        let bad = table["bad"].as_array().expect("the bad ones").iter().map(|entry| (text(entry, "text"), None, text(entry, "why")));
        let rows: Vec<_> = good.chain(bad).collect();
        assert!(rows.iter().filter(|row| row.1.is_some()).count() >= 10 && rows.iter().filter(|row| row.1.is_none()).count() >= 60);
        rows
    }

    /// The form of the address file: `https://`, a host name, at most one line end, nothing else.
    /// The same table is read by Setup's build file and by the fence.
    #[test]
    fn the_form_takes_every_good_text_and_refuses_every_bad_one() {
        for (text, host, why) in table() {
            let read = site_len(text.as_bytes());
            match host {
                Some(host) => {
                    assert_eq!(read, Some("https://".len() + host.len()), "{text:?}");
                    assert_eq!(&text[..read.expect("a length")], format!("https://{host}"));
                }
                None => assert_eq!(read, None, "{why}: {text:?}"),
            }
        }
    }

    /// What passes the form is, for the request maker, `https` at the usual port at that host and
    /// nothing else: no user, no port, no path of its own, no query.
    #[test]
    fn a_good_address_is_https_at_its_host_and_nothing_else() {
        for (text, host, _) in table() {
            let (Some(host), Some(len)) = (host, site_len(text.as_bytes())) else { continue };
            let asked = format!("{}{SITE_PATH}", &text[..len]);
            assert_eq!(parse_base(&asked), Ok(Base { secure: true, host, port: 443, prefix: "/api/outside".into() }), "{text:?}");
        }
    }

    /// Reading 4 and S7, as the open source plan's step 2 leaves them: one host, by `https` only, at
    /// its usual port, at `/api/outside`. The tests are made with the stand-in, a name no one holds.
    #[test]
    fn the_installed_ask_names_one_host_and_https() {
        assert_eq!(SITE_TEXT, "https://rigwake.invalid");
        assert_eq!(SITE_LEN, SITE_TEXT.len());
        assert_eq!(SITE_PATH, "/api/outside");
        assert_eq!(SITE_OUTSIDE, "https://rigwake.invalid/api/outside");
        assert_eq!(
            parse_base(SITE_OUTSIDE),
            Ok(Base { secure: true, host: "rigwake.invalid".into(), port: 443, prefix: "/api/outside".into() })
        );
    }

    /// The site's address is written nowhere in the code. The installed build reads it from the one
    /// file as it is compiled, and stops when the file is not there or not of the form; every other
    /// build has the stand-in. No file, message or environment read as the program runs can change it.
    #[test]
    fn the_address_comes_from_the_one_file_as_the_build_is_made() {
        // Read with plain line ends, whichever kind this checkout has.
        let code = code().replace("\r\n", "\n");
        let gated = |gate: &str, line: &str| assert_eq!(code.matches(&format!("{gate}\n{line}\n")).count(), 1, "{line}");
        gated("#[cfg(feature = \"inject\")]", "const SITE_TEXT: &str = include_str!(\"../../../site-address.txt\");");
        gated("#[cfg(not(feature = \"inject\"))]", "const SITE_TEXT: &str = \"https://rigwake.invalid\";");
        assert_eq!(code.matches("const SITE_TEXT").count(), 2);
        assert_eq!(code.matches("include_str!(").count(), 1, "one file is read");
        assert_eq!(code.matches("site-address.txt\"").count(), 1);
        // Three addresses' starts in all: the stand-in, the form's own `https://`, the development
        // stand-in on the local server.
        assert_eq!(code.matches("\"http").count(), 3);
        assert_eq!(code.matches("\"https://").count(), 2);
        assert_eq!(code.matches("b\"https://\"").count(), 1);
        assert_eq!(code.matches("rigwake.invalid").count(), 1, "the stand-in once");
        // A text that is not of the form stops the build, with the file's name and the form in one line.
        assert_eq!(
            code.matches("None => panic!(\"wake/site-address.txt must hold one line like https://your-site.example and nothing else\"),").count(),
            1
        );
        // Nothing but the constant: no address is made from a file, a message or the environment.
        // (Code taken in from another file is the fence's to refuse, in every file.)
        for made in ["format!(", "env::var", "env!(", "option_env!(", "read_to_string", "fs::", "include_bytes!("] {
            assert!(!code.contains(made), "{made}");
        }
    }

    /// Setup reads the same file, two folders up from its own, and has the same stand-in; so the site
    /// the phone loads is the one that tells the PC its address.
    #[test]
    fn setup_reads_the_same_file() {
        let setup = include_str!("../../../tools/RigWakeSetup/SiteAddress.targets");
        assert_eq!(setup.matches("<SiteAddressFile>$(MSBuildThisFileDirectory)..\\..\\site-address.txt</SiteAddressFile>").count(), 1);
        assert_eq!(setup.matches(&format!("<SiteAddressStandIn>{SITE_TEXT}</SiteAddressStandIn>")).count(), 1);
        let address = include_str!("../../../tools/RigWakeSetup/AppAddress.cs");
        assert!(address.contains("public const string Url = Site + \"/\";") && !address.contains("http"));
    }
}
