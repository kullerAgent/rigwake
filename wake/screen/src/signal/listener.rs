//! The helper's long-lived subscription to one ntfy channel. It reconnects after a
//! growing pause (2, 4 … 60 s), treats a stream with no complete line for 90 s as dead,
//! asks for the last 30 s on every connect when told to, and reconnects at once when
//! asked to (after the PC resumes from sleep).
//!
//! Two kinds of thread: "listen" decides (the line clock, the back-off, the dead-stream
//! rule) and is the only one that calls `deliver`; each try runs `subscribe` on a
//! "ntfy-read" thread of its own, which reports back to it. A try that was given up on
//! is cancelled and no longer heard, whenever its thread ends.

use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::signal::ntfy::{self, Base, CATCH_UP, Canceller, Channel, NtfyError};

/// A stream with no complete line for this long is dead. ntfy sends a keep-alive line
/// about every 45 s.
pub const DEAD_AFTER: Duration = Duration::from_secs(90);

/// The first wait, which each try doubles, and the longest.
const FIRST_DELAY_S: u64 = 2;
const LONGEST_DELAY_S: u64 = 60;
/// A stream that was up this long ended for a reason of its own: the waits start again.
const UP_LONG_ENOUGH: Duration = Duration::from_secs(60);
/// After a 429 the next try waits at least this long.
const AFTER_A_429: Duration = Duration::from_secs(60);
/// The "listen" thread looks at its clocks at least this often.
const TICK: Duration = Duration::from_secs(1);

/// How long to wait before the next try: 2, 4, 8, 16, 32, then 60 s each time.
#[derive(Debug, Default)]
pub struct Backoff {
    /// Tries since the waits last started from 2 s.
    attempt: u32,
    up_since: Option<Instant>,
    limited: bool,
}

impl Backoff {
    /// A back-off at its start: the first wait is 2 s.
    pub fn new() -> Backoff {
        Backoff::default()
    }

    /// The wait before the next try. Each call doubles the next one, up to 60 s.
    pub fn delay(&mut self) -> Duration {
        let seconds = (FIRST_DELAY_S << self.attempt.min(5)).min(LONGEST_DELAY_S);
        self.attempt = self.attempt.saturating_add(1);
        let delay = Duration::from_secs(seconds);
        if std::mem::take(&mut self.limited) { delay.max(AFTER_A_429) } else { delay }
    }

    /// The try's stream is up: its first line came.
    pub fn connected(&mut self, now: Instant) {
        self.up_since = Some(now);
    }

    /// The try is over. If its stream was up 60 s or more, the waits start again from
    /// 2 s (the wake box's rule).
    pub fn ended(&mut self, now: Instant) {
        if let Some(since) = self.up_since.take()
            && now.saturating_duration_since(since) >= UP_LONG_ENOUGH
        {
            self.attempt = 0;
        }
    }

    /// The server answered 429: the next wait is at least 60 s.
    pub fn limited(&mut self) {
        self.limited = true;
    }

    /// Starts the waits again from 2 s, and forgets a 429 (resume from sleep).
    pub fn reset(&mut self) {
        *self = Backoff::default();
    }
}

/// When the stream's last complete line came. Pure: the time is passed in.
#[derive(Debug, Clone, Copy)]
pub struct LineClock {
    last: Instant,
}

impl LineClock {
    /// A clock started at `now`, as if a line had come then: a try that never gets a
    /// line is dead after the limit too.
    pub fn new(now: Instant) -> LineClock {
        LineClock { last: now }
    }

    /// A complete line came at `now`.
    pub fn line(&mut self, now: Instant) {
        self.last = now;
    }

    /// True once no line has come for `after`.
    pub fn dead(&self, now: Instant, after: Duration) -> bool {
        now.saturating_duration_since(self.last) >= after
    }
}

/// What the listener tells its owner. All but `Message` are for the log.
#[derive(Debug, PartialEq)]
pub enum Heard {
    /// A message's text, from the stream.
    Message(String),
    /// A stream is up: its first line came.
    Connected,
    /// The stream failed, or the server ended it. A reconnect follows.
    Lost(NtfyError),
    /// No complete line came for the dead limit, so the stream was closed. A reconnect
    /// follows.
    Dead,
}

/// What to listen to, and how.
pub struct ListenOptions {
    pub base: Base,
    pub channel: Channel,
    /// Ask for the last 30 s on every connect. On for `u`; off for `rws-dev-test`, where
    /// it would replay a `quit` into the next run.
    pub catch_up: bool,
    /// `DEAD_AFTER`; tests pass less.
    pub dead_after: Duration,
}

/// A running subscription. Dropping it stops it, as `stop` does.
pub struct Listener {
    control: Sender<Control>,
}

impl Listener {
    /// Starts listening. `deliver` gets all that is heard, always on the "listen" thread.
    pub fn spawn(options: ListenOptions, deliver: impl Fn(Heard) + Send + 'static) -> io::Result<Listener> {
        let (control, inbox) = mpsc::channel();
        let for_readers = control.clone();
        thread::Builder::new()
            .name("listen".to_string())
            .spawn(move || listen(&options, &deliver, &for_readers, &inbox))?;
        Ok(Listener { control })
    }

    /// Ends the stream and connects again at once, the waits started over (after the PC
    /// resumes from sleep).
    pub fn reconnect_now(&self) {
        let _ = self.control.send(Control::ReconnectNow);
    }

    /// Stops listening: the stream is cancelled and the "listen" thread ends within a
    /// second, dropping `deliver`. Returns at once.
    pub fn stop(self) {
        drop(self);
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.control.send(Control::Stop);
    }
}

/// What reaches the "listen" thread: its owner's orders, and each try's news, tagged with
/// the try's number so that a try given up on is no longer heard.
enum Control {
    ReconnectNow,
    Stop,
    Line(u64),
    Message(u64, String),
    Ended(u64, Result<(), NtfyError>),
}

/// The try in progress.
struct Attempt {
    number: u64,
    cancel: Canceller,
    clock: LineClock,
    /// Its first line came.
    up: bool,
}

/// The "listen" thread: starts tries, hears their news, and ends a try that is dead,
/// until it is told to stop.
fn listen(options: &ListenOptions, deliver: &dyn Fn(Heard), for_readers: &Sender<Control>, inbox: &Receiver<Control>) {
    let mut backoff = Backoff::new();
    let mut attempt: Option<Attempt> = None;
    let mut tries = 0u64;
    let mut next_try = Instant::now();
    loop {
        let now = Instant::now();
        if attempt.is_none() && now >= next_try {
            tries += 1;
            match read(options, tries, for_readers.clone()) {
                Ok(cancel) => {
                    attempt = Some(Attempt { number: tries, cancel, clock: LineClock::new(now), up: false });
                }
                Err(error) => {
                    deliver(Heard::Lost(NtfyError::Network(format!("starting a reader: {error}"))));
                    backoff.ended(now);
                    next_try = now + backoff.delay();
                }
            }
        }
        let wait = if attempt.is_some() { TICK } else { next_try.saturating_duration_since(now).min(TICK) };
        let received = inbox.recv_timeout(wait);
        let now = Instant::now();
        let is_current = |number: u64, attempt: &Option<Attempt>| attempt.as_ref().is_some_and(|a| a.number == number);
        match received {
            // The listen thread holds a sender of its own, so the inbox can't go quiet
            // for good; stopping is the only way out.
            Ok(Control::Stop) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(current) = attempt {
                    current.cancel.cancel();
                }
                return;
            }
            Ok(Control::ReconnectNow) => {
                if let Some(old) = attempt.take() {
                    old.cancel.cancel();
                }
                backoff.reset();
                next_try = now;
            }
            Ok(Control::Line(number)) => {
                if let Some(current) = attempt.as_mut().filter(|a| a.number == number) {
                    current.clock.line(now);
                    if !current.up {
                        current.up = true;
                        backoff.connected(now);
                        deliver(Heard::Connected);
                    }
                }
            }
            Ok(Control::Message(number, text)) => {
                if is_current(number, &attempt) {
                    deliver(Heard::Message(text));
                }
            }
            Ok(Control::Ended(number, result)) => {
                if is_current(number, &attempt) {
                    attempt = None;
                    backoff.ended(now);
                    match result {
                        Ok(()) => deliver(Heard::Lost(NtfyError::Network("the server ended the stream".to_string()))),
                        // Only a try given up on is cancelled, and it is no longer current.
                        Err(NtfyError::Cancelled) => {}
                        Err(error) => {
                            if matches!(error, NtfyError::Limited(_)) {
                                backoff.limited();
                            }
                            deliver(Heard::Lost(error));
                        }
                    }
                    next_try = now + backoff.delay();
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if attempt.as_ref().is_some_and(|a| a.clock.dead(now, options.dead_after)) {
            if let Some(dead) = attempt.take() {
                dead.cancel.cancel();
            }
            deliver(Heard::Dead);
            backoff.ended(now);
            next_try = now + backoff.delay();
        }
    }
}

/// Starts try `number`: a "ntfy-read" thread that runs `subscribe` and reports to the
/// "listen" thread. Gives the `Canceller` that ends it.
fn read(options: &ListenOptions, number: u64, control: Sender<Control>) -> io::Result<Canceller> {
    let cancel = Canceller::default();
    let theirs = cancel.clone();
    let base = options.base.clone();
    let channel = options.channel.clone();
    let since = options.catch_up.then_some(CATCH_UP);
    thread::Builder::new().name("ntfy-read".to_string()).spawn(move || {
        let lines = control.clone();
        let mut on_line = || {
            let _ = lines.send(Control::Line(number));
        };
        let mut on_message = |text: String| {
            let _ = control.send(Control::Message(number, text));
        };
        let result = ntfy::subscribe(&base, &channel, since, &theirs, &mut on_line, &mut on_message);
        let _ = control.send(Control::Ended(number, result));
    })?;
    Ok(cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal::ntfy::{LineSplitter, parse_base, publish};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError};

    fn s(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn backoff_doubles_from_2_to_60() {
        let mut backoff = Backoff::new();
        let delays: Vec<u64> = (0..9).map(|_| backoff.delay().as_secs()).collect();
        assert_eq!(delays, [2, 4, 8, 16, 32, 60, 60, 60, 60]);
    }

    #[test]
    fn backoff_resets_after_60_s_up() {
        let t0 = Instant::now();
        let mut backoff = Backoff::new();
        assert_eq!(backoff.delay(), s(2));
        assert_eq!(backoff.delay(), s(4));
        // Up for 59 s: not long enough, the doubling goes on.
        backoff.connected(t0);
        backoff.ended(t0 + s(59));
        assert_eq!(backoff.delay(), s(8));
        // Up for 60 s: it starts again from 2 s.
        backoff.connected(t0 + s(100));
        backoff.ended(t0 + s(160));
        assert_eq!(backoff.delay(), s(2));
        // A try that never connected changes nothing.
        backoff.ended(t0 + s(1000));
        assert_eq!(backoff.delay(), s(4));
        // Resume from sleep starts again too.
        backoff.reset();
        assert_eq!(backoff.delay(), s(2));
    }

    #[test]
    fn backoff_after_a_429_is_at_least_60_s() {
        let mut backoff = Backoff::new();
        backoff.limited();
        assert_eq!(backoff.delay(), s(60));
        // Only the next delay: the doubling goes on where it was.
        assert_eq!(backoff.delay(), s(4));
        // Where the doubling is past 60 s already, it stays 60 s.
        for _ in 0..5 {
            backoff.delay();
        }
        backoff.limited();
        assert_eq!(backoff.delay(), s(60));
        // A stream that was up a long time and ended in a 429 still waits 60 s.
        let t0 = Instant::now();
        backoff.connected(t0);
        backoff.ended(t0 + s(600));
        backoff.limited();
        assert_eq!(backoff.delay(), s(60));
        assert_eq!(backoff.delay(), s(4));
        // Resume from sleep forgets it.
        backoff.limited();
        backoff.reset();
        assert_eq!(backoff.delay(), s(2));
    }

    /// Feeds bytes that arrived at `at` through the splitter into the clock, as
    /// `subscribe` does. Gives the messages among them.
    fn feed(splitter: &mut LineSplitter, clock: &mut LineClock, bytes: &[u8], at: Instant) -> Vec<String> {
        let mut messages = Vec::new();
        splitter.feed(bytes, &mut || clock.line(at), &mut |message| messages.push(message));
        messages
    }

    #[test]
    fn the_line_clock_counts_lines_not_bytes() {
        let t0 = Instant::now();
        let mut clock = LineClock::new(t0);
        let mut splitter = LineSplitter::default();
        // Bytes keep coming, but no line ends: a half-open stream, or a server stuck mid-line.
        assert!(feed(&mut splitter, &mut clock, b"{\"event\":\"keepalive\"", t0 + s(30)).is_empty());
        assert!(feed(&mut splitter, &mut clock, b",\"topic\":\"x\"", t0 + s(60)).is_empty());
        assert!(!clock.dead(t0 + s(89), DEAD_AFTER));
        assert!(clock.dead(t0 + s(90), DEAD_AFTER));
        // The line ends: the clock starts again from there.
        assert!(feed(&mut splitter, &mut clock, b"}\n", t0 + s(91)).is_empty());
        assert!(!clock.dead(t0 + s(180), DEAD_AFTER));
        assert!(clock.dead(t0 + s(181), DEAD_AFTER));
        // An empty line counts too: it is a whole line.
        assert!(feed(&mut splitter, &mut clock, b"\n", t0 + s(200)).is_empty());
        assert!(!clock.dead(t0 + s(289), DEAD_AFTER));
        assert!(clock.dead(t0 + s(290), DEAD_AFTER));
        // And a message line, which also gives its message.
        let message = feed(&mut splitter, &mut clock, b"{\"event\":\"message\",\"message\":\"hi\"}\n", t0 + s(300));
        assert_eq!(message, ["hi"]);
        assert!(!clock.dead(t0 + s(389), DEAD_AFTER));
        assert!(clock.dead(t0 + s(390), DEAD_AFTER));
    }

    #[test]
    fn a_silent_stream_is_dead_after_90_s() {
        assert_eq!(DEAD_AFTER, s(90));
        let t0 = Instant::now();
        // A try that never gets a line is dead after the limit too.
        let mut clock = LineClock::new(t0);
        assert!(!clock.dead(t0, DEAD_AFTER));
        assert!(!clock.dead(t0 + s(89), DEAD_AFTER));
        assert!(clock.dead(t0 + s(90), DEAD_AFTER));
        // A keep-alive line every 45 s keeps it alive.
        for line in 1..=10 {
            clock.line(t0 + s(45 * line));
            assert!(!clock.dead(t0 + s(45 * line + 89), DEAD_AFTER));
        }
        assert!(clock.dead(t0 + s(450 + 90), DEAD_AFTER));
    }

    /// The local server (wake/tools/serve-app.mjs), which the ignored tests need.
    const LOCAL: &str = "http://127.0.0.1:5178/dev-ntfy";

    /// A channel of this test run's own.
    fn test_channel(name: &str) -> Channel {
        Channel::new(&format!("rws-test-{name}-{}", std::process::id())).unwrap()
    }

    /// A listener on `channel` whose news comes out of the receiver.
    fn listen_on(channel: &Channel, catch_up: bool, dead_after: Duration) -> (Listener, Receiver<Heard>) {
        let (sender, heard) = mpsc::channel();
        let options = ListenOptions { base: parse_base(LOCAL).unwrap(), channel: channel.clone(), catch_up, dead_after };
        let listener = Listener::spawn(options, move |news| {
            let _ = sender.send(news);
        })
        .unwrap();
        (listener, heard)
    }

    fn next(heard: &Receiver<Heard>, within: Duration) -> Heard {
        heard.recv_timeout(within).expect("the listener said nothing in time")
    }

    /// Needs the local server on 127.0.0.1:5178.
    #[test]
    #[ignore]
    fn a_silent_stream_ends_after_the_dead_limit() {
        let limit = s(2);
        let (listener, heard) = listen_on(&test_channel("dead"), false, limit);
        assert_eq!(next(&heard, s(5)), Heard::Connected);
        let connected = Instant::now();
        // Nothing is published, so the open line is the stream's last. A keep-alive line
        // (every 45 s) may still come in between; it only moves the end on by the limit.
        assert_eq!(next(&heard, s(10)), Heard::Dead);
        let silent = connected.elapsed();
        assert!(silent >= limit - Duration::from_millis(200), "dead after only {silent:?}");
        assert!(silent < limit + s(4), "dead only after {silent:?}");
        // Then it connects again, after the first back-off.
        assert_eq!(next(&heard, s(5)), Heard::Connected);
        listener.stop();
    }

    /// Needs the local server on 127.0.0.1:5178.
    #[test]
    #[ignore]
    fn a_reconnect_catches_up_with_since() {
        let base = parse_base(LOCAL).unwrap();
        let channel = test_channel("catch-up");
        let before = "sent while nobody listened";
        publish(&base, &channel, before).unwrap();
        let (listener, heard) = listen_on(&channel, true, DEAD_AFTER);
        assert_eq!(next(&heard, s(5)), Heard::Connected);
        assert_eq!(next(&heard, s(5)), Heard::Message(before.to_string()));
        // A reconnect asks for the last 30 s again, so a start sent in a gap isn't lost.
        listener.reconnect_now();
        assert_eq!(next(&heard, s(5)), Heard::Connected);
        assert_eq!(next(&heard, s(5)), Heard::Message(before.to_string()));
        listener.stop();
        // Without catching up (the dev test channel), what came before isn't read.
        let (quiet, heard) = listen_on(&channel, false, DEAD_AFTER);
        assert_eq!(next(&heard, s(5)), Heard::Connected);
        assert_eq!(heard.recv_timeout(Duration::from_millis(500)), Err(RecvTimeoutError::Timeout));
        let during = "sent while listening";
        publish(&base, &channel, during).unwrap();
        assert_eq!(next(&heard, s(5)), Heard::Message(during.to_string()));
        quiet.stop();
    }

    /// Needs the local server on 127.0.0.1:5178.
    #[test]
    #[ignore]
    fn the_listener_delivers_then_stops() {
        let base = parse_base(LOCAL).unwrap();
        let channel = test_channel("stops");
        let (listener, heard) = listen_on(&channel, false, DEAD_AFTER);
        assert_eq!(next(&heard, s(5)), Heard::Connected);
        let texts = ["one", "two", "three"];
        for text in texts {
            publish(&base, &channel, text).unwrap();
        }
        for text in texts {
            assert_eq!(next(&heard, s(5)), Heard::Message(text.to_string()));
        }
        let asked = Instant::now();
        listener.stop();
        // The "listen" thread ends, and drops the deliver function with it: the receiver
        // sees the end, and nothing else came first.
        assert_eq!(heard.recv_timeout(s(2)), Err(RecvTimeoutError::Disconnected));
        assert!(asked.elapsed() < s(1), "ended only after {:?}", asked.elapsed());
    }
}
