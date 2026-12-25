//! The input thread: its inbox, its timers, and the guard that releases on a failure. It owns the
//! gate, and with it `open`, and hands the gate the readers of the shared `stopped` and close marks.
//! Design: "Injection in the helper" ("New files in the helper", "Release all", "Rate caps") in
//! docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//!
//! The link hands each `inp` message, with its arrival time, straight to this thread through an
//! `InpPort`, and the answers go straight back to the link. The session's thread is not on that
//! path: it sends the orders, and gets the results back as notes.

use std::io;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::control::{InputEnd, InputOrder, KillSwitch};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::input::gate::LockPress;
use crate::input::gate::{Can, Counters, Ending, Gate, GivenUp, NoStart, Outcome, Reach, Ticked, Trigger};
#[cfg(any(feature = "dev", feature = "inject"))]
use crate::input::keys::LockKey;
use crate::input::sink::InputSink;
use crate::input::wire::{Answer, write_answer};
use crate::link::rtc::LinkSender;
use crate::log::{self, LogLine};

/// The most packets that may wait in the inbox. The link drops the ones past it, and they are
/// counted (`queue`): the phone sends again anyway. Orders are never dropped.
pub const INBOX_PACKETS: usize = 64;

/// A message for the input thread.
pub enum ToInput {
    /// An order from the session.
    Order(InputOrder),
    /// A binary message from grant `g`'s `inp`, with when its datagram arrived.
    Packet { g: u64, bytes: Vec<u8>, at: Instant },
    /// The phone closed grant `g`'s `inp`.
    Closed { g: u64 },
    /// The link that now holds `inp`: the answers and the closes go to it. It writes an answer only
    /// on its own grant's `inp`, and closes only that.
    Link(LinkSender),
    /// Close grant `g`'s `inp`, once every order before this one is done, so the answer for the
    /// grant's end goes out first.
    CloseInp { g: u64 },
    /// A try of the owed list now: the unlock, the end of Secure.
    TryNow,
    /// The development build's `reach` test command: the reach from the next epoch on.
    Reach(Reach),
    /// The process ids of the parts the core started and holds open, as each starts and ends.
    Parts(Vec<u32>),
    /// The session has dealt with this face's end: its suspend or end went out before this. A close
    /// mark of that face, or an older one, holds nothing in the epochs after it.
    FaceOver(u64),
    /// The thread ends.
    Quit,
}

/// The way into the input thread's inbox. The thread hands one to the link for each grant's `inp`.
#[derive(Clone)]
pub struct InpPort {
    g: u64,
    inbox: Sender<ToInput>,
    /// Packets waiting in the inbox.
    waiting: Arc<AtomicUsize>,
    /// Packets dropped because `INBOX_PACKETS` were waiting.
    queue: Arc<AtomicU64>,
}

impl InpPort {
    pub fn new(g: u64, inbox: Sender<ToInput>, waiting: Arc<AtomicUsize>, queue: Arc<AtomicU64>) -> InpPort {
        InpPort { g, inbox, waiting, queue }
    }

    /// The grant this port is for.
    pub fn grant(&self) -> u64 {
        self.g
    }

    /// Hands the thread a packet that arrived at `at`, unless `INBOX_PACKETS` are waiting: then it
    /// is dropped and counted. False once the thread is gone.
    pub fn deliver(&self, bytes: Vec<u8>, at: Instant) -> bool {
        let mut waiting = self.waiting.load(Ordering::SeqCst);
        loop {
            if waiting >= INBOX_PACKETS {
                self.queue.fetch_add(1, Ordering::Relaxed);
                return true;
            }
            match self.waiting.compare_exchange_weak(waiting, waiting + 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => break,
                Err(now) => waiting = now,
            }
        }
        self.inbox.send(ToInput::Packet { g: self.g, bytes, at }).is_ok()
    }

    /// Tells the thread the phone closed this grant's `inp`.
    pub fn closed(&self) {
        let _ = self.inbox.send(ToInput::Closed { g: self.g });
    }

    /// A port for grant `g` with no thread behind it, and the inbox that gets what it hands over.
    #[cfg(test)]
    pub(crate) fn detached(g: u64) -> (InpPort, Receiver<ToInput>) {
        let (inbox, messages) = mpsc::channel();
        (InpPort::new(g, inbox, Arc::default(), Arc::default()), messages)
    }
}

/// What the input thread tells the session's thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FromInput {
    /// The sink's self-check for grant `g`: passed, with the sink's double-click time when it can
    /// say one (the model can't), or the part that failed.
    SelfChecked { g: u64, result: Result<Option<u32>, u8> },
    /// The thread ended grant `g` itself, and released all.
    Ended { g: u64, why: InputEnd },
    /// Grant `g` is over: its counts, for `ctl_ended` and `input_counters`, with the packets the
    /// inbox had no room for.
    Counted { g: u64, counters: Counters, queue: u64 },
    /// The late log line, `owed_given_up`.
    GivenUp(GivenUp),
    /// The move the session numbered `n` is done: the thread stands on that desktop, or Windows'
    /// number for why not.
    #[cfg(any(feature = "dev", feature = "inject"))]
    Moved { n: u64, result: Result<(), u32> },
    /// The press for the lock picture the session numbered `n`: what came of it.
    #[cfg(any(feature = "dev", feature = "inject"))]
    LockPressed { n: u64, key: LockKey, result: LockPress },
    /// At a permission prompt, what the lock read right before the first press found.
    LockRead { locked: bool },
    /// Development only: grant `g`'s counts so far, once a second while it stands.
    #[cfg(feature = "dev")]
    Now { g: u64, counters: Counters, queue: u64 },
}

/// One piece of the thread's work, as the core takes it. A packet's arrival is on the gate's clock.
pub enum Work {
    Order(InputOrder),
    Packet { g: u64, bytes: Vec<u8>, arrived: Duration },
    Closed { g: u64 },
    CloseInp { g: u64 },
    TryNow,
    /// The reach from the next epoch on.
    Reach(Reach),
    /// The parts' process ids: a window of any of them is RigWake's own from now on.
    Parts(Vec<u32>),
    /// This face's end is dealt with (`ToInput::FaceOver`).
    FaceOver(u64),
}

/// What the work asks of the thread, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    /// An answer for grant `g`'s `inp`.
    Answer { g: u64, bytes: Vec<u8> },
    Note(FromInput),
    /// Close grant `g`'s `inp`.
    CloseInp { g: u64 },
}

/// The thread waits at most this long between ticks, so silence and the stopped mark are looked
/// at at least every 50 ms.
pub const LONGEST_WAIT: Duration = Duration::from_millis(50);

/// The input thread's work, without the thread: the gate, and the grant whose counts it keeps.
/// Pure, as the gate is: its tests need no thread.
pub struct Core<S, R, C> {
    gate: Gate<S, R, C>,
    /// The last grant that began, while its counts are kept: 0 once they are given.
    g: u64,
    /// Packets the inbox had no room for, counted by the ports.
    queue: Arc<AtomicU64>,
    /// When the timers last ran, on the gate's clock.
    ticked_at: Duration,
}

impl<S: InputSink, R: FnMut() -> u64, C: FnMut() -> Duration> Core<S, R, C> {
    pub fn new(gate: Gate<S, R, C>, queue: Arc<AtomicU64>) -> Self {
        Core { gate, g: 0, queue, ticked_at: Duration::ZERO }
    }

    pub fn gate(&self) -> &Gate<S, R, C> {
        &self.gate
    }

    pub fn gate_mut(&mut self) -> &mut Gate<S, R, C> {
        &mut self.gate
    }

    /// When the gate's timers are next due, if anything waits.
    pub fn next_tick(&self) -> Option<Duration> {
        self.gate.next_tick()
    }

    /// Whether the timers are due at `now`: the gate's next time has come, or nothing waits, or
    /// control is on and `LONGEST_WAIT` has passed since the last tick. The last keeps the stopped
    /// mark read while the phone holds something and its heartbeats keep moving silence on: a
    /// heartbeat with nothing new presses nothing, so it never reads the mark itself.
    pub fn tick_due(&self, now: Duration) -> bool {
        self.next_tick().is_none_or(|due| due <= now) || (self.gate.is_on() && self.since_tick(now) >= LONGEST_WAIT)
    }

    /// How long the thread may wait for a message at `now`: never past the gate's next time, nor,
    /// while control is on, past `LONGEST_WAIT` after the last tick.
    pub fn wait(&self, now: Duration) -> Duration {
        let mut wait = self.next_tick().map_or(LONGEST_WAIT, |due| due.saturating_sub(now)).min(LONGEST_WAIT);
        if self.gate.is_on() {
            wait = wait.min(LONGEST_WAIT.saturating_sub(self.since_tick(now)));
        }
        wait
    }

    fn since_tick(&self, now: Duration) -> Duration {
        now.saturating_sub(self.ticked_at)
    }

    /// The grant whose counts are kept, if one stands.
    pub fn grant(&self) -> Option<u64> {
        (self.g != 0).then_some(self.g)
    }

    /// Does one piece of work.
    pub fn work(&mut self, work: Work) -> Vec<Out> {
        let mut out = Vec::new();
        match work {
            Work::Order(InputOrder::SelfCheck { g, w, h }) => {
                // The double-click time is asked only once the self-check has passed.
                let sink = self.gate.sink_mut();
                let result = sink.self_check(w, h).map(|()| sink.double_click());
                out.push(Out::Note(FromInput::SelfChecked { g, result }));
            }
            Work::Order(InputOrder::Begin { g, can, epoch, w, h, quiet }) => self.begin((g, can, epoch), (w, h), quiet, &mut out),
            Work::Order(InputOrder::Suspend(trigger)) => {
                let answer = self.gate.suspend(trigger);
                self.answer(self.g, answer, &mut out);
            }
            Work::Order(InputOrder::End(trigger)) => {
                let answer = self.gate.end(trigger);
                self.answer(self.g, answer, &mut out);
            }
            #[cfg(any(feature = "dev", feature = "inject"))]
            Work::Order(InputOrder::Move { n, to }) => {
                let (result, answer) = self.gate.stand_on(to);
                self.answer(self.g, answer, &mut out);
                out.push(Out::Note(FromInput::Moved { n, result }));
            }
            #[cfg(any(feature = "dev", feature = "inject"))]
            Work::Order(InputOrder::LockOpen { n, key }) => {
                let result = self.gate.lock_open(key);
                out.push(Out::Note(FromInput::LockPressed { n, key, result }));
            }
            // Only the inp of the grant whose counts are kept is read: a packet from an older
            // grant's, still in the inbox, may hold an epoch the new grant also has.
            Work::Packet { g, .. } if g != self.g || g == 0 => self.gate.not_this_grants(),
            Work::Packet { g, bytes, arrived } => match self.gate.handle(&bytes, arrived) {
                Outcome::Discarded(_) => {}
                Outcome::Answered(answer) => self.answer(g, Some(answer), &mut out),
                Outcome::Ends(ending, answer) => {
                    self.answer(g, answer, &mut out);
                    // A stop was raised by whoever stopped: the session knows. The 8th bad packet
                    // is this thread's own finding.
                    if ending == Ending::Protocol && self.g != 0 {
                        out.push(Out::Note(FromInput::Ended { g: self.g, why: InputEnd::Protocol }));
                    }
                }
            },
            Work::Closed { g } => {
                // `inp` is gone: no answer can go. The phone ends control on its side.
                if g == self.g {
                    let _ = self.gate.suspend(Trigger::Link);
                }
            }
            Work::CloseInp { g } => out.push(Out::CloseInp { g }),
            Work::TryNow => {
                let ticked = self.gate.try_now();
                self.ticked(ticked, &mut out);
            }
            Work::Reach(reach) => self.gate.set_reach(reach),
            Work::Parts(parts) => self.gate.sink_mut().set_parts(&parts),
            Work::FaceOver(face) => self.gate.face_over(face),
        }
        self.after(&mut out);
        out
    }

    /// The timers at `now`: silence, the stopped mark with no packet, the read-backs and the owed
    /// list.
    pub fn tick(&mut self, now: Duration) -> Vec<Out> {
        self.ticked_at = now;
        let mut out = Vec::new();
        let ticked = self.gate.tick();
        self.ticked(ticked, &mut out);
        self.after(&mut out);
        out
    }

    /// The guard's work after a failure: release all, and the grant ends as failed.
    pub fn fail(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        let live = self.gate.is_live();
        let answer = log::catching(AssertUnwindSafe(|| self.gate.end(Trigger::Failure))).ok().flatten();
        self.answer(self.g, answer, &mut out);
        if live && self.g != 0 {
            out.push(Out::Note(FromInput::Ended { g: self.g, why: InputEnd::Failed }));
        }
        self.after(&mut out);
        out
    }

    /// Development only: the counts so far, while a grant stands.
    #[cfg(feature = "dev")]
    pub fn now(&self) -> Option<FromInput> {
        let g = self.grant()?;
        Some(FromInput::Now { g, counters: self.gate.counters().clone(), queue: self.queue.load(Ordering::Relaxed) })
    }

    /// An epoch of grant `g`, on a `w` by `h` picture, with its quiet time.
    fn begin(&mut self, (g, can, epoch): (u64, Can, u16), (w, h): (u32, u32), quiet: Duration, out: &mut Vec<Out>) {
        if self.g != g {
            // The grant before is over, if its counts weren't given yet. What came between two
            // grants belongs to neither.
            self.counted(out);
            let _ = self.gate.take_counters();
            self.queue.store(0, Ordering::Relaxed);
        }
        self.g = g;
        match self.gate.begin_with(g, can, epoch, w, h, quiet) {
            Ok(()) => {}
            Err(NoStart::SelfCheck(part)) => out.push(Out::Note(FromInput::Ended { g, why: InputEnd::SelfCheck(part) })),
            Err(NoStart::Numbers | NoStart::Place) => out.push(Out::Note(FromInput::Ended { g, why: InputEnd::Failed })),
        }
    }

    fn answer(&self, g: u64, answer: Option<Answer>, out: &mut Vec<Out>) {
        if let Some(answer) = answer {
            out.push(Out::Answer { g, bytes: write_answer(&answer) });
        }
    }

    fn ticked(&mut self, ticked: Ticked, out: &mut Vec<Out>) {
        self.answer(self.g, ticked.answer, out);
        if let Some(given_up) = ticked.given_up {
            out.push(Out::Note(FromInput::GivenUp(given_up)));
        }
    }

    /// What the gate found of the lock goes to the session. Once the grant is over, its counts are
    /// given, once.
    fn after(&mut self, out: &mut Vec<Out>) {
        if let Some(locked) = self.gate.take_lock_read() {
            out.push(Out::Note(FromInput::LockRead { locked }));
        }
        if !self.gate.is_live() {
            self.counted(out);
        }
    }

    fn counted(&mut self, out: &mut Vec<Out>) {
        if self.g == 0 {
            return;
        }
        let counters = self.gate.take_counters();
        let queue = self.queue.swap(0, Ordering::Relaxed);
        out.push(Out::Note(FromInput::Counted { g: self.g, counters, queue }));
        self.g = 0;
    }
}

/// Runs `work` with a guard round it: if it fails, everything held is released before anything
/// else, and the grant ends as failed. The thread goes on, except in the core's mode, where the
/// program then ends (`log::caught`).
pub fn guarded<S, R, C>(core: &mut Core<S, R, C>, work: impl FnOnce(&mut Core<S, R, C>) -> Vec<Out>) -> Vec<Out>
where
    S: InputSink,
    R: FnMut() -> u64,
    C: FnMut() -> Duration,
{
    match log::catching(AssertUnwindSafe(|| work(&mut *core))) {
        Ok(out) => out,
        Err(_) => {
            let out = core.fail();
            log::caught("input");
            out
        }
    }
}

/// The input thread, as the session's thread holds it.
pub struct InputThread {
    inbox: Sender<ToInput>,
    waiting: Arc<AtomicUsize>,
    queue: Arc<AtomicU64>,
    thread: Option<thread::JoinHandle<()>>,
}

impl InputThread {
    /// The way in for grant `g`'s `inp`, for the link.
    pub fn port(&self, g: u64) -> InpPort {
        InpPort::new(g, self.inbox.clone(), Arc::clone(&self.waiting), Arc::clone(&self.queue))
    }

    /// Hands the thread a message. False once it is gone.
    pub fn send(&self, message: ToInput) -> bool {
        self.inbox.send(message).is_ok()
    }

    /// The thread releases all and ends: waits at most `most` for it. Whether it ended in time.
    pub fn quit(mut self, most: Duration) -> bool {
        self.end_within(most)
    }

    fn end_within(&mut self, most: Duration) -> bool {
        let _ = self.inbox.send(ToInput::Quit);
        let Some(thread) = self.thread.take() else { return true };
        let until = Instant::now() + most;
        while !thread.is_finished() && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        if !thread.is_finished() {
            return false;
        }
        let _ = thread.join();
        true
    }
}

/// How long a drop waits for the thread's release all, as a quit does.
const DROP_WAIT: Duration = Duration::from_secs(1);

impl Drop for InputThread {
    /// The thread releases all and ends; waits for it at most `DROP_WAIT`. A drop comes when the
    /// session's thread ends without a quit, a panic among the ways.
    fn drop(&mut self) {
        self.end_within(DROP_WAIT);
    }
}

/// Starts the input thread. The sink is made on the thread. The gate reads the kill switch's
/// `stopped` mark and its close mark, and its clock is the time since `time_base`, as the packets'
/// arrival times are.
/// Its first epoch starts at `reach`. `notes` is called on the thread and must not block.
pub fn spawn<S, M>(
    make_sink: M,
    kill: KillSwitch,
    time_base: Instant,
    reach: Reach,
    notes: impl Fn(FromInput) + Send + 'static,
) -> io::Result<InputThread>
where
    S: InputSink,
    M: FnOnce() -> S + Send + 'static,
{
    let (inbox, messages) = mpsc::channel();
    let waiting = Arc::new(AtomicUsize::new(0));
    let queue = Arc::new(AtomicU64::new(0));
    let (thread_waiting, thread_queue) = (Arc::clone(&waiting), Arc::clone(&queue));
    let thread = thread::Builder::new().name("input".into()).spawn(move || {
        let marks = kill.clone();
        let stopped = move || kill.stopped();
        let clock = move || time_base.elapsed();
        let mut gate = Gate::new(make_sink(), stopped, clock);
        gate.read_closed(Box::new(move || marks.closed_face()));
        gate.set_reach(reach);
        let mut core = Core::new(gate, thread_queue);
        run(&mut core, &messages, &thread_waiting, time_base, &notes);
    })?;
    Ok(InputThread { inbox, waiting, queue, thread: Some(thread) })
}

/// The thread's loop: each message, the timers when due, until `Quit` or every sender is gone.
fn run<S, R, C>(
    core: &mut Core<S, R, C>,
    messages: &Receiver<ToInput>,
    waiting: &AtomicUsize,
    time_base: Instant,
    notes: &dyn Fn(FromInput),
) where
    S: InputSink,
    R: FnMut() -> u64,
    C: FnMut() -> Duration,
{
    let mut link: Option<LinkSender> = None;
    #[cfg(feature = "dev")]
    let mut next_print = Instant::now() + Duration::from_secs(1);
    loop {
        let wait = core.wait(time_base.elapsed());
        let work = match messages.recv_timeout(wait) {
            Ok(ToInput::Order(order)) => Some(Work::Order(order)),
            Ok(ToInput::Packet { g, bytes, at }) => {
                waiting.fetch_sub(1, Ordering::SeqCst);
                Some(Work::Packet { g, bytes, arrived: at.saturating_duration_since(time_base) })
            }
            Ok(ToInput::Closed { g }) => Some(Work::Closed { g }),
            Ok(ToInput::CloseInp { g }) => Some(Work::CloseInp { g }),
            Ok(ToInput::TryNow) => Some(Work::TryNow),
            Ok(ToInput::Reach(reach)) => Some(Work::Reach(reach)),
            Ok(ToInput::Parts(parts)) => Some(Work::Parts(parts)),
            Ok(ToInput::FaceOver(face)) => Some(Work::FaceOver(face)),
            Ok(ToInput::Link(new)) => {
                link = Some(new);
                continue;
            }
            Err(RecvTimeoutError::Timeout) => None,
            Ok(ToInput::Quit) | Err(RecvTimeoutError::Disconnected) => {
                let out = guarded(core, |core| core.work(Work::Order(InputOrder::End(Trigger::Quit))));
                deliver(out, link.as_ref(), notes);
                return;
            }
        };
        let mut out = match work {
            Some(work) => guarded(core, move |core| core.work(work)),
            None => Vec::new(),
        };
        let now = time_base.elapsed();
        if core.tick_due(now) {
            out.extend(guarded(core, |core| core.tick(now)));
        }
        deliver(out, link.as_ref(), notes);
        #[cfg(feature = "dev")]
        if Instant::now() >= next_print {
            next_print = Instant::now() + Duration::from_secs(1);
            if let Some(now) = core.now() {
                notes(now);
            }
        }
    }
}

/// Sends the answers and the closes to the link that holds `inp` now, and the notes to the
/// session. The link writes an answer only on grant `g`'s own `inp`, and closes only that one.
fn deliver(out: Vec<Out>, link: Option<&LinkSender>, notes: &dyn Fn(FromInput)) {
    for out in out {
        match out {
            Out::Answer { g, bytes } => {
                if let Some(link) = link {
                    link.inp(g, bytes);
                }
            }
            Out::CloseInp { g } => {
                if let Some(link) = link {
                    link.close_inp(g);
                }
            }
            Out::Note(note) => notes(note),
        }
    }
}

/// How long `EndLines` waits for the other half of a grant's end.
pub const END_LINES_WAIT: Duration = Duration::from_secs(2);

/// `input_counters`' names for the refusals, in the order of `Reason::ALL`.
pub const REFUSED_FIELDS: [&str; 14] = [
    "refused_grant",
    "refused_cap",
    "refused_admin",
    "refused_desktop",
    "refused_own",
    "refused_nokey",
    "refused_full",
    "refused_mods",
    "refused_aim",
    "refused_nofocus",
    "refused_lock",
    "refused_failed",
    "refused_owed",
    "refused_wait",
];

/// `input_counters`' names for the releases, in the order of `Trigger::ALL`.
pub const RELEASED_FIELDS: [&str; 9] = [
    "released_silence",
    "released_rel",
    "released_epoch",
    "released_ended",
    "released_not_live",
    "released_pause",
    "released_link",
    "released_quit",
    "released_failure",
];

/// A count of keys or characters as the log may say it: a band, so a grant used only to type a
/// password doesn't log its length.
pub fn band(count: u64) -> &'static str {
    match count {
        0 => "0",
        1..=19 => "1-19",
        20..=199 => "20-199",
        _ => "200+",
    }
}

/// The `input_counters` line: counts by cause, all exact. Never what was typed or pressed.
pub fn counters_line(session: Option<Value>, g: u64, counters: &Counters, queue: u64) -> LogLine {
    let mut fields: Vec<(&'static str, Value)> = Vec::new();
    if let Some(session) = session {
        fields.push(("session", session));
    }
    fields.extend([
        ("grant", Value::from(g)),
        ("packets", counters.packets.into()),
        ("bad", counters.bad.into()),
        ("stale", counters.stale.into()),
        ("off", counters.off.into()),
        ("gap", counters.gap.into()),
        ("flood", counters.flood.into()),
        ("queue", queue.into()),
    ]);
    fields.extend(REFUSED_FIELDS.iter().zip(counters.refused).map(|(&name, count)| (name, Value::from(count))));
    fields.push(("moves_skipped", counters.moves_skipped.into()));
    fields.extend(RELEASED_FIELDS.iter().zip(counters.releases).map(|(&name, count)| (name, Value::from(count))));
    fields.extend([("aim_off", counters.aim_off.into()), ("stuck", counters.stuck.into())]);
    LogLine { event: "input_counters", fields }
}

/// `ctl_ended` with what was applied: moves, buttons and wheel as counts, keys and characters as
/// bands.
fn with_applied(mut line: LogLine, counters: &Counters) -> LogLine {
    line.fields.extend([
        ("moves", Value::from(counters.moves)),
        ("buttons", counters.buttons.into()),
        ("wheel", counters.wheel.into()),
        ("keys", band(counters.keys).into()),
        ("text_chars", band(counters.text_chars).into()),
    ]);
    line
}

/// A log line's number field.
fn number(line: &LogLine, name: &str) -> Option<u64> {
    line.fields.iter().find(|(key, _)| *key == name).and_then(|(_, value)| value.as_u64())
}

/// Joins the session's `ctl_ended` line with the input thread's counts for the same grant, so the
/// two lines are written together, `ctl_ended` first. Each half waits for the other for at most
/// `END_LINES_WAIT`, then goes as it is.
#[derive(Default)]
pub struct EndLines {
    lines: Vec<(u64, LogLine, Instant)>,
    counts: Vec<(u64, Counters, u64, Instant)>,
}

impl EndLines {
    /// The session's `ctl_ended`: the two lines, if the counts are in.
    pub fn ended(&mut self, line: LogLine, now: Instant) -> Vec<LogLine> {
        let g = number(&line, "grant").unwrap_or(0);
        match self.counts.iter().position(|(counted, ..)| *counted == g) {
            Some(at) => {
                let (_, counters, queue, _) = self.counts.remove(at);
                join(line, g, &counters, queue)
            }
            None => {
                self.lines.push((g, line, now));
                Vec::new()
            }
        }
    }

    /// The input thread's counts: the two lines, if the session's line is in.
    pub fn counted(&mut self, g: u64, counters: Counters, queue: u64, now: Instant) -> Vec<LogLine> {
        match self.lines.iter().position(|(ended, ..)| *ended == g) {
            Some(at) => {
                let (_, line, _) = self.lines.remove(at);
                join(line, g, &counters, queue)
            }
            None => {
                self.counts.push((g, counters, queue, now));
                Vec::new()
            }
        }
    }

    /// Each half that waited `END_LINES_WAIT` goes as it is.
    pub fn overdue(&mut self, now: Instant) -> Vec<LogLine> {
        let due = |at: &Instant| now.saturating_duration_since(*at) >= END_LINES_WAIT;
        let mut out = Vec::new();
        let (late, kept): (Vec<_>, Vec<_>) = self.lines.drain(..).partition(|(_, _, at)| due(at));
        self.lines = kept;
        out.extend(late.into_iter().map(|(_, line, _)| line));
        let (late, kept): (Vec<_>, Vec<_>) = self.counts.drain(..).partition(|(.., at)| due(at));
        self.counts = kept;
        out.extend(late.into_iter().map(|(g, counters, queue, _)| counters_line(None, g, &counters, queue)));
        out
    }

    /// Whether a half waits for the other.
    pub fn waiting(&self) -> bool {
        !self.lines.is_empty() || !self.counts.is_empty()
    }

    /// Everything still waiting, as it is: on the way out.
    pub fn flush(&mut self) -> Vec<LogLine> {
        self.overdue(Instant::now() + END_LINES_WAIT)
    }
}

/// `ctl_ended` with what was applied, then `input_counters` with the line's session.
fn join(line: LogLine, g: u64, counters: &Counters, queue: u64) -> Vec<LogLine> {
    let session = line.fields.iter().find(|(key, _)| *key == "session").map(|(_, value)| value.clone());
    vec![with_applied(line, counters), counters_line(session, g, counters, queue)]
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use serde_json::Value;

    use super::*;
    use crate::control::InputEnd;
    use crate::input::gate::{BAD_MOST, Can, Counters, Gate, SILENCE, Trigger};
    use crate::input::keys::{LEFT_ALT, LEFT_CTRL};
    use crate::input::sink::{Call, InputSink, Recorder, StopScript};
    use crate::input::target::{Found, Readable, Target};
    use crate::input::wire::{Button, Event, KeyAction, Packet, Reason, write_packet};
    use crate::log::LogLine;

    const W: u32 = 1920;
    const H: u32 = 1080;

    type TestCore<S> = Core<S, Box<dyn FnMut() -> u64>, Box<dyn FnMut() -> Duration>>;

    /// A clock the test moves by hand.
    #[derive(Clone, Default)]
    struct Hand(Rc<Cell<Duration>>);

    impl Hand {
        fn now(&self) -> Duration {
            self.0.get()
        }
        fn pass(&self, by: Duration) {
            self.0.set(self.0.get() + by);
        }
    }

    fn core_with<S: InputSink>(sink: S, stopped: Box<dyn FnMut() -> u64>, hand: &Hand) -> (TestCore<S>, Arc<AtomicU64>) {
        let clock = hand.clone();
        let queue = Arc::new(AtomicU64::new(0));
        let gate = Gate::new(sink, stopped, Box::new(move || clock.now()) as Box<dyn FnMut() -> Duration>);
        (Core::new(gate, Arc::clone(&queue)), queue)
    }

    fn core(hand: &Hand) -> TestCore<Recorder> {
        core_with(Recorder::default(), Box::new(|| 0), hand).0
    }

    fn begin(g: u64, epoch: u16) -> Work {
        Work::Order(InputOrder::Begin { g, can: Can::ALL, epoch, w: W, h: H, quiet: Duration::ZERO })
    }

    /// A packet of epoch `epoch` holding `events`, numbered from `first`.
    fn packet(g: u64, epoch: u16, pkt: u32, first: u32, events: Vec<Event>, hand: &Hand) -> Work {
        let next = first + events.len() as u32;
        let (buttons, keys) = held_after(&events);
        let packet = Packet { epoch, pkt, next, place: None, buttons, keys, events };
        Work::Packet { g, bytes: write_packet(&packet), arrived: hand.now() }
    }

    /// What the phone holds after its events: buttons down and modifiers down.
    fn held_after(events: &[Event]) -> (u8, Vec<u8>) {
        let (mut buttons, mut keys) = (0u8, Vec::new());
        for event in events {
            match event {
                Event::Button { button, down: true, .. } => buttons |= button.bit(),
                Event::Button { button, down: false, .. } => buttons &= !button.bit(),
                Event::Key { code, action: KeyAction::Down } => keys.push(*code),
                Event::Key { code, action: KeyAction::Up } => keys.retain(|held| held != code),
                _ => {}
            }
        }
        keys.sort_unstable();
        (buttons, keys)
    }

    fn press() -> Vec<Event> {
        vec![
            Event::Key { code: LEFT_CTRL, action: KeyAction::Down },
            Event::Button { button: Button::Primary, down: true, x: 100, y: 100 },
        ]
    }

    fn answers(out: &[Out]) -> Vec<u64> {
        out.iter().filter_map(|out| if let Out::Answer { g, .. } = out { Some(*g) } else { None }).collect()
    }

    fn notes(out: &[Out]) -> Vec<FromInput> {
        out.iter().filter_map(|out| if let Out::Note(note) = out { Some(note.clone()) } else { None }).collect()
    }

    fn counted(out: &[Out]) -> Option<(u64, Counters, u64)> {
        notes(out).into_iter().find_map(|note| match note {
            FromInput::Counted { g, counters, queue } => Some((g, counters, queue)),
            _ => None,
        })
    }

    #[test]
    fn the_self_check_is_the_sinks_and_comes_back_for_its_grant() {
        let hand = Hand::default();
        let mut core = core(&hand);
        let out = core.work(Work::Order(InputOrder::SelfCheck { g: 3, w: W, h: H }));
        assert_eq!(out, [Out::Note(FromInput::SelfChecked { g: 3, result: Ok(None) })]);
        core.gate_mut().sink_mut().self_check = Err(2);
        let out = core.work(Work::Order(InputOrder::SelfCheck { g: 4, w: W, h: H }));
        assert_eq!(out, [Out::Note(FromInput::SelfChecked { g: 4, result: Err(2) })]);
        assert!(core.gate().sink().calls.is_empty(), "a self-check presses nothing");
    }

    #[test]
    fn a_passed_self_check_carries_the_sinks_double_click_time() {
        let hand = Hand::default();
        let mut core = core(&hand);
        // A sink that can say: the time goes with the pass, for the grant's `dbl`.
        core.gate_mut().sink_mut().double_click = Some(350);
        let out = core.work(Work::Order(InputOrder::SelfCheck { g: 3, w: W, h: H }));
        assert_eq!(out, [Out::Note(FromInput::SelfChecked { g: 3, result: Ok(Some(350)) })]);
        // A self-check that failed says its part, and no time.
        core.gate_mut().sink_mut().self_check = Err(1);
        let out = core.work(Work::Order(InputOrder::SelfCheck { g: 4, w: W, h: H }));
        assert_eq!(out, [Out::Note(FromInput::SelfChecked { g: 4, result: Err(1) })]);
        // A sink that can't say, as the recorder and the model can't by themselves: none.
        let sink = core.gate_mut().sink_mut();
        (sink.self_check, sink.double_click) = (Ok(()), None);
        let out = core.work(Work::Order(InputOrder::SelfCheck { g: 5, w: W, h: H }));
        assert_eq!(out, [Out::Note(FromInput::SelfChecked { g: 5, result: Ok(None) })]);
        assert!(core.gate().sink().calls.is_empty(), "a self-check presses nothing");
    }

    #[test]
    fn packets_reach_the_sink_and_each_is_answered_on_its_grants_inp() {
        let hand = Hand::default();
        let mut core = core(&hand);
        assert!(core.work(begin(1, 1)).is_empty());
        let out = core.work(packet(1, 1, 1, 1, press(), &hand));
        assert_eq!(answers(&out), [1]);
        let Out::Answer { bytes, .. } = &out[0] else { panic!("{out:?}") };
        assert_eq!(bytes[0], crate::input::wire::ANSWER_TYPE);
        assert_eq!(core.gate().sink().held(), (Button::Primary.bit(), &[LEFT_CTRL][..]));
        // A packet of another epoch: dropped, counted, not answered.
        assert!(core.work(packet(1, 7, 2, 3, vec![], &hand)).is_empty());
        assert_eq!(core.gate().counters().stale, 1);
    }

    #[test]
    fn a_begins_quiet_time_reaches_the_gate() {
        let hand = Hand::default();
        let mut core = core(&hand);
        core.work(begin(1, 1));
        core.work(Work::Order(InputOrder::Suspend(Trigger::Pause)));
        let quiet = Work::Order(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 2, w: W, h: H, quiet: Duration::from_millis(500) });
        assert!(core.work(quiet).is_empty());
        assert_eq!(answers(&core.work(packet(1, 2, 1, 1, press(), &hand))), [1]);
        assert!(core.gate().sink().acts().is_empty(), "{:?}", core.gate().sink().acts());
        assert_eq!(core.gate().counters().refused(Reason::Wait), 2);
        hand.pass(Duration::from_millis(500));
        core.work(packet(1, 2, 2, 3, press(), &hand));
        assert_eq!(core.gate().sink().held(), (Button::Primary.bit(), &[LEFT_CTRL][..]));
    }

    #[test]
    fn a_packet_from_another_grants_inp_is_dropped_unread_and_counted_stale() {
        let hand = Hand::default();
        let mut core = core(&hand);
        // No grant yet.
        assert!(core.work(packet(1, 1, 1, 1, press(), &hand)).is_empty());
        // Grant 2 begins at epoch 1, as a grant of a new session does. A packet still in the inbox
        // from grant 1's inp holds epoch 1 too: it isn't read, pressed or answered.
        core.work(begin(1, 1));
        core.work(begin(2, 1));
        let out = core.work(packet(1, 1, 1, 1, press(), &hand));
        assert!(out.is_empty(), "{out:?}");
        assert!(core.gate().sink().acts().is_empty(), "{:?}", core.gate().sink().acts());
        let counters = core.gate().counters();
        assert_eq!((counters.packets, counters.stale, counters.bad), (1, 1, 0));
        // Grant 2's own packet goes.
        let out = core.work(packet(2, 1, 1, 1, press(), &hand));
        assert_eq!(answers(&out), [2]);
        assert_eq!(core.gate().sink().held(), (Button::Primary.bit(), &[LEFT_CTRL][..]));
        // Once grant 2's counts are given, its own inp's late packets are dropped too.
        core.work(Work::Order(InputOrder::End(Trigger::Ended)));
        assert!(core.work(packet(2, 1, 2, 3, vec![], &hand)).is_empty());
    }

    #[test]
    fn a_grants_end_releases_all_answers_then_gives_its_counts() {
        let hand = Hand::default();
        let mut core = core(&hand);
        core.work(begin(2, 1));
        core.work(packet(2, 1, 1, 1, press(), &hand));
        let out = core.work(Work::Order(InputOrder::End(Trigger::Ended)));
        core.gate().sink().assert_released();
        assert_eq!(answers(&out), [2]);
        let (g, counters, queue) = counted(&out).expect("the counts");
        assert_eq!((g, counters.buttons, counters.keys, counters.packets, queue), (2, 1, 1, 1, 0));
        assert_eq!(counters.releases(Trigger::Ended), 1);
        // The close of inp goes after the end's answer, in the order asked.
        assert_eq!(core.work(Work::CloseInp { g: 2 }), [Out::CloseInp { g: 2 }]);
        // Once over, the counts aren't given again, and the next grant starts afresh.
        assert!(counted(&core.work(Work::Order(InputOrder::End(Trigger::Ended)))).is_none());
        core.work(begin(3, 2));
        assert_eq!(core.gate().counters().packets, 0);
    }

    #[test]
    fn a_new_grant_gives_the_counts_of_the_one_before() {
        let hand = Hand::default();
        let mut core = core(&hand);
        core.work(begin(1, 1));
        core.work(packet(1, 1, 1, 1, press(), &hand));
        let out = core.work(begin(2, 2));
        assert_eq!(counted(&out).map(|(g, counters, _)| (g, counters.packets)), Some((1, 1)));
        core.gate().sink().assert_released();
        assert!(core.gate().is_on());
    }

    #[test]
    fn the_eighth_bad_packet_ends_the_grant_for_protocol() {
        let hand = Hand::default();
        let mut core = core(&hand);
        core.work(begin(5, 1));
        core.work(packet(5, 1, 1, 1, press(), &hand));
        let mut out = Vec::new();
        for _ in 0..BAD_MOST {
            out = core.work(Work::Packet { g: 5, bytes: vec![2, 1, 1, 0, 0], arrived: hand.now() });
        }
        assert!(notes(&out).contains(&FromInput::Ended { g: 5, why: InputEnd::Protocol }), "{out:?}");
        assert_eq!(counted(&out).map(|(g, counters, _)| (g, counters.bad)), Some((5, u64::from(BAD_MOST))));
        core.gate().sink().assert_released();
    }

    #[test]
    fn an_epoch_that_cant_start_ends_the_grant_with_why() {
        let hand = Hand::default();
        let mut core = core(&hand);
        core.gate_mut().sink_mut().self_check = Err(3);
        let out = core.work(begin(6, 1));
        assert_eq!(notes(&out)[0], FromInput::Ended { g: 6, why: InputEnd::SelfCheck(3) });
        assert_eq!(counted(&out).map(|(g, ..)| g), Some(6));
        // Numbers that could bring old events back.
        let mut core = self::core(&hand);
        let out = core.work(begin(7, 0));
        assert_eq!(notes(&out)[0], FromInput::Ended { g: 7, why: InputEnd::Failed });
    }

    #[test]
    fn the_stopped_mark_is_read_before_every_event_and_stops_the_grant() {
        let hand = Hand::default();
        let stop = StopScript::new(3, 9);
        let reader = Rc::clone(&stop);
        let mut recorder = Recorder::default();
        recorder.stop = Some(Rc::clone(&stop));
        let (mut core, _) = core_with(recorder, Box::new(move || reader.read()), &hand);
        core.work(begin(9, 1));
        let events = vec![
            Event::Key { code: LEFT_CTRL, action: KeyAction::Down },
            Event::Button { button: Button::Primary, down: true, x: 10, y: 10 },
            Event::Button { button: Button::Secondary, down: true, x: 10, y: 10 },
            Event::Wheel { dx: 0, dy: 120, x: 10, y: 10 },
        ];
        let out = core.work(packet(9, 1, 1, 1, events, &hand));
        let sink = core.gate().sink();
        assert!(sink.a_read_before_each_act());
        assert!(sink.ups_only_after_stop());
        sink.assert_released();
        assert!(stop.seen());
        // The session raised the mark itself, so it isn't told: only the counts come.
        assert!(!notes(&out).iter().any(|note| matches!(note, FromInput::Ended { .. })), "{out:?}");
        assert_eq!(counted(&out).map(|(g, ..)| g), Some(9));
        assert!(!core.gate().is_on());
    }

    #[test]
    fn the_timer_releases_after_silence_and_sees_a_stop_with_no_packet() {
        let hand = Hand::default();
        let mark = Rc::new(Cell::new(0u64));
        let read = Rc::clone(&mark);
        let (mut core, _) = core_with(Recorder::default(), Box::new(move || read.get()), &hand);
        core.work(begin(1, 1));
        core.work(packet(1, 1, 1, 1, press(), &hand));
        // Silence is looked for at least every 50 ms while anything is held.
        let due = core.next_tick().expect("a tick is due while something is held");
        assert_eq!(due, hand.now() + SILENCE);
        hand.pass(SILENCE);
        let out = core.tick(hand.now());
        core.gate().sink().assert_released();
        assert_eq!(answers(&out), [1], "the phone is told");
        assert!(core.gate().is_on(), "control stays on after a silence");
        // A stop with no packet: the next tick ends the grant.
        mark.set(1);
        hand.pass(LONGEST_WAIT);
        let out = core.tick(hand.now());
        assert!(!core.gate().is_on());
        assert_eq!(counted(&out).map(|(g, ..)| g), Some(1));
    }

    #[test]
    fn the_stopped_mark_is_read_every_50_ms_while_heartbeats_keep_coming() {
        let hand = Hand::default();
        let mark = Rc::new(Cell::new(0u64));
        let read = Rc::clone(&mark);
        let (mut core, _) = core_with(Recorder::default(), Box::new(move || read.get()), &hand);
        core.work(begin(1, 1));
        core.work(packet(1, 1, 1, 1, press(), &hand));
        // The phone holds and sends a heartbeat every 33 ms: the same held state, no events.
        // Silence never comes, and a heartbeat with nothing new presses nothing, so it never
        // reads the mark itself. The thread's loop, as `run` drives it.
        let beat = Duration::from_millis(33);
        let mut pkt = 2;
        let mut beat_once = |core: &mut TestCore<Recorder>| {
            hand.pass(beat);
            let (buttons, keys) = held_after(&press());
            let heartbeat = Packet { epoch: 1, pkt, next: 3, place: None, buttons, keys, events: vec![] };
            let mut out = core.work(Work::Packet { g: 1, bytes: write_packet(&heartbeat), arrived: hand.now() });
            pkt += 1;
            if core.tick_due(hand.now()) {
                out.extend(core.tick(hand.now()));
            }
            assert!(core.wait(hand.now()) <= LONGEST_WAIT);
            out
        };
        for _ in 0..30 {
            beat_once(&mut core);
        }
        assert!(core.gate().is_on(), "a second of heartbeats keeps control on");
        assert_eq!(core.gate().sink().held(), (Button::Primary.bit(), &[LEFT_CTRL][..]));

        // A stop at the PC: seen within 50 ms and a beat, while the heartbeats go on.
        mark.set(1);
        let raised = hand.now();
        let mut out = Vec::new();
        while core.gate().is_on() {
            assert!(hand.now() - raised <= LONGEST_WAIT + beat, "the stop wasn't seen in time");
            out = beat_once(&mut core);
        }
        core.gate().sink().assert_released();
        assert_eq!(counted(&out).map(|(g, ..)| g), Some(1));
        // The session raised the mark itself, so it isn't told.
        assert!(!notes(&out).iter().any(|note| matches!(note, FromInput::Ended { .. })), "{out:?}");
    }

    /// A core whose gate reads a close mark the test sets.
    fn core_with_faces(hand: &Hand) -> (TestCore<Recorder>, Rc<Cell<u64>>) {
        let mut core = self::core(hand);
        let closed = Rc::new(Cell::new(0u64));
        let read = Rc::clone(&closed);
        core.gate_mut().read_closed(Box::new(move || read.get()));
        (core, closed)
    }

    /// Full access, build step 3, Part G: a close asked of the face's window. From the moment its mark
    /// is up nothing more goes, in the epoch that runs and in any the session begins before it has
    /// heard of the close. The grant stands: once the session has dealt with that face's end, a new
    /// epoch goes on.
    #[test]
    fn a_close_holds_input_at_once_and_an_epoch_after_that_faces_end_goes_on() {
        let hand = Hand::default();
        let (mut core, closed) = core_with_faces(&hand);
        core.work(begin(1, 1));
        core.work(packet(1, 1, 1, 1, press(), &hand));
        assert!(!core.gate().sink().calls.is_empty());
        // Face 1 was asked to close. The next press finds it: what is held goes, and no press does.
        closed.set(1);
        let out = core.work(packet(1, 1, 2, 3, vec![Event::Key { code: LEFT_ALT, action: KeyAction::Down }], &hand));
        core.gate().sink().assert_released();
        assert!(!core.gate().is_on() && core.gate().is_live(), "held, and the grant stands");
        assert_eq!(answers(&out), [1], "the phone is told what was let go");
        assert!(notes(&out).is_empty(), "no end, and no counts yet: {out:?}");
        assert_eq!(core.gate().counters().releases(Trigger::NotLive), 1);
        // The session had not heard yet, and began an epoch: it lets nothing through.
        core.work(begin(1, 2));
        assert!(!core.gate().is_on());
        let calls = core.gate().sink().calls.len();
        assert!(core.work(packet(1, 2, 1, 1, press(), &hand)).is_empty());
        assert_eq!(core.gate().sink().calls.len(), calls);
        // It hears: suspended, then that face is over. Nothing goes until the next epoch.
        core.work(Work::Order(InputOrder::Suspend(Trigger::NotLive)));
        core.work(Work::FaceOver(1));
        assert!(!core.gate().is_on());
        // The new face showed its red icon: control is back, under the same grant.
        core.work(begin(1, 3));
        assert!(core.gate().is_on());
        core.work(packet(1, 3, 1, 1, press(), &hand));
        assert_eq!(core.gate().sink().held(), (Button::Primary.bit(), &[LEFT_CTRL][..]));
        // An old face's end said again changes nothing; the next face's close holds again.
        core.work(Work::FaceOver(0));
        assert!(core.gate().is_on());
        closed.set(2);
        hand.pass(LONGEST_WAIT);
        let out = core.tick(hand.now());
        core.gate().sink().assert_released();
        assert!(!core.gate().is_on() && core.gate().is_live());
        assert_eq!((answers(&out), notes(&out)), (vec![1], vec![]));
    }

    /// A stop beside a close is the stop: the grant ends, whichever mark the gate finds first.
    #[test]
    fn a_stop_beside_a_close_ends_the_grant() {
        for by_tick in [false, true] {
            let hand = Hand::default();
            let mark = Rc::new(Cell::new(0u64));
            let read = Rc::clone(&mark);
            let (mut core, _) = core_with(Recorder::default(), Box::new(move || read.get()), &hand);
            core.gate_mut().read_closed(Box::new(|| 1));
            core.work(Work::FaceOver(1));
            core.work(begin(1, 1));
            core.work(packet(1, 1, 1, 1, press(), &hand));
            core.gate_mut().read_closed(Box::new(|| 2));
            mark.set(1);
            hand.pass(LONGEST_WAIT);
            let next = packet(1, 1, 2, 3, vec![Event::Key { code: LEFT_ALT, action: KeyAction::Down }], &hand);
            let out = if by_tick { core.tick(hand.now()) } else { core.work(next) };
            core.gate().sink().assert_released();
            assert!(!core.gate().is_live(), "{by_tick}");
            assert_eq!(counted(&out).map(|(g, ..)| g), Some(1), "{by_tick}");
        }
    }

    #[test]
    fn the_wait_is_never_past_the_next_tick_or_50_ms_since_the_last_one() {
        let hand = Hand::default();
        let mut core = core(&hand);
        assert_eq!(core.wait(hand.now()), LONGEST_WAIT, "nothing waits");
        core.work(begin(1, 1));
        core.work(packet(1, 1, 1, 1, press(), &hand));
        core.tick(hand.now());
        // Silence is 500 ms off, but the stopped mark is looked at 50 ms after the last tick.
        hand.pass(Duration::from_millis(20));
        assert_eq!(core.wait(hand.now()), Duration::from_millis(30));
        assert!(!core.tick_due(hand.now()));
        hand.pass(Duration::from_millis(30));
        assert!(core.tick_due(hand.now()));
        assert_eq!(core.wait(hand.now()), Duration::ZERO);
    }

    #[test]
    fn inp_closed_by_the_phone_suspends_and_later_packets_are_off() {
        let hand = Hand::default();
        let mut core = core(&hand);
        core.work(begin(1, 1));
        core.work(packet(1, 1, 1, 1, press(), &hand));
        core.work(Work::Closed { g: 1 });
        core.gate().sink().assert_released();
        assert!(core.gate().is_live() && !core.gate().is_on());
        assert!(core.work(packet(1, 1, 2, 3, vec![], &hand)).is_empty());
        assert_eq!(core.gate().counters().off, 1);
        // Another grant's close changes nothing.
        core.work(begin(2, 2));
        core.work(Work::Closed { g: 1 });
        assert!(core.gate().is_on());
    }

    /// A recorder with one call changed: a wheel step panics in the middle of the work, or a
    /// release takes a while.
    struct Odd {
        inner: Recorder,
        wheel_panics: bool,
        release_takes: Duration,
    }

    impl Odd {
        fn panicky() -> Odd {
            Odd { inner: Recorder::default(), wheel_panics: true, release_takes: Duration::ZERO }
        }

        fn slow(release_takes: Duration) -> Odd {
            Odd { inner: Recorder::default(), wheel_panics: false, release_takes }
        }
    }

    impl InputSink for Odd {
        fn self_check(&mut self, w: u32, h: u32) -> Result<(), u8> {
            self.inner.self_check(w, h)
        }
        fn double_click(&mut self) -> Option<u32> {
            self.inner.double_click()
        }
        fn check(&mut self, target: Target) -> Found {
            self.inner.check(target)
        }
        fn move_to(&mut self, nx: u16, ny: u16) -> bool {
            self.inner.move_to(nx, ny)
        }
        fn button(&mut self, button: Button, down: bool, nx: u16, ny: u16) -> Result<(), Reason> {
            self.inner.button(button, down, nx, ny)
        }
        fn wheel(&mut self, dx: i16, dy: i16, nx: u16, ny: u16) -> Result<(), Reason> {
            if self.wheel_panics {
                panic!("the sink failed");
            }
            self.inner.wheel(dx, dy, nx, ny)
        }
        fn key(&mut self, code: u8, down: bool) -> Result<(), Reason> {
            self.inner.key(code, down)
        }
        fn key_taps(&mut self, code: u8, count: u8) -> Result<(), Reason> {
            self.inner.key_taps(code, count)
        }
        fn char_key(&mut self, unit: u16, shift_held: bool, win_held: bool) -> Result<(), Reason> {
            self.inner.char_key(unit, shift_held, win_held)
        }
        fn text(&mut self, units: &[u16]) -> Result<(), Reason> {
            self.inner.text(units)
        }
        fn release(&mut self, buttons: u8, keys: &[u8]) {
            std::thread::sleep(self.release_takes);
            self.inner.release(buttons, keys)
        }
        fn can_read(&mut self) -> Readable {
            self.inner.can_read()
        }
        fn still_down(&mut self, buttons: u8, keys: &[u8]) -> (u8, Vec<u8>) {
            self.inner.still_down(buttons, keys)
        }
        fn set_parts(&mut self, parts: &[u32]) {
            self.inner.set_parts(parts)
        }
        #[cfg(any(feature = "dev", feature = "inject"))]
        fn stand_on(&mut self, to: crate::desk::Desk) -> Result<(), u32> {
            self.inner.stand_on(to)
        }
        fn locked(&mut self) -> Option<bool> {
            self.inner.locked()
        }
    }

    /// Full access, build step 3: the order for a move is done in its place among the others, and
    /// its result comes back with its number.
    #[cfg(feature = "dev")]
    #[test]
    fn a_move_is_done_after_the_orders_before_it_and_its_result_comes_back() {
        use crate::desk::Desk;
        let hand = Hand::default();
        let mut core = core(&hand);
        core.work(begin(1, 1));
        core.work(packet(1, 1, 1, 1, press(), &hand));
        let before = core.gate().sink().calls.len();
        let out = core.work(Work::Order(InputOrder::Move { n: 7, to: Desk::Prompt }));
        // The answer first: what the phone held was let go of. The grant stands.
        assert_eq!(answers(&out), [1]);
        assert_eq!(notes(&out), [FromInput::Moved { n: 7, result: Ok(()) }]);
        let calls: Vec<Call> = core.gate().sink().calls[before..].iter().map(|recorded| recorded.call.clone()).collect();
        assert_eq!(calls, [Call::Stand(Desk::Prompt), Call::Release { buttons: 1, keys: vec![LEFT_CTRL] }]);
        assert!(core.gate().is_live() && !core.gate().is_on());
        // A move that fails says Windows' number, and the next epoch is refused: the grant ends.
        core.gate_mut().sink_mut().stands = Err(5);
        let out = core.work(Work::Order(InputOrder::Move { n: 8, to: Desk::Normal }));
        assert_eq!(notes(&out), [FromInput::Moved { n: 8, result: Err(5) }]);
        assert!(notes(&core.work(begin(1, 2))).contains(&FromInput::Ended { g: 1, why: InputEnd::Failed }));
    }

    /// Full access, build step 3, Part D: the gate shuts first, so nothing of the old epoch goes out
    /// during the move or after it, and release all follows the move, whether or not it worked.
    #[cfg(feature = "dev")]
    #[test]
    fn the_gate_is_shut_before_the_move_and_release_all_follows_it() {
        use crate::desk::Desk;
        for (stands, to) in [(Ok(()), Desk::Prompt), (Ok(()), Desk::Lock), (Ok(()), Desk::Signin), (Err(170), Desk::Prompt)] {
            let hand = Hand::default();
            let mut core = core(&hand);
            core.work(begin(1, 1));
            core.work(packet(1, 1, 1, 1, press(), &hand));
            core.gate_mut().sink_mut().stands = stands;
            let before = core.gate().sink().calls.len();
            let out = core.work(Work::Order(InputOrder::Move { n: 1, to }));
            assert_eq!(notes(&out), [FromInput::Moved { n: 1, result: stands }], "{to:?}");
            assert!(!core.gate().is_open() && !core.gate().is_on(), "{to:?}");
            // A press of the epoch before, on its way during the move, presses nothing.
            core.work(packet(1, 1, 2, 3, press(), &hand));
            let calls: Vec<Call> = core.gate().sink().calls[before..].iter().map(|recorded| recorded.call.clone()).collect();
            assert_eq!(calls, [Call::Stand(to), Call::Release { buttons: 1, keys: vec![LEFT_CTRL] }], "{to:?}");
            core.gate().sink().assert_released();
        }
    }

    /// The gate's second read of the lock at a prompt comes to the session, once.
    #[cfg(feature = "dev")]
    #[test]
    fn the_second_read_of_the_lock_comes_to_the_session() {
        let hand = Hand::default();
        let mut core = core(&hand);
        core.gate_mut().set_reach(Reach::Full);
        core.gate_mut().sink_mut().locked = Some(true);
        core.work(Work::Order(InputOrder::Move { n: 1, to: crate::desk::Desk::Prompt }));
        core.work(begin(1, 1));
        let out = core.work(packet(1, 1, 1, 1, press(), &hand));
        assert_eq!(notes(&out), [FromInput::LockRead { locked: true }]);
        let out = core.work(packet(1, 1, 2, 3, press(), &hand));
        assert_eq!(notes(&out), []);
        assert_eq!(core.gate().counters().buttons, 0);
    }

    /// Unlock from the phone: the order's one press, or why there was none, comes back with its
    /// number. There is no answer for an `inp`, and no grant.
    #[cfg(feature = "dev")]
    #[test]
    fn the_lock_open_order_answers_lock_pressed_with_its_n() {
        use crate::input::gate::LockPress;
        use crate::input::keys::LockKey;
        let hand = Hand::default();
        let mut core = core(&hand);
        let order = |n, key| Work::Order(InputOrder::LockOpen { n, key });
        core.gate_mut().sink_mut().locked = Some(true);
        for (n, key) in [(4, LockKey::Ctrl), (5, LockKey::Space)] {
            let out = core.work(order(n, key));
            assert_eq!(out, [Out::Note(FromInput::LockPressed { n, key, result: LockPress::Pressed(Found::Normal) })]);
        }
        let calls: Vec<Call> = core.gate().sink().calls.iter().map(|recorded| recorded.call.clone()).collect();
        assert_eq!(calls, [Call::Taps { code: LEFT_CTRL, count: 1 }, Call::Taps { code: LockKey::Space.code(), count: 1 }]);
        assert_eq!(core.grant(), None);
        // Unlocked meanwhile: no press, and the result says so.
        core.gate_mut().sink_mut().locked = Some(false);
        let out = core.work(order(6, LockKey::Space));
        assert_eq!(out, [Out::Note(FromInput::LockPressed { n: 6, key: LockKey::Space, result: LockPress::NotLocked })]);
        assert_eq!(core.gate().sink().calls.len(), 2);
    }

    #[test]
    fn quitting_waits_for_the_input_thread_to_release_all() {
        let kill = KillSwitch::default();
        let (tell, heard) = std::sync::mpsc::channel();
        let input = spawn(|| Odd::slow(Duration::from_millis(300)), kill.clone(), Instant::now(), Reach::Normal, move |note| {
            let _ = tell.send(note);
        })
        .expect("the input thread");
        kill.publish(1);
        assert!(input.send(ToInput::Order(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 1, w: W, h: H, quiet: Duration::ZERO })));
        let (buttons, keys) = held_after(&press());
        let packet = Packet { epoch: 1, pkt: 1, next: 3, place: None, buttons, keys, events: press() };
        assert!(input.port(1).deliver(write_packet(&packet), Instant::now()));
        // The helper quits with the button and the key held: the release, which takes a while
        // here, is done before `quit` comes back.
        assert!(input.quit(Duration::from_secs(5)), "the thread ended in time");
        let counted = heard.try_iter().find_map(|note| match note {
            FromInput::Counted { g, counters, .. } => Some((g, counters.buttons, counters.releases(Trigger::Quit))),
            _ => None,
        });
        assert_eq!(counted, Some((1, 1, 1)));
    }

    #[test]
    fn dropping_the_input_thread_waits_for_its_release_all() {
        // The session's thread can end by a panic during a grant: the input thread is then dropped,
        // not quit. The release, which takes a while here, is still done before the drop is over.
        let kill = KillSwitch::default();
        let (tell, heard) = std::sync::mpsc::channel();
        let input = spawn(|| Odd::slow(Duration::from_millis(300)), kill.clone(), Instant::now(), Reach::Normal, move |note| {
            let _ = tell.send(note);
        })
        .expect("the input thread");
        kill.publish(1);
        assert!(input.send(ToInput::Order(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 1, w: W, h: H, quiet: Duration::ZERO })));
        let (buttons, keys) = held_after(&press());
        let packet = Packet { epoch: 1, pkt: 1, next: 3, place: None, buttons, keys, events: press() };
        assert!(input.port(1).deliver(write_packet(&packet), Instant::now()));
        drop(input);
        let counted = heard.try_iter().find_map(|note| match note {
            FromInput::Counted { g, counters, .. } => Some((g, counters.buttons, counters.releases(Trigger::Quit))),
            _ => None,
        });
        assert_eq!(counted, Some((1, 1, 1)));
    }

    #[test]
    fn the_guard_releases_what_is_held_when_the_work_fails() {
        let hand = Hand::default();
        let (mut core, _) = core_with(Odd::panicky(), Box::new(|| 0), &hand);
        guarded(&mut core, |core| core.work(begin(4, 1)));
        let mut events = press();
        events.push(Event::Wheel { dx: 0, dy: 120, x: 100, y: 100 });
        let work = packet(4, 1, 1, 1, events, &hand);
        let out = guarded(&mut core, move |core| core.work(work));
        core.gate().sink().inner.assert_released();
        assert!(core.gate().sink().inner.acts().contains(&Call::Release { buttons: Button::Primary.bit(), keys: vec![LEFT_CTRL] }));
        assert_eq!(notes(&out)[0], FromInput::Ended { g: 4, why: InputEnd::Failed });
        let (g, counters, _) = counted(&out).expect("the counts");
        assert_eq!((g, counters.releases(Trigger::Failure)), (4, 1));
        // The thread goes on: the next grant works.
        guarded(&mut core, |core| core.work(begin(5, 2)));
        assert!(core.gate().is_on());
    }

    #[test]
    fn the_inbox_holds_64_packets_and_counts_the_rest() {
        let (sender, inbox) = std::sync::mpsc::channel();
        let (waiting, queue) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicU64::new(0)));
        let port = InpPort::new(1, sender, Arc::clone(&waiting), Arc::clone(&queue));
        for _ in 0..INBOX_PACKETS + 3 {
            assert!(port.deliver(vec![2], Instant::now()));
        }
        assert_eq!(inbox.try_iter().count(), INBOX_PACKETS);
        assert_eq!(queue.load(Ordering::Relaxed), 3);
        // Taken out, there is room again.
        waiting.store(0, Ordering::SeqCst);
        assert!(port.deliver(vec![2], Instant::now()));
        assert_eq!(inbox.try_iter().count(), 1);
        drop(inbox);
        assert!(!port.deliver(vec![2], Instant::now()), "the thread is gone");
    }

    #[test]
    fn the_queue_count_goes_with_the_grants_counts() {
        let hand = Hand::default();
        let (mut core, queue) = core_with(Recorder::default(), Box::new(|| 0), &hand);
        core.work(begin(1, 1));
        queue.store(5, Ordering::Relaxed);
        let out = core.work(Work::Order(InputOrder::End(Trigger::Link)));
        assert_eq!(counted(&out).map(|(_, _, queue)| queue), Some(5));
        assert_eq!(queue.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_reach_order_holds_from_the_next_epoch() {
        let hand = Hand::default();
        let (mut core, _) = core_with(Recorder::default(), Box::new(|| 0), &hand);
        core.work(begin(1, 1));
        assert!(core.work(Work::Reach(Reach::Full)).is_empty());
        assert_eq!(core.gate().reach(), Reach::Normal);
        core.work(begin(2, 1));
        assert_eq!(core.gate().reach(), Reach::Full);
    }

    #[test]
    fn the_parts_ids_go_to_the_sink_as_each_starts_and_ends() {
        let hand = Hand::default();
        let (mut core, _) = core_with(Recorder::default(), Box::new(|| 0), &hand);
        assert!(core.work(Work::Parts(vec![77, 78])).is_empty());
        assert_eq!(core.gate().sink().parts, [77, 78]);
        // During a grant too, and with nothing to say.
        core.work(begin(1, 1));
        assert!(core.work(Work::Parts(vec![77])).is_empty());
        assert_eq!(core.gate().sink().parts, [77]);
    }

    fn field<'a>(line: &'a LogLine, name: &str) -> Option<&'a Value> {
        line.fields.iter().find(|(key, _)| *key == name).map(|(_, value)| value)
    }

    fn ctl_ended(session: u64, g: u64) -> LogLine {
        LogLine {
            event: "ctl_ended",
            fields: vec![("session", session.into()), ("grant", g.into()), ("reason", "stop".into()), ("lasted_s", 4.into())],
        }
    }

    #[test]
    fn keys_and_text_are_logged_in_bands_only() {
        assert_eq!([0, 1, 19, 20, 199, 200, 5_000].map(band), ["0", "1-19", "1-19", "20-199", "20-199", "200+", "200+"]);
        for (i, reason) in Reason::ALL.iter().enumerate() {
            assert_eq!(REFUSED_FIELDS[i], format!("refused_{}", reason.name()));
        }
        for (i, trigger) in Trigger::ALL.iter().enumerate() {
            assert_eq!(RELEASED_FIELDS[i], format!("released_{}", trigger.name()));
        }
    }

    #[test]
    fn ctl_ended_and_input_counters_are_written_together() {
        let start = Instant::now();
        let counters = Counters { moves: 40, buttons: 3, wheel: 2, keys: 25, text_chars: 7, packets: 90, stale: 1, ..Counters::default() };
        // The session's line first, then the counts.
        let mut lines = EndLines::default();
        assert!(lines.ended(ctl_ended(4, 2), start).is_empty(), "held for the counts");
        let out = lines.counted(2, counters.clone(), 6, start);
        assert_eq!(out.iter().map(|line| line.event).collect::<Vec<_>>(), ["ctl_ended", "input_counters"]);
        let ended = &out[0];
        assert_eq!(field(ended, "reason"), Some(&Value::from("stop")));
        assert_eq!(field(ended, "moves"), Some(&Value::from(40)));
        assert_eq!(field(ended, "buttons"), Some(&Value::from(3)));
        assert_eq!(field(ended, "wheel"), Some(&Value::from(2)));
        assert_eq!(field(ended, "keys"), Some(&Value::from("20-199")));
        assert_eq!(field(ended, "text_chars"), Some(&Value::from("1-19")));
        let counts = &out[1];
        assert_eq!(field(counts, "session"), Some(&Value::from(4)));
        assert_eq!(field(counts, "grant"), Some(&Value::from(2)));
        assert_eq!(field(counts, "packets"), Some(&Value::from(90)));
        assert_eq!(field(counts, "stale"), Some(&Value::from(1)));
        assert_eq!(field(counts, "queue"), Some(&Value::from(6)));
        assert_eq!(field(counts, "refused_cap"), Some(&Value::from(0)));
        assert_eq!(field(counts, "released_silence"), Some(&Value::from(0)));
        // Never what was applied in input_counters: that is ctl_ended's, in bands.
        assert!(field(counts, "keys").is_none() && field(counts, "text_chars").is_none());

        // The counts first, then the session's line.
        let mut lines = EndLines::default();
        assert!(lines.counted(3, counters.clone(), 0, start).is_empty());
        assert_eq!(lines.ended(ctl_ended(5, 3), start).iter().map(|line| line.event).collect::<Vec<_>>(), ["ctl_ended", "input_counters"]);

        // One that waits past its time goes as it is.
        let mut lines = EndLines::default();
        assert!(!lines.waiting());
        assert!(lines.ended(ctl_ended(6, 8), start).is_empty());
        assert!(lines.waiting());
        assert!(lines.overdue(start + Duration::from_millis(500)).is_empty());
        let out = lines.overdue(start + END_LINES_WAIT);
        assert_eq!(out, [ctl_ended(6, 8)]);
        assert!(lines.counted(9, counters, 0, start).is_empty());
        let out = lines.overdue(start + END_LINES_WAIT);
        assert_eq!(out.iter().map(|line| line.event).collect::<Vec<_>>(), ["input_counters"]);
        assert!(lines.overdue(start + END_LINES_WAIT * 2).is_empty());
        assert!(!lines.waiting());
        assert!(lines.flush().is_empty());
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_thread_drives_the_model_and_answers_on_the_link() {
        use crate::control::KillSwitch;
        use crate::input::model::{ModelSink, Shared};
        use crate::link::rtc::{ToLink, detached_sender};

        let model = Shared::default();
        model.resize(W, H);
        let sink_model = model.clone();
        let kill = KillSwitch::default();
        let (tell, heard) = std::sync::mpsc::channel();
        // At full reach, as the development build starts.
        let input = spawn(move || ModelSink::new(sink_model), kill.clone(), Instant::now(), Reach::Full, move |note| {
            let _ = tell.send(note);
        })
        .expect("the input thread");
        let wait = Duration::from_secs(5);
        assert!(input.send(ToInput::Order(InputOrder::SelfCheck { g: 1, w: W, h: H })));
        assert_eq!(heard.recv_timeout(wait), Ok(FromInput::SelfChecked { g: 1, result: Ok(None) }));
        let (link, handed) = detached_sender();
        kill.publish(1);
        assert!(input.send(ToInput::Link(link)));
        assert!(input.send(ToInput::Order(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 1, w: W, h: H, quiet: Duration::ZERO })));
        let port = input.port(1);
        // Outside the pretend boxes, which would refuse it.
        let events = vec![Event::Button { button: Button::Primary, down: true, x: 100, y: 600 }];
        let packet = Packet { epoch: 1, pkt: 1, next: 2, place: Some((100, 600)), buttons: 1, keys: vec![], events };
        assert!(port.deliver(write_packet(&packet), Instant::now()));
        match handed.next(wait) {
            Some(ToLink::Inp { g: 1, bytes }) => assert_eq!(bytes[0], crate::input::wire::ANSWER_TYPE),
            _ => panic!("no answer on inp"),
        }
        assert_eq!(model.scene(Instant::now()).held, "Held: primary");
        // A stop at the PC: the thread sees the mark with no packet, and lets go.
        kill.raise();
        let deadline = Instant::now() + wait;
        while model.scene(Instant::now()).held != "Held: nothing" {
            assert!(Instant::now() < deadline, "the stop wasn't seen");
            std::thread::sleep(Duration::from_millis(10));
        }
        // The counts once a second may come first.
        let counted = loop {
            match heard.recv_timeout(wait) {
                Ok(FromInput::Now { .. }) => continue,
                other => break other,
            }
        };
        assert!(matches!(counted, Ok(FromInput::Counted { g: 1, .. })), "{counted:?}");
        assert!(input.send(ToInput::CloseInp { g: 1 }));
        let mut closed = false;
        while let Some(message) = handed.next(Duration::from_millis(500)) {
            closed |= matches!(message, ToLink::CloseInp { g: 1 });
        }
        assert!(closed, "the close went to the link");
        assert!(input.send(ToInput::Quit));
    }

    #[cfg(feature = "dev")]
    #[test]
    fn the_thread_sees_a_stop_while_heartbeats_keep_coming() {
        use crate::control::KillSwitch;
        use crate::input::model::{ModelSink, Shared};

        let model = Shared::default();
        model.resize(W, H);
        let sink_model = model.clone();
        let kill = KillSwitch::default();
        let input =
            spawn(move || ModelSink::new(sink_model), kill.clone(), Instant::now(), Reach::Normal, |_| {}).expect("the input thread");
        kill.publish(1);
        assert!(input.send(ToInput::Order(InputOrder::Begin { g: 1, can: Can::ALL, epoch: 1, w: W, h: H, quiet: Duration::ZERO })));
        let port = input.port(1);
        let events = vec![Event::Button { button: Button::Primary, down: true, x: 100, y: 600 }];
        let first = Packet { epoch: 1, pkt: 1, next: 2, place: Some((100, 600)), buttons: 1, keys: vec![], events };
        assert!(port.deliver(write_packet(&first), Instant::now()));
        let held = |model: &Shared| model.scene(Instant::now()).held;
        let deadline = Instant::now() + Duration::from_secs(5);
        while held(&model) != "Held: primary" {
            assert!(Instant::now() < deadline, "the press didn't land");
            std::thread::sleep(Duration::from_millis(5));
        }
        // Heartbeats every 20 ms, the button still held: silence never comes.
        let mut pkt = 2;
        let mut beat = || {
            let heartbeat = Packet { epoch: 1, pkt, next: 2, place: Some((100, 600)), buttons: 1, keys: vec![], events: vec![] };
            pkt += 1;
            assert!(port.deliver(write_packet(&heartbeat), Instant::now()));
            std::thread::sleep(Duration::from_millis(20));
        };
        for _ in 0..10 {
            beat();
        }
        assert_eq!(held(&model), "Held: primary");
        // A stop at the PC, with the heartbeats going on: the thread lets go well inside a second.
        kill.raise();
        let raised = Instant::now();
        while held(&model) != "Held: nothing" {
            assert!(raised.elapsed() < Duration::from_secs(1), "the stop wasn't seen while heartbeats came");
            beat();
        }
        assert!(input.send(ToInput::Quit));
    }
}
