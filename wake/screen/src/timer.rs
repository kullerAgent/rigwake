//! The Timer: the times the owner set on the phone for this PC to sleep and to wake, and when each
//! comes due. Design: docs/superpowers/specs/2026-12-23-rigwake-timer-design.md, "The rules".
//!
//! Pure: the clock, the PC's zone and all that is done outside (the file, the log, the sleep call,
//! Windows' wake timer) are handed in, so every rule is tested with none of them, and no test can
//! put a PC to sleep.

use std::thread;

use serde_json::{Map, Value};

use crate::envelope::{self, Down, Remembered, Sid};
use crate::json;
use crate::log::{LogLine, os_number};
use crate::session::{held_word, refusal_word};
use crate::signal::budget::Held;

const DAY_S: u64 = 86_400;
/// The minutes of a day: a time of day is below this.
const DAY_MINUTES: u16 = 1_440;
/// All seven days, Monday in the lowest bit.
const EVERY_DAY: u8 = 0b111_1111;

/// The PC's zone: how many seconds its local time is ahead of UTC at a moment (unix seconds), summer
/// time included. None when Windows can't say.
pub type Zone<'a> = &'a dyn Fn(u64) -> Option<i64>;

/// A time of day on picked days: the sleep rule or the wake rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    pub on: bool,
    /// Minutes after midnight, by the PC's own clock.
    pub at: u16,
    /// The days it holds on, one bit each, Monday in the lowest.
    pub days: u8,
}

impl Rule {
    /// The first moment after `after` at which this rule comes due, in unix seconds.
    pub fn next(&self, after: u64, zone: Zone) -> Option<u64> {
        if !self.on {
            return None;
        }
        let today = local_day(after, zone)?;
        // The same day a week on is looked at too: today's time may be over.
        (today..=today + 7)
            .filter(|day| self.days & 1 << weekday(*day) != 0)
            .filter_map(|day| moment(day, self.at, zone))
            .find(|at| *at > after)
    }

    /// The rule as the messages and the file hold it: `{"at":…,"days":…,"on":…}`.
    pub fn value(&self) -> Value {
        let fields = [("at", Value::from(self.at)), ("days", self.days.into()), ("on", self.on.into())];
        Value::Object(fields.into_iter().map(|(name, value)| (name.to_string(), value)).collect())
    }

    /// Reads exactly those three fields, each in its range.
    pub fn read(value: &Value) -> Option<Rule> {
        let fields = value.as_object().filter(|fields| fields.len() == 3)?;
        let at = u16::try_from(fields.get("at")?.as_u64()?).ok().filter(|at| *at < DAY_MINUTES)?;
        let days = u8::try_from(fields.get("days")?.as_u64()?).ok().filter(|days| *days <= EVERY_DAY)?;
        Some(Rule { on: fields.get("on")?.as_bool()?, at, days })
    }
}

/// The day the PC's calendar shows at the moment `at`, as whole days since 1 January 1970.
fn local_day(at: u64, zone: Zone) -> Option<i64> {
    Some((i64::try_from(at).ok()? + zone(at)?).div_euclid(DAY_S as i64))
}

/// What the PC's calendar and clock show at the moment `at`: the day of the week (Monday 0), the hour
/// and the minute.
pub fn on_the_clock(at: u64, zone: Zone) -> Option<(u8, u8, u8)> {
    let shown = i64::try_from(at).ok()?.checked_add(zone(at)?)?;
    let minute = shown.rem_euclid(DAY_S as i64) / 60;
    Some((weekday(shown.div_euclid(DAY_S as i64)), (minute / 60) as u8, (minute % 60) as u8))
}

/// The day of the week, Monday 0. 1 January 1970 was a Thursday.
fn weekday(day: i64) -> u8 {
    (day + 3).rem_euclid(7) as u8
}

/// The one moment at which the PC's clock shows `minutes` after midnight on `day`. A time that comes
/// twice, as summer time ends, is the first of the two. One the clock skips, as summer time begins, is
/// the moment it would have been without the change. So a rule has one moment a day, whatever the clock
/// does.
fn moment(day: i64, minutes: u16, zone: Zone) -> Option<u64> {
    let shown = day * DAY_S as i64 + i64::from(minutes) * 60;
    // What the clock is ahead of UTC a day before and a day after: they differ only around a change.
    let ahead = |at: i64| zone(u64::try_from(at).ok()?);
    let (before, after) = (ahead(shown - DAY_S as i64)?, ahead(shown + DAY_S as i64)?);
    let at = [before, after].into_iter().map(|offset| (shown - offset, offset)).find(|(at, offset)| ahead(*at) == Some(*offset));
    u64::try_from(at.map_or(shown - before, |(at, _)| at)).ok()
}

/// The whole set of times, as the phone sends it and as it is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times {
    /// One sleep once: its moment, in unix seconds.
    pub once: Option<u64>,
    pub sleep: Rule,
    pub wake: Rule,
}

impl Default for Times {
    /// Nothing set. The two times of day are only what a sheet shows before the owner picks one.
    fn default() -> Times {
        Times {
            once: None,
            sleep: Rule { on: false, at: 23 * 60 + 30, days: EVERY_DAY },
            wake: Rule { on: false, at: 8 * 60, days: EVERY_DAY },
        }
    }
}

/// The names of the three fields that hold the times, in the messages and in the file.
pub const TIMES_FIELDS: [&str; 3] = ["once", "sleep", "wake"];

impl Times {
    /// The first sleep after `after`, by the once or by the rule.
    pub fn next_sleep(&self, after: u64, zone: Zone) -> Option<u64> {
        self.once.filter(|once| *once > after).into_iter().chain(self.sleep.next(after, zone)).min()
    }

    /// The three fields, in the order of `TIMES_FIELDS`.
    pub fn fields(&self) -> [(&'static str, Value); 3] {
        let [once, sleep, wake] = TIMES_FIELDS;
        [(once, or_null(self.once)), (sleep, self.sleep.value()), (wake, self.wake.value())]
    }

    /// Reads the three fields from an object that has them: a once that is null or a whole number,
    /// and two rules.
    pub fn read(fields: &Map<String, Value>) -> Option<Times> {
        let [once, sleep, wake] = TIMES_FIELDS.map(|name| fields.get(name));
        Some(Times { once: number_or_null(once?)?, sleep: Rule::read(sleep?)?, wake: Rule::read(wake?)? })
    }
}

/// A number, or null for none.
pub fn or_null(number: Option<u64>) -> Value {
    number.map_or(Value::Null, Value::from)
}

/// Reads what `or_null` makes. The outer None: neither null nor a whole number.
fn number_or_null(value: &Value) -> Option<Option<u64>> {
    match value {
        Value::Null => Some(None),
        value => value.as_u64().map(Some),
    }
}

/// What `screen-timer.json` keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Kept {
    pub times: Times,
    /// Goes up at every change of the times. A set names the count it was built on.
    pub n: u64,
    /// Every sleep at or before this moment is dealt with: done, skipped, or older than the times.
    pub from: u64,
    /// The newest accepted `t` of a timer message, kept apart from `start`'s.
    pub heard: Option<u64>,
}

impl Kept {
    /// The newest sleep that has come due by `now` and isn't dealt with. Older ones go with it.
    fn due(&self, now: u64, zone: Zone) -> Option<u64> {
        let once = self.times.once.filter(|once| *once > self.from && *once <= now);
        // A rule comes due at least once a week, so nothing older than that is looked for.
        let start = self.from.max(now.saturating_sub(8 * DAY_S));
        let sleep = &self.times.sleep;
        let rule = std::iter::successors(sleep.next(start, zone), |at| sleep.next(*at, zone)).take_while(|at| *at <= now).last();
        once.max(rule)
    }

    /// The file's text for pairing `id`:
    /// `{"v":1,"p":…,"n":…,"from":…,"heard":…,"once":…,"sleep":…,"wake":…}`.
    pub fn text(&self, id: &str) -> String {
        let mut fields =
            vec![("v", 1.into()), ("p", id.into()), ("n", self.n.into()), ("from", self.from.into()), ("heard", or_null(self.heard))];
        fields.extend(self.times.fields());
        json::object(&fields)
    }

    /// The pairing id and what is kept, from exactly the text `text` makes, to the byte.
    pub fn parse(text: &str) -> Option<(String, Kept)> {
        let fields = json::exact(text, &["v", "p", "n", "from", "heard", "once", "sleep", "wake"])?;
        if fields.get("v")?.as_u64() != Some(1) {
            return None;
        }
        let id = fields.get("p")?.as_str()?.to_owned();
        let kept = Kept {
            times: Times::read(&fields)?,
            n: fields.get("n")?.as_u64()?,
            from: fields.get("from")?.as_u64()?,
            heard: number_or_null(fields.get("heard")?)?,
        };
        (kept.text(&id) == text).then_some((id, kept))
    }
}

/// The longest time between two looks at which the core counts as having kept the clock: it looks
/// each second. Longer, and the PC slept or the clock jumped: a sleep due in between is late. The
/// design's rule 5 allows a minute; this is about what it takes a PC to go to sleep and come back, so
/// one that was just woken isn't put back to sleep by a time that passed while it slept.
const GAP_S: u64 = 5;
/// Rule 6: how long after its moment a sleep still happens once nothing is in its way.
const WAIT_MOST_S: u64 = 2 * 3_600;
/// A sleep gives way to a wake this near: a PC still on its way to sleep could miss it, and would then
/// sleep on until the one after it.
const WAKE_NEAR_S: u64 = 120;
/// How long the PC is held awake after a wake. Windows puts a PC that a timer woke, and that nobody
/// touches, back to sleep by a short limit of its own, two minutes by default.
const STAYS_S: u64 = 2 * 3_600;
/// Rule 4: how often the wake timer is armed anew, whatever happens. And how often a write that
/// failed is tried again.
const ARM_EVERY_S: u64 = 60;
/// The clock was set back when what was dealt with last lies this far ahead.
const CLOCK_BACK_S: u64 = 120;

/// Rule 2: how near and how far a new once may be.
const ONCE_LEAST_S: u64 = 60;
const ONCE_MOST_S: u64 = DAY_S;

/// What a message from the phone wants of the Timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// `timer_ask`: the times.
    Times,
    /// `timer_set`: these times in place of all those kept, if the count is still `n`.
    Set { n: u64, times: Times },
}

/// What the core knows as a message comes.
#[derive(Debug, Clone, Copy)]
pub struct Heard {
    pub now: u64,
    /// The pairing in force has its bond. Before that nobody sets the Timer.
    pub bonded: bool,
    /// Whether the day's count has room for the answer.
    pub room: Result<(), Held>,
}

/// All the Timer does outside itself.
pub trait Place {
    /// Keeps the times on the disk, whole and flushed. False: the file is as it was.
    fn keep(&mut self, kept: &Kept) -> bool;
    fn log(&mut self, line: LogLine);
    /// Has Windows wake the PC at this moment, in place of any other. None: at none. The error is
    /// Windows' number.
    fn wake_at(&mut self, at: Option<u64>) -> Result<(), u32>;
    /// Whether the wake timer came due since it was last asked or armed.
    fn rang(&mut self, now: u64) -> bool;
}

/// The Timer as the core holds it: the times kept, and what is under way.
#[derive(Debug)]
pub struct Keeper {
    kept: Kept,
    /// The messages heard, by the rules of a `start` and apart from its own.
    remembered: Remembered,
    /// When it last looked at the clock. None: not since the start, or since Stop RigWake Screen.
    looked: Option<u64>,
    /// A sleep that came due while something was in its way, and waits.
    waits: Option<u64>,
    /// The last wake that came due, for which the PC is held awake a while. None: a sleep, "Clear the
    /// timer" or a stop ended it.
    woke: Option<u64>,
    /// The moment Windows' wake timer was last set to.
    armed: Option<u64>,
    /// When it was set. None: it is to be set at the next look.
    armed_at: Option<u64>,
    /// The last `timer_armed` line's moment and Windows' number, so each is said once.
    said: (Option<u64>, u32),
    /// Rule 7: Stop RigWake Screen was picked.
    stopped: bool,
    /// When what is held last couldn't be written. None: the file has it.
    unsaved: Option<u64>,
}

impl Keeper {
    /// `kept` as the file has it, or the default with no file. `process_start`: no message from before
    /// it is heard, as with a `start`.
    pub fn new(kept: Kept, process_start: u64) -> Keeper {
        Keeper {
            kept,
            remembered: Remembered::new(kept.heard, process_start),
            looked: None,
            waits: None,
            woke: None,
            armed: None,
            armed_at: None,
            said: (None, 0),
            stopped: false,
            unsaved: None,
        }
    }

    pub fn kept(&self) -> &Kept {
        &self.kept
    }

    /// One look at the clock, each second. `busy`: a phone session or an away chain lives, or a lock
    /// is owed or waits for its check. Says the moment of the sleep to order now, if there is one: it
    /// is written down as done already, so it is ordered once, whatever happens next.
    #[must_use]
    pub fn look(&mut self, now: u64, busy: bool, zone: Zone, place: &mut dyn Place) -> Option<u64> {
        if self.unsaved.is_some_and(|at| !(at..at + ARM_EVERY_S).contains(&now)) {
            self.write(now, place);
        }
        if self.stopped {
            return None;
        }
        let before = self.looked.replace(now);
        // The core kept the clock since the look before this one.
        let kept_on = before.is_some_and(|before| now.saturating_sub(before) <= GAP_S);
        if !kept_on {
            self.armed_at = None;
        }
        if self.kept.from > now + CLOCK_BACK_S {
            self.kept.from = now;
        }
        if place.rang(now) {
            let due = self.armed.unwrap_or(now);
            let fields = vec![("due", due.into()), ("late", now.saturating_sub(due).into()), ("slept", (!kept_on).into())];
            place.log(LogLine { event: "timer_woke", fields });
            self.armed_at = None;
        }
        self.arm(now, zone, place);
        let due = self.sleep_due(now, before.filter(|_| kept_on), busy, zone, place);
        if due.is_some() {
            self.woke = None;
        } else {
            // By the clock alone, so it also holds for a core that starts after the wake. One from before
            // the last sleep, or from before the times were set, isn't taken up. One that is stays, also
            // when the phone sets other times.
            let since = self.kept.from.saturating_sub(1).max(now.saturating_sub(STAYS_S));
            self.woke = self.kept.times.wake.next(since, zone).filter(|wake| *wake <= now).or(self.woke);
        }
        due
    }

    /// Rules 3, 5 and 6: the sleep to order now. `before` is the look before this one, None when the
    /// core didn't keep the clock since.
    fn sleep_due(&mut self, now: u64, before: Option<u64>, busy: bool, zone: Zone, place: &mut dyn Place) -> Option<u64> {
        let Some(due) = self.kept.due(now, zone) else {
            self.waits = None;
            return None;
        };
        let waited = self.waits == Some(due);
        let why = if before.is_none_or(|before| due <= before && !waited) {
            "late"
        } else if now - due > WAIT_MOST_S {
            "waited"
        } else if self.kept.times.wake.next(due.saturating_sub(1), zone).is_some_and(|wake| wake <= now + WAKE_NEAR_S) {
            // Also a wake that passed while the sleep waited: it was to come after the sleep.
            "wake"
        } else if busy {
            if !waited {
                place.log(LogLine { event: "timer_waits", fields: vec![("due", due.into())] });
            }
            self.waits = Some(due);
            return None;
        } else if self.dealt_with(due, now, place) {
            return Some(due);
        } else {
            place.log(skipped(due, "file"));
            return None;
        };
        self.dealt_with(due, now, place);
        place.log(skipped(due, why));
        None
    }

    /// Writes down what is held. False: it couldn't be, and a look tries again a minute on. Till then
    /// a start of the core would read what was there before.
    fn write(&mut self, now: u64, place: &mut dyn Place) -> bool {
        let ok = place.keep(&self.kept);
        self.unsaved = (!ok).then_some(now);
        ok
    }

    /// Writes down that every sleep up to `due` is dealt with, and drops a once that is over. False:
    /// it couldn't be written. It holds for this run all the same.
    fn dealt_with(&mut self, due: u64, now: u64, place: &mut dyn Place) -> bool {
        self.waits = None;
        self.kept.from = due;
        if self.kept.times.once.is_some_and(|once| once <= due) {
            self.kept.times.once = None;
            self.kept.n += 1;
        }
        self.write(now, place)
    }

    /// Rule 4: sets Windows' wake timer to the next wake: when that moved, when it is to be set anew,
    /// and each minute whatever happens.
    fn arm(&mut self, now: u64, zone: Zone, place: &mut dyn Place) {
        let next = self.kept.times.wake.next(now, zone);
        let fresh = self.armed_at.is_some_and(|at| (at..at + ARM_EVERY_S).contains(&now));
        if fresh && next == self.armed {
            return;
        }
        // A no with no number is still no yes.
        let err = place.wake_at(next).map_or_else(|err| err.max(1), |()| 0);
        (self.armed, self.armed_at) = (next, Some(now));
        if self.said != (next, err) {
            self.said = (next, err);
            let fields = vec![("at", or_null(next)), ("ok", (err == 0).into()), ("err", err.into())];
            place.log(LogLine { event: "timer_armed", fields: with_pretend(fields) });
        }
    }

    /// A keeper for the times as they were read again. Only a stop is carried over.
    pub fn anew(&self, kept: Kept, process_start: u64) -> Keeper {
        Keeper { stopped: self.stopped, ..Keeper::new(kept, process_start) }
    }

    /// The face told of a resume: the wake timer is set anew at the next look, and a sleep that came
    /// due before that look is late, however short the PC slept.
    pub fn resumed(&mut self) {
        (self.looked, self.armed_at) = (None, None);
    }

    /// Rule 7: after Stop RigWake Screen nothing fires, and the wake timer is taken back.
    pub fn stop(&mut self, place: &mut dyn Place) {
        self.stopped = true;
        (self.looked, self.waits, self.woke) = (None, None, None);
        (self.armed, self.armed_at, self.said) = (None, None, (None, 0));
        // Taking it back can't fail: the timer goes with its handle.
        let _ = place.wake_at(None);
    }

    /// Started again after a stop: what came due meanwhile is late, and the wake timer is set anew.
    pub fn go(&mut self) {
        self.stopped = false;
    }

    /// The tray's "Clear the timer": the once is dropped and both rules are off, their times and days
    /// kept. It only takes away, so it holds for this run even when the file can't be written, and is
    /// written as soon as it can be.
    pub fn clear(&mut self, now: u64, place: &mut dyn Place) {
        let Times { sleep, wake, .. } = self.kept.times;
        self.kept.times = Times { once: None, sleep: Rule { on: false, ..sleep }, wake: Rule { on: false, ..wake } };
        self.kept.n += 1;
        self.kept.from = now;
        (self.waits, self.woke) = (None, None);
        let ok = self.write(now, place);
        place.log(self.set_line("tray", ok));
    }

    /// Rule 8: a message from the phone, opened with the pairing's own keys, and the answer to publish.
    /// None: it is refused, and nothing changed. A set that can't be taken changes nothing either, and
    /// its answer says the times as they are kept.
    #[must_use]
    pub fn hear(&mut self, sid: Sid, t: u64, want: Want, heard: Heard, zone: Zone, place: &mut dyn Place) -> Option<Down> {
        let Heard { now, bonded, room } = heard;
        let refused = if !bonded {
            Some("no_bond")
        } else if let Err(refusal) = envelope::accept_start(sid, t, now, &self.remembered) {
            Some(refusal_word(refusal))
        } else {
            room.err().map(held_word)
        };
        if let Some(why) = refused {
            place.log(refused_line(why));
            return None;
        }
        self.remembered.remember(sid, t);
        self.kept.heard = self.remembered.newest_t;
        match want {
            Want::Set { n, times } if times != self.kept.times => self.set(n, times, now, zone, place),
            // Only when it was heard is written down. Should that fail, this run knows it all the same.
            _ => {
                self.write(now, place);
            }
        }
        let (next_sleep, next_wake) = self.ahead(now, zone);
        let zone = zone(now).map(|ahead| ahead.div_euclid(60));
        Some(Down::Timer { sid, t: now, n: self.kept.n, times: self.kept.times, next_sleep, next_wake, zone })
    }

    /// Takes these times in place of all those kept, or says in the log why not. A set the file
    /// doesn't hold isn't taken: after a restart the PC would keep times the phone no longer shows.
    fn set(&mut self, n: u64, times: Times, now: u64, zone: Zone, place: &mut dyn Place) {
        // A once kept already may be nearer than a new one: it is only sent along.
        let new_once = times.once.filter(|_| times.once != self.kept.times.once);
        let refused = if n != self.kept.n {
            Some("count")
        } else if new_once.is_some_and(|once| !(now + ONCE_LEAST_S..=now + ONCE_MOST_S).contains(&once)) {
            Some("once")
        } else {
            None
        };
        if let Some(why) = refused {
            self.write(now, place);
            return place.log(refused_line(why));
        }
        let mut next = Kept { times, n: n + 1, ..self.kept };
        // A sleep that has come due stands if the new times hold it too. Otherwise the new times count
        // from now on: one that is over for today waits for its next day.
        let due = self.kept.due(now, zone);
        let stands = due.is_some() && next.due(now, zone) == due;
        if !stands {
            next.from = next.from.max(now);
        }
        if !place.keep(&next) {
            return place.log(refused_line("file"));
        }
        (self.kept, self.unsaved) = (next, None);
        if !stands {
            self.waits = None;
        }
        place.log(self.set_line("phone", true));
    }

    /// The `timer_set` line: who set the times, whether they were written, and what they are now.
    fn set_line(&self, by: &'static str, ok: bool) -> LogLine {
        let mut fields = vec![("by", by.into()), ("ok", ok.into()), ("n", self.kept.n.into())];
        fields.extend(self.kept.times.fields());
        LogLine { event: "timer_set", fields }
    }

    /// Whether the PC is to be held awake at `now`, for a wake that came due.
    pub fn stays(&self, now: u64) -> bool {
        self.woke.is_some_and(|wake| (wake..wake + STAYS_S).contains(&now))
    }

    /// The next sleep and the next wake, in unix seconds. A sleep that waits is the next one: its
    /// moment is over.
    pub fn ahead(&self, now: u64, zone: Zone) -> (Option<u64>, Option<u64>) {
        if self.stopped {
            return (None, None);
        }
        let sleep = self.waits.or_else(|| self.kept.times.next_sleep(now, zone));
        (sleep, self.kept.times.wake.next(now, zone))
    }
}

fn refused_line(why: &'static str) -> LogLine {
    LogLine { event: "timer_refused", fields: vec![("why", why.into())] }
}

fn skipped(due: u64, why: &'static str) -> LogLine {
    LogLine { event: "timer_skipped", fields: vec![("due", due.into()), ("why", why.into())] }
}

/// Puts the PC to sleep now. It may come back only after the wake, so it is called on a thread of its
/// own. Err: Windows' number when it said no; the PC then stays on, and nothing tries again.
///
/// Only the installed build holds the real call. Every other build says yes and does nothing: a build
/// that runs while someone works at the PC never puts it to sleep.
pub fn sleep_pc() -> Result<(), u32> {
    #[cfg(feature = "inject")]
    return crate::local::power::sleep_pc();
    #[cfg(not(feature = "inject"))]
    Ok(())
}

/// What a call to Windows that said yes or no comes to, with the number Windows gave beside it. A no
/// that came with no number is a 1: 0 is a yes in the log and between the parts.
pub fn answer(yes: bool, err: u32) -> Result<(), u32> {
    if yes { Ok(()) } else { Err(err.max(1)) }
}

/// Calls `sleep_pc` on a thread of its own, so nothing else of the program waits for the wake, and
/// then `says` how it went, on that thread.
pub fn sleep_aside(says: impl FnOnce(Result<(), u32>) + Clone + Send + 'static) {
    let not_started = says.clone();
    if let Err(error) = thread::Builder::new().name("timer-sleep".into()).spawn(move || says(sleep_pc())) {
        // No thread, no sleep. An error with no number of Windows' is still no yes.
        not_started(Err(os_number(&error).max(1)));
    }
}

/// The `timer_sleep` line as the sleep due at `due` is ordered: by the face, or by the core.
pub fn asked_line(by: &'static str, due: u64) -> LogLine {
    let fields = vec![("what", "asked".into()), ("by", by.into()), ("due", due.into())];
    LogLine { event: "timer_sleep", fields: with_pretend(fields) }
}

/// The `timer_sleep` line as that call comes back, after the wake: `err` 0, or Windows' number when it
/// said no and the PC stayed on.
pub fn slept_line(by: &'static str, err: u32) -> LogLine {
    let fields = vec![("what", "answered".into()), ("by", by.into()), ("ok", (err == 0).into()), ("err", err.into())];
    LogLine { event: "timer_sleep", fields: with_pretend(fields) }
}

/// Windows' own wake timer, in the installed build.
#[cfg(feature = "inject")]
pub use crate::local::power::WakeTimer;

/// Its stand-in in every other build: it keeps the moment, asks nothing of Windows, and comes due by
/// the clock it is shown.
#[cfg(not(feature = "inject"))]
#[derive(Debug, Default)]
pub struct WakeTimer(Option<u64>);

#[cfg(not(feature = "inject"))]
impl WakeTimer {
    pub fn set(&mut self, at: Option<u64>) -> Result<(), u32> {
        self.0 = at;
        Ok(())
    }

    pub fn rang(&mut self, now: u64) -> bool {
        self.0.take_if(|at| *at <= now).is_some()
    }
}

/// Seconds from 1601, where Windows' times count from, to 1970.
const SECONDS_1601_TO_1970: u64 = 11_644_473_600;

/// The moment `unix` as Windows' timers take an absolute one: 100 ns steps from 1601, above zero. None
/// past what the count holds.
pub fn windows_time(unix: u64) -> Option<i64> {
    i64::try_from(unix.checked_add(SECONDS_1601_TO_1970)?.checked_mul(10_000_000)?).ok()
}

/// Marks a line about a call to Windows that this build only pretends: every build without the real
/// sink. So its log never reads as if the PC had been put to sleep or set to wake.
pub fn with_pretend(mut fields: Vec<(&'static str, Value)>) -> Vec<(&'static str, Value)> {
    if cfg!(not(feature = "inject")) {
        fields.push(("pretend", true.into()));
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- The two calls to Windows, and their stand-ins ----

    #[test]
    fn a_wake_is_given_to_windows_as_an_absolute_time() {
        // 100 ns steps from 1601, above zero: Windows takes it as a moment, not as a wait.
        assert_eq!(windows_time(0), Some(116_444_736_000_000_000));
        assert_eq!(windows_time(1_766_400_000), Some(134_108_736_000_000_000));
        assert_eq!(windows_time(u64::MAX), None);
    }

    /// No build with a test in it holds the real calls (lib.rs refuses it), so this is the stand-in,
    /// as in the development build: it says yes and does nothing.
    #[test]
    fn this_build_only_pretends_to_sleep_and_to_wake() {
        assert_eq!(sleep_pc(), Ok(()));
        // On a thread of its own, which says the answer.
        let (says, hears) = std::sync::mpsc::channel();
        sleep_aside(move |result| {
            let _ = says.send((result, std::thread::current().id()));
        });
        let (result, on) = hears.recv_timeout(std::time::Duration::from_secs(5)).expect("an answer");
        assert_eq!(result, Ok(()));
        assert_ne!(on, std::thread::current().id());
        // And the log says each time that it was a pretence.
        let line = |line: LogLine| json::object(&[vec![("event", line.event.into())], line.fields].concat());
        assert_eq!(line(asked_line("face", MON)), format!(r#"{{"event":"timer_sleep","what":"asked","by":"face","due":{MON},"pretend":true}}"#));
        assert_eq!(line(slept_line("core", 0)), r#"{"event":"timer_sleep","what":"answered","by":"core","ok":true,"err":0,"pretend":true}"#);
        assert_eq!(line(slept_line("face", 5)), r#"{"event":"timer_sleep","what":"answered","by":"face","ok":false,"err":5,"pretend":true}"#);
        let mut wake = WakeTimer::default();
        assert!(!wake.rang(u64::MAX));
        assert_eq!(wake.set(Some(MON)), Ok(()));
        assert!(!wake.rang(MON - 1));
        assert!(wake.rang(MON));
        // Once, as Windows' own.
        assert!(!wake.rang(MON + 1));
        assert_eq!((wake.set(Some(MON)), wake.set(None)), (Ok(()), Ok(())));
        assert!(!wake.rang(MON));
    }

    /// The real calls are named in their own file alone, and reached from two places: here, and only
    /// in the installed build.
    #[test]
    fn only_the_installed_build_reaches_the_real_calls() {
        let code = include_str!("timer.rs").replace("\r\n", "\n");
        let code = &code[..code.find("\nmod tests {").expect("the tests")];
        assert_eq!(code.matches("local::power").count(), 2);
        assert!(code.contains("#[cfg(feature = \"inject\")]\npub use crate::local::power::WakeTimer;\n"));
        assert!(code.contains("    #[cfg(feature = \"inject\")]\n    return crate::local::power::sleep_pc();\n"));
    }

    // ---- What is due and what is done ----

    /// What the keeper did outside itself, in order.
    #[derive(Debug, Clone, PartialEq)]
    enum Did {
        Kept(Kept),
        Wake(Option<u64>),
        Log(LogLine),
    }

    /// A place that only writes down what it is asked to do.
    struct Fake {
        did: Vec<Did>,
        keeps: bool,
        wakes: Result<(), u32>,
        rang: bool,
    }

    impl Place for Fake {
        fn keep(&mut self, kept: &Kept) -> bool {
            self.did.push(Did::Kept(*kept));
            self.keeps
        }

        fn log(&mut self, line: LogLine) {
            self.did.push(Did::Log(line));
        }

        fn wake_at(&mut self, at: Option<u64>) -> Result<(), u32> {
            self.did.push(Did::Wake(at));
            self.wakes
        }

        fn rang(&mut self, _now: u64) -> bool {
            std::mem::take(&mut self.rang)
        }
    }

    /// A keeper that has looked once at `now`, with what that look did forgotten.
    struct Rig {
        keeper: Keeper,
        place: Fake,
        now: u64,
        busy: bool,
        zone: fn(u64) -> Option<i64>,
    }

    impl Rig {
        fn new(times: Times, now: u64) -> Rig {
            let kept = Kept { times, n: 4, from: now - 1, heard: None };
            let mut rig = Rig {
                keeper: Keeper::new(kept, 0),
                place: Fake { did: Vec::new(), keeps: true, wakes: Ok(()), rang: false },
                now,
                busy: false,
                zone: utc,
            };
            assert_eq!(rig.look(), None);
            rig.place.did.clear();
            rig
        }

        fn look(&mut self) -> Option<u64> {
            self.keeper.look(self.now, self.busy, &self.zone, &mut self.place)
        }

        /// Looks every five seconds up to `until`, and says each sleep ordered: when, and which.
        fn run(&mut self, until: u64) -> Vec<(u64, u64)> {
            let mut ordered = Vec::new();
            while self.now < until {
                self.now = until.min(self.now + 5);
                ordered.extend(self.look().map(|due| (self.now, due)));
            }
            ordered
        }

        /// The PC sleeps, or is off: no look until `until`.
        fn sleep(&mut self, until: u64) {
            self.now = until;
        }

        /// The events logged, each with its `why` if it has one. What was done is then forgotten.
        fn logged(&mut self) -> Vec<String> {
            let did = std::mem::take(&mut self.place.did);
            did.iter()
                .filter_map(|did| match did {
                    Did::Log(line) => Some(line),
                    _ => None,
                })
                .map(|line| match line.fields.iter().find(|(name, _)| *name == "why") {
                    Some((_, why)) => format!("{} {}", line.event, why.as_str().unwrap_or("?")),
                    None => line.event.to_string(),
                })
                .collect()
        }

        /// The moments Windows' wake timer was set to. What was done is then forgotten.
        fn wakes(&mut self) -> Vec<Option<u64>> {
            let did = std::mem::take(&mut self.place.did);
            did.into_iter().filter_map(|did| if let Did::Wake(at) = did { Some(at) } else { None }).collect()
        }
    }

    /// 23:30 each day, and Monday's.
    const EVENING: Rule = Rule { on: true, at: 23 * 60 + 30, days: EVERY_DAY };
    const TONIGHT: u64 = MON + 23 * H + 1_800;

    fn only_wake(at: u16, days: u8) -> Times {
        Times { wake: rule(at, days), ..Times::default() }
    }

    #[test]
    fn a_sleep_is_written_down_as_done_before_it_is_ordered() {
        let mut rig = Rig::new(times(None, EVENING), TONIGHT - 30);
        assert_eq!(rig.run(TONIGHT - 5), []);
        assert_eq!(rig.place.did, []);
        rig.now = TONIGHT;
        assert_eq!(rig.look(), Some(TONIGHT));
        assert_eq!(rig.place.did, [Did::Kept(Kept { times: times(None, EVENING), n: 4, from: TONIGHT, heard: None })]);
        // Once: not again a second later, but the next evening.
        rig.now += 1;
        assert_eq!(rig.look(), None);
        let later: Vec<u64> = rig.run(TONIGHT + 2 * DAY_S).into_iter().map(|(_, due)| due).collect();
        assert_eq!(later, [TONIGHT + DAY_S, TONIGHT + 2 * DAY_S]);
    }

    #[test]
    fn a_once_is_dropped_as_it_is_done() {
        let at = MON + 13 * H;
        let mut rig = Rig::new(times(Some(at), EVENING), at - 60);
        assert_eq!(rig.run(at + 60), [(at, at)]);
        // The times changed, so their count went up.
        assert_eq!(*rig.keeper.kept(), Kept { times: times(None, EVENING), n: 5, from: at, heard: None });
        assert_eq!(rig.run(TONIGHT), [(TONIGHT, TONIGHT)]);
    }

    #[test]
    fn a_sleep_that_cant_be_written_down_is_not_ordered() {
        let mut rig = Rig::new(times(None, EVENING), TONIGHT - 60);
        rig.place.keeps = false;
        assert_eq!(rig.run(TONIGHT + 60), []);
        assert_eq!(rig.logged(), ["timer_skipped file"]);
        // It is over for this run all the same.
        rig.place.keeps = true;
        assert_eq!(rig.run(TONIGHT + H), []);
    }

    #[test]
    fn a_sleep_that_passed_while_the_pc_slept_or_was_off_is_skipped() {
        // The PC slept through it, and woke seconds after it.
        let mut rig = Rig::new(times(Some(TONIGHT), EVENING), TONIGHT - 60);
        rig.sleep(TONIGHT + 5);
        assert_eq!(rig.look(), None);
        assert_eq!(rig.logged(), ["timer_skipped late"]);
        assert_eq!(rig.keeper.kept().times.once, None);
        assert_eq!(rig.keeper.kept().from, TONIGHT);
        assert_eq!(rig.run(TONIGHT + H), []);
        // Off for a week: one line, for the newest.
        rig.sleep(TONIGHT + 7 * DAY_S + 60);
        assert_eq!(rig.look(), None);
        assert_eq!(rig.logged(), ["timer_skipped late"]);
        assert_eq!(rig.keeper.kept().from, TONIGHT + 7 * DAY_S);
        // The core starting just after a sleep's moment didn't keep the clock at it.
        let kept = Kept { times: times(None, EVENING), n: 1, from: MON, heard: None };
        let mut rig = Rig { keeper: Keeper::new(kept, 0), now: TONIGHT + 1, ..rig };
        assert_eq!(rig.look(), None);
        assert_eq!(rig.logged(), ["timer_skipped late"]);
    }

    /// A PC put to sleep by hand just before the moment, and woken by a mouse seconds after it.
    #[test]
    fn a_sleep_that_passed_in_a_short_nap_is_skipped() {
        let mut rig = Rig::new(times(None, EVENING), TONIGHT - 60);
        rig.run(TONIGHT - 5);
        rig.sleep(TONIGHT + 4);
        assert_eq!(rig.look(), None);
        assert_eq!(rig.logged(), ["timer_skipped late"]);
        // Shorter still: the face's word of the resume tells it, when it comes before the look.
        rig.run(TONIGHT + DAY_S - 1);
        rig.now += 3;
        rig.keeper.resumed();
        assert_eq!(rig.look(), None);
        assert_eq!(rig.logged(), ["timer_skipped late"]);
        assert_eq!(rig.run(TONIGHT + DAY_S + H), []);
    }

    #[test]
    fn a_once_long_past_is_dropped() {
        let kept = Kept { times: times(Some(MON), Times::default().sleep), n: 1, from: MON - 60, heard: None };
        let mut rig = Rig { keeper: Keeper::new(kept, 0), ..Rig::new(Times::default(), MON + 90 * DAY_S) };
        assert_eq!(rig.look(), None);
        assert_eq!(rig.keeper.kept().times.once, None);
        assert_eq!(rig.logged(), ["timer_skipped late"]);
    }

    #[test]
    fn a_sleep_waits_for_the_phone_at_most_two_hours() {
        let mut rig = Rig::new(times(None, EVENING), TONIGHT - 60);
        rig.busy = true;
        assert_eq!(rig.run(TONIGHT + 2 * H), []);
        assert_eq!(rig.logged(), ["timer_waits"]);
        // Nothing is written down while it waits, and it is what is ahead.
        assert_eq!(rig.keeper.kept().from, TONIGHT - 61);
        assert_eq!(rig.keeper.ahead(rig.now, &utc).0, Some(TONIGHT));
        rig.busy = false;
        assert_eq!(rig.look(), Some(TONIGHT));
        // A second evening, and the phone stays ten seconds too long.
        rig.run(TONIGHT + DAY_S - 10);
        rig.place.did.clear();
        rig.busy = true;
        assert_eq!(rig.run(TONIGHT + DAY_S + 2 * H + 10), []);
        assert_eq!(rig.logged(), ["timer_waits", "timer_skipped waited"]);
        rig.busy = false;
        assert_eq!(rig.run(TONIGHT + DAY_S + 3 * H), []);
    }

    #[test]
    fn a_wait_ends_when_the_pc_sleeps_meanwhile() {
        let mut rig = Rig::new(times(None, EVENING), TONIGHT - 60);
        rig.busy = true;
        rig.run(TONIGHT + 600);
        rig.place.did.clear();
        rig.sleep(TONIGHT + H);
        rig.busy = false;
        assert_eq!(rig.look(), None);
        assert_eq!(rig.logged(), ["timer_skipped late"]);
        assert_eq!(rig.run(TONIGHT + 2 * H), []);
    }

    #[test]
    fn a_later_sleep_takes_the_place_of_one_that_waits() {
        let once = TONIGHT - 600;
        let mut rig = Rig::new(times(Some(once), EVENING), once - 60);
        rig.busy = true;
        assert_eq!(rig.run(TONIGHT + 60), []);
        rig.busy = false;
        assert_eq!(rig.look(), Some(TONIGHT));
        assert_eq!(rig.keeper.kept().times.once, None);
        assert_eq!(rig.run(TONIGHT + H), []);
    }

    #[test]
    fn a_clock_set_back_brings_the_evening_again() {
        let mut rig = Rig::new(times(None, EVENING), TONIGHT - 60);
        assert_eq!(rig.run(TONIGHT + 60), [(TONIGHT, TONIGHT)]);
        rig.now = TONIGHT - H;
        assert_eq!(rig.look(), None);
        assert_eq!(rig.run(TONIGHT), [(TONIGHT, TONIGHT)]);
    }

    #[test]
    fn the_wake_timer_holds_the_next_wake() {
        let morning = MON + 7 * H + 900;
        let mut rig = Rig::new(Times::default(), MON);
        // Nothing to wake at: set to none once at the start, and nothing said.
        assert_eq!(rig.logged(), Vec::<String>::new());
        let kept = Kept { times: only_wake(7 * 60 + 15, WORKDAYS), ..Kept::default() };
        rig.keeper = Keeper::new(kept, 0);
        assert_eq!(rig.look(), None);
        assert_eq!(rig.place.did[0], Did::Wake(Some(morning)));
        assert_eq!(rig.logged(), ["timer_armed"]);
        // Again each minute, said no more.
        rig.run(MON + 50);
        assert_eq!(rig.wakes(), []);
        rig.run(MON + 60);
        assert_eq!(rig.wakes(), [Some(morning)]);
        rig.run(MON + 120);
        assert_eq!(rig.logged(), Vec::<String>::new());
        // At once when a face tells of a resume.
        rig.keeper.resumed();
        assert_eq!(rig.look(), None);
        assert_eq!(rig.wakes(), [Some(morning)]);
        // As it comes due, the next one.
        rig.run(morning - 10);
        rig.place.did.clear();
        rig.run(morning);
        assert_eq!(rig.wakes(), [Some(morning + DAY_S)]);
        // After a gap, at the first look: the PC slept.
        rig.sleep(morning + H);
        assert_eq!(rig.look(), None);
        assert_eq!(rig.wakes(), [Some(morning + DAY_S)]);
    }

    #[test]
    fn a_wake_that_rang_is_logged_and_does_nothing_else() {
        let morning = MON + 7 * H + 900;
        let mut rig = Rig::new(only_wake(7 * 60 + 15, EVERY_DAY), morning - DAY_S + H);
        let woke = |rig: &mut Rig| {
            let line = rig.place.did.iter().find_map(|did| match did {
                Did::Log(line) if line.event == "timer_woke" => Some(line.fields.clone()),
                _ => None,
            });
            rig.place.did.clear();
            line.expect("the line")
        };
        // The PC slept until it.
        rig.sleep(morning + 3);
        rig.place.rang = true;
        assert_eq!(rig.look(), None);
        assert_eq!(woke(&mut rig), [("due", morning.into()), ("late", 3.into()), ("slept", true.into())]);
        // The PC was on.
        rig.run(morning + DAY_S - 10);
        rig.place.rang = true;
        assert_eq!(rig.run(morning + DAY_S), []);
        assert_eq!(woke(&mut rig), [("due", (morning + DAY_S).into()), ("late", 0.into()), ("slept", false.into())]);
    }

    /// A wake the PC may miss as it goes to sleep, one at the sleep's own minute, and one that passed
    /// while the sleep waited: after each the PC would sleep on till the wake a day later.
    #[test]
    fn a_sleep_gives_way_to_a_wake_at_hand() {
        let wake_in = |minutes: u16| Times { once: None, sleep: EVENING, wake: rule(EVENING.at + minutes, EVERY_DAY) };
        for (minutes, sleeps) in [(0, false), (1, false), (2, false), (3, true)] {
            let mut rig = Rig::new(wake_in(minutes), TONIGHT - 60);
            let ordered = rig.run(TONIGHT + 5);
            assert_eq!(ordered, if sleeps { vec![(TONIGHT, TONIGHT)] } else { vec![] }, "{minutes} min");
            assert_eq!(rig.logged().contains(&"timer_skipped wake".to_string()), !sleeps, "{minutes} min");
        }
        // A wake just before the sleep is over: the sleep is done.
        let before = Times { once: None, sleep: EVENING, wake: rule(EVENING.at - 1, EVERY_DAY) };
        assert_eq!(Rig::new(before, TONIGHT - 30).run(TONIGHT), [(TONIGHT, TONIGHT)]);
        // The phone watched past the wake: the sleep that waited isn't done after it.
        let mut rig = Rig::new(wake_in(20), TONIGHT - 60);
        rig.busy = true;
        assert_eq!(rig.run(TONIGHT + 17 * 60), []);
        assert_eq!(rig.logged(), ["timer_waits"]);
        assert_eq!(rig.run(TONIGHT + 25 * 60), []);
        assert!(rig.logged().contains(&"timer_skipped wake".to_string()));
        rig.busy = false;
        assert_eq!(rig.run(TONIGHT + H), []);
        // A once too, and it is dropped.
        let mut rig = Rig::new(Times { once: Some(TONIGHT - 3), sleep: Times::default().sleep, wake: rule(EVENING.at, EVERY_DAY) }, TONIGHT - 60);
        assert_eq!(rig.run(TONIGHT + 60), []);
        assert_eq!(rig.keeper.kept().times.once, None);
    }

    /// Windows puts a PC that woke by a timer, and that nobody touches, back to sleep by a short limit
    /// of its own. So the core holds it awake for a while.
    #[test]
    fn after_a_wake_the_pc_is_held_awake_for_two_hours() {
        let morning = MON + 7 * H + 900;
        let wake = only_wake(7 * 60 + 15, WORKDAYS);
        let mut rig = Rig::new(wake, morning - 60);
        assert!(!rig.keeper.stays(rig.now));
        // It slept until then. Windows' timer isn't asked: by the clock alone.
        rig.sleep(morning + 3);
        assert_eq!(rig.look(), None);
        assert!(rig.keeper.stays(rig.now));
        rig.run(morning + 2 * H - 1);
        assert!(rig.keeper.stays(rig.now));
        rig.run(morning + 2 * H);
        assert!(!rig.keeper.stays(rig.now));
        // A clock set back doesn't make it longer.
        rig.now = morning + DAY_S;
        rig.look();
        assert!(rig.keeper.stays(rig.now));
        assert!(!rig.keeper.stays(rig.now - H));
        // Woken by hand long after it: the wake is over.
        let mut rig = Rig::new(wake, morning - 60);
        rig.sleep(morning + 3 * H);
        rig.look();
        assert!(!rig.keeper.stays(rig.now));
        // A core that starts after the wake holds it too. Times set after it are for the next one.
        let kept = Kept { times: wake, n: 4, from: MON, heard: None };
        let mut rig = Rig { keeper: Keeper::new(kept, 0), now: morning + 60, ..rig };
        rig.look();
        assert!(rig.keeper.stays(rig.now));
        assert!(!Rig::new(wake, morning + 60).keeper.stays(morning + 60));
        // Not after Stop RigWake Screen, not after "Clear the timer", and not past a sleep that is ordered.
        let held = |times: Times| {
            let mut rig = Rig::new(times, morning - 60);
            rig.run(morning + 5);
            assert!(rig.keeper.stays(rig.now));
            rig
        };
        let mut rig = held(wake);
        rig.keeper.stop(&mut rig.place);
        assert!(!rig.keeper.stays(rig.now));
        // Another time set from the phone meanwhile doesn't end it.
        let mut rig = held(wake);
        let (_, set) = said(rig.hear(1, Want::Set { n: 4, times: Times { sleep: EVENING, ..wake } }));
        assert_eq!(set.sleep, EVENING);
        rig.run(morning + 60);
        assert!(rig.keeper.stays(rig.now));
        let mut rig = held(wake);
        rig.keeper.clear(rig.now, &mut rig.place);
        assert!(!rig.keeper.stays(rig.now));
        let mut rig = held(Times { once: Some(morning + H), ..wake });
        assert_eq!(rig.run(morning + H), [(morning + H, morning + H)]);
        assert!(!rig.keeper.stays(rig.now));
    }

    /// The log is the only witness of a sleep that Windows refused, so a no without a number is no yes.
    #[test]
    fn a_no_from_windows_is_never_a_yes() {
        assert_eq!(answer(true, 0), Ok(()));
        assert_eq!(answer(true, 5), Ok(()));
        assert_eq!(answer(false, 5), Err(5));
        assert_eq!(answer(false, 0), Err(1));
    }

    #[test]
    fn a_wake_timer_windows_refuses_is_said_once() {
        let morning = MON + 7 * H + 900;
        let mut rig = Rig::new(Times::default(), MON);
        rig.place.wakes = Err(5);
        rig.keeper = Keeper::new(Kept { times: only_wake(7 * 60 + 15, EVERY_DAY), ..Kept::default() }, 0);
        rig.run(MON + 600);
        let lines: Vec<LogLine> = rig.place.did.drain(..).filter_map(|did| if let Did::Log(line) = did { Some(line) } else { None }).collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].fields, [("at", morning.into()), ("ok", false.into()), ("err", 5.into()), ("pretend", true.into())]);
        // It works again: said once more.
        rig.place.wakes = Ok(());
        rig.run(MON + 1_200);
        assert_eq!(rig.logged(), ["timer_armed"]);
    }

    #[test]
    fn a_wake_timer_refused_with_no_number_is_not_logged_as_set() {
        let mut rig = Rig::new(Times::default(), MON);
        rig.place.wakes = Err(0);
        rig.keeper = Keeper::new(Kept { times: only_wake(7 * 60 + 15, EVERY_DAY), ..Kept::default() }, 0);
        rig.look();
        let line = rig.place.did.iter().find_map(|did| if let Did::Log(line) = did { Some(line) } else { None }).expect("the line");
        assert_eq!(line.fields[1..3], [("ok", false.into()), ("err", 1.into())]);
    }

    #[test]
    fn nothing_fires_after_stop_until_a_start() {
        let morning = MON + DAY_S + 8 * H;
        let both = Times { once: None, sleep: EVENING, wake: rule(8 * 60, EVERY_DAY) };
        let mut rig = Rig::new(both, TONIGHT - 60);
        rig.keeper.stop(&mut rig.place);
        assert_eq!(rig.wakes(), [None]);
        assert_eq!(rig.keeper.ahead(rig.now, &utc), (None, None));
        assert_eq!(rig.run(TONIGHT + 60), []);
        assert_eq!(rig.place.did, []);
        // The start: what passed is late, and the wake timer is set again.
        rig.keeper.go();
        assert_eq!(rig.look(), None);
        assert_eq!(rig.wakes(), [Some(morning)]);
        assert_eq!(rig.keeper.kept().from, TONIGHT);
        assert_eq!(rig.run(TONIGHT + DAY_S), [(TONIGHT + DAY_S, TONIGHT + DAY_S)]);
    }

    #[test]
    fn clear_the_timer_leaves_nothing_ahead() {
        let set = Times { once: Some(TONIGHT - H), sleep: EVENING, wake: rule(8 * 60, WORKDAYS) };
        let cleared = Times { once: None, sleep: Rule { on: false, ..set.sleep }, wake: Rule { on: false, ..set.wake } };
        for keeps in [true, false] {
            let mut rig = Rig::new(set, TONIGHT - 2 * H);
            assert_eq!(rig.keeper.ahead(rig.now, &utc), (Some(TONIGHT - H), Some(MON + DAY_S + 8 * H)));
            rig.place.keeps = keeps;
            rig.keeper.clear(rig.now, &mut rig.place);
            assert_eq!(*rig.keeper.kept(), Kept { times: cleared, n: 5, from: rig.now, heard: None });
            assert_eq!(rig.place.did[0], Did::Kept(*rig.keeper.kept()));
            assert_eq!(rig.logged(), ["timer_set"]);
            assert_eq!(rig.keeper.ahead(rig.now, &utc), (None, None));
            assert_eq!(rig.look(), None);
            assert_eq!(rig.wakes(), [None]);
            assert_eq!(rig.run(TONIGHT + 60), []);
        }
    }

    /// Until it is written, a start of the core would read the old times back. The menu has no item
    /// left to pick again, so the core itself tries again, each minute.
    #[test]
    fn a_clear_that_couldnt_be_written_is_written_later() {
        let mut rig = Rig::new(times(None, EVENING), MON);
        let kept = |rig: &mut Rig| std::mem::take(&mut rig.place.did).into_iter().filter(|did| matches!(did, Did::Kept(_))).collect::<Vec<_>>();
        rig.place.keeps = false;
        rig.keeper.clear(rig.now, &mut rig.place);
        kept(&mut rig);
        rig.run(MON + 55);
        assert_eq!(kept(&mut rig), []);
        rig.run(MON + 60);
        assert_eq!(kept(&mut rig).len(), 1);
        rig.place.keeps = true;
        // After Stop RigWake Screen too.
        rig.keeper.stop(&mut rig.place);
        rig.run(MON + 120);
        assert_eq!(kept(&mut rig), [Did::Kept(*rig.keeper.kept())]);
        rig.run(MON + H);
        assert_eq!(kept(&mut rig), []);
    }

    /// The times are read anew when the pairing changes, or its file could be read again. A stop holds
    /// through that.
    #[test]
    fn times_read_anew_stay_stopped() {
        let mut rig = Rig::new(Times::default(), TONIGHT - 60);
        let kept = Kept { times: times(None, EVENING), n: 1, from: MON, heard: Some(MON) };
        assert_eq!(*rig.keeper.anew(kept, 0).kept(), kept);
        rig.keeper.stop(&mut rig.place);
        rig.keeper = rig.keeper.anew(kept, 0);
        rig.place.did.clear();
        assert_eq!(rig.run(TONIGHT + 60), []);
        assert_eq!(rig.place.did, []);
        rig.keeper.go();
        assert_eq!(rig.run(TONIGHT + DAY_S), [(TONIGHT + DAY_S, TONIGHT + DAY_S)]);
    }

    #[test]
    fn clear_the_timer_ends_a_wait() {
        let mut rig = Rig::new(times(None, EVENING), TONIGHT - 60);
        rig.busy = true;
        rig.run(TONIGHT + 60);
        assert_eq!(rig.keeper.ahead(rig.now, &utc).0, Some(TONIGHT));
        rig.keeper.clear(rig.now, &mut rig.place);
        rig.busy = false;
        assert_eq!(rig.run(TONIGHT + H), []);
        assert_eq!(rig.keeper.ahead(rig.now, &utc), (None, None));
    }

    // ---- The phone's messages ----

    fn sid(n: u8) -> Sid {
        Sid::parse(&format!("{n:016x}")).expect("a sid")
    }

    impl Rig {
        /// A message sent now, from a bonded phone, with room in the day's count.
        fn hear(&mut self, n: u8, want: Want) -> Option<Down> {
            self.hear_as(sid(n), self.now, want, true, Ok(()))
        }

        fn hear_as(&mut self, sid: Sid, t: u64, want: Want, bonded: bool, room: Result<(), Held>) -> Option<Down> {
            self.keeper.hear(sid, t, want, Heard { now: self.now, bonded, room }, &self.zone, &mut self.place)
        }
    }

    /// The count and the times an answer says.
    fn said(answer: Option<Down>) -> (u64, Times) {
        match answer {
            Some(Down::Timer { n, times, .. }) => (n, times),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_ask_is_answered_with_the_times_and_what_is_ahead() {
        let set = Times { once: Some(MON + 5 * H), sleep: rule(23 * 60, EVERY_DAY), wake: rule(8 * 60, EVERY_DAY) };
        let mut rig = Rig::new(set, MON + H);
        rig.zone = east;
        let answer = Down::Timer {
            sid: sid(1),
            t: MON + H,
            n: 4,
            times: set,
            next_sleep: Some(MON + 5 * H),
            // By the PC's own clock, an hour ahead.
            next_wake: Some(MON + 7 * H),
            zone: Some(60),
        };
        assert_eq!(rig.hear(1, Want::Times), Some(answer));
        // Only the time of the message is written down, so it is never answered twice.
        assert_eq!(rig.place.did, [Did::Kept(Kept { times: set, n: 4, from: MON + H - 1, heard: Some(MON + H) })]);
    }

    #[test]
    fn a_set_takes_the_place_of_all_the_times() {
        let mut rig = Rig::new(times(Some(MON + 5 * H), EVENING), MON + H);
        let new = Times { once: Some(MON + H + 60), sleep: Rule { on: false, ..EVENING }, wake: rule(8 * 60, WORKDAYS) };
        assert_eq!(said(rig.hear(1, Want::Set { n: 4, times: new })), (5, new));
        assert_eq!(rig.place.did[0], Did::Kept(Kept { times: new, n: 5, from: MON + H, heard: Some(MON + H) }));
        assert_eq!(rig.logged(), ["timer_set"]);
        assert_eq!(rig.run(MON + 24 * H), [(MON + H + 60, MON + H + 60)]);
        // The same times again: nothing changed, so the count stays and nothing is said.
        let mut rig = Rig::new(new, MON + H);
        assert_eq!(said(rig.hear(1, Want::Set { n: 4, times: new })), (4, new));
        assert_eq!(rig.logged(), Vec::<String>::new());
    }

    #[test]
    fn a_set_built_on_another_count_changes_nothing() {
        for n in [3, 5] {
            let mut rig = Rig::new(times(None, EVENING), MON);
            assert_eq!(said(rig.hear(1, Want::Set { n, times: Times::default() })), (4, times(None, EVENING)));
            assert_eq!(rig.logged(), ["timer_refused count"]);
        }
    }

    #[test]
    fn a_new_once_is_a_minute_to_a_day_ahead() {
        for (ahead, taken) in [(0, false), (59, false), (60, true), (DAY_S, true), (DAY_S + 1, false), (7 * DAY_S, false)] {
            let mut rig = Rig::new(Times::default(), MON);
            let new = times(Some(MON + ahead), EVENING);
            let answer = said(rig.hear(1, Want::Set { n: 4, times: new }));
            // Refused whole: the rule beside it isn't taken either.
            assert_eq!(answer, if taken { (5, new) } else { (4, Times::default()) }, "{ahead}");
            assert_eq!(rig.logged(), [if taken { "timer_set" } else { "timer_refused once" }], "{ahead}");
        }
        // One kept already may be nearer, as another time is set beside it.
        let once = Some(MON + 90);
        let mut rig = Rig::new(times(once, EVENING), MON);
        rig.now = MON + 60;
        let new = Times { once, ..only_wake(480, EVERY_DAY) };
        assert_eq!(said(rig.hear(1, Want::Set { n: 4, times: new })), (5, new));
        assert_eq!(rig.run(MON + 120), [(MON + 90, MON + 90)]);
    }

    #[test]
    fn a_set_that_cant_be_written_is_not_taken() {
        let mut rig = Rig::new(times(None, EVENING), MON);
        rig.place.keeps = false;
        assert_eq!(said(rig.hear(1, Want::Set { n: 4, times: Times::default() })), (4, times(None, EVENING)));
        assert_eq!(rig.logged(), ["timer_refused file"]);
        assert_eq!(rig.keeper.kept().times, times(None, EVENING));
    }

    #[test]
    fn a_message_is_refused_as_a_start_is() {
        let set = Want::Set { n: 4, times: Times::default() };
        let mut rig = Rig::new(times(None, EVENING), MON + H);
        let now = rig.now;
        let refused = |rig: &mut Rig, sid, t, bonded, room| {
            for want in [Want::Times, set] {
                assert_eq!(rig.hear_as(sid, t, want, bonded, room), None);
                assert!(!rig.place.did.iter().any(|did| matches!(did, Did::Kept(_))), "nothing is written");
            }
            let said = rig.logged();
            assert_eq!(said.len(), 2);
            assert_eq!(said[0], said[1]);
            said[0].clone()
        };
        assert_eq!(refused(&mut rig, sid(1), now, false, Ok(())), "timer_refused no_bond");
        assert_eq!(refused(&mut rig, sid(1), now - 61, true, Ok(())), "timer_refused stale");
        assert_eq!(refused(&mut rig, sid(1), now + 61, true, Ok(())), "timer_refused stale");
        assert_eq!(refused(&mut rig, sid(1), now, true, Err(Held::Cap)), "timer_refused cap");
        // None of those used the message up.
        assert!(rig.hear(1, Want::Times).is_some());
        rig.place.did.clear();
        assert_eq!(refused(&mut rig, sid(2), now, true, Ok(())), "timer_refused not_newer");
        assert_eq!(refused(&mut rig, sid(1), now + 1, true, Ok(())), "timer_refused replayed");
        // From before this process started, and not newer than what an earlier run heard.
        let kept = Kept { heard: Some(now - 5), ..*rig.keeper.kept() };
        rig.keeper = Keeper::new(kept, now - 30);
        assert_eq!(refused(&mut rig, sid(3), now - 31, true, Ok(())), "timer_refused before_start");
        assert_eq!(refused(&mut rig, sid(3), now - 5, true, Ok(())), "timer_refused not_newer");
        assert!(rig.hear_as(sid(3), now - 4, Want::Times, true, Ok(())).is_some());
    }

    #[test]
    fn a_set_beside_a_waiting_sleep_leaves_it_waiting() {
        // The wake is changed while the phone still watches: tonight's sleep stands.
        let mut rig = Rig::new(times(None, EVENING), TONIGHT - 60);
        rig.busy = true;
        rig.run(TONIGHT + 60);
        let new = Times { sleep: EVENING, ..only_wake(480, EVERY_DAY) };
        let Some(Down::Timer { next_sleep, t, .. }) = rig.hear(1, Want::Set { n: 4, times: new }) else { panic!("no answer") };
        assert_eq!((next_sleep, t), (Some(TONIGHT), TONIGHT + 60));
        rig.busy = false;
        assert_eq!(rig.look(), Some(TONIGHT));
        // The sleep is switched off while it waits: it is over.
        let mut rig = Rig::new(times(None, EVENING), TONIGHT - 60);
        rig.busy = true;
        rig.run(TONIGHT + 60);
        let Some(Down::Timer { next_sleep, .. }) = rig.hear(1, Want::Set { n: 4, times: Times::default() }) else { panic!("no answer") };
        assert_eq!(next_sleep, None);
        rig.busy = false;
        assert_eq!(rig.run(TONIGHT + H), []);
    }

    #[test]
    fn a_time_set_for_earlier_today_waits_for_its_next_day() {
        let mut rig = Rig::new(Times::default(), TONIGHT + 60);
        rig.hear(1, Want::Set { n: 4, times: times(None, EVENING) }).expect("an answer");
        assert_eq!(rig.run(TONIGHT + H), []);
        assert_eq!(rig.logged().iter().filter(|line| line.starts_with("timer_skipped")).count(), 0);
    }

    // ---- The times, when each comes due, and the file ----

    /// Midnight, UTC, of Monday 21 December 2026.
    const MON: u64 = 20_808 * DAY_S;
    const H: u64 = 3_600;
    const WORKDAYS: u8 = 0b001_1111;
    const SUNDAY: u8 = 0b100_0000;

    fn utc(_: u64) -> Option<i64> {
        Some(0)
    }

    /// An hour ahead of UTC, all year.
    fn east(_: u64) -> Option<i64> {
        Some(H as i64)
    }

    /// An hour ahead, and two from 01:00 UTC of this Tuesday to 01:00 UTC of the Thursday after: the
    /// clock skips 02:00 to 03:00 on Tuesday, and shows 02:00 to 03:00 twice on Thursday.
    fn summer(at: u64) -> Option<i64> {
        let ahead = if (MON + DAY_S + H..MON + 3 * DAY_S + H).contains(&at) { 2 } else { 1 };
        Some(ahead * H as i64)
    }

    fn unknown(_: u64) -> Option<i64> {
        None
    }

    fn rule(at: u16, days: u8) -> Rule {
        Rule { on: true, at, days }
    }

    fn times(once: Option<u64>, sleep: Rule) -> Times {
        Times { once, sleep, ..Times::default() }
    }

    #[test]
    fn a_rule_comes_due_at_its_time_on_its_days() {
        let evening = rule(23 * 60 + 30, WORKDAYS);
        // Monday noon: tonight.
        assert_eq!(evening.next(MON + 12 * H, &utc), Some(MON + 23 * H + 1_800));
        // At the moment itself, the one after it.
        assert_eq!(evening.next(MON + 23 * H + 1_800, &utc), Some(MON + DAY_S + 23 * H + 1_800));
        // Friday night: Monday.
        let friday = MON + 4 * DAY_S + 23 * H + 1_800;
        assert_eq!(evening.next(friday - 1, &utc), Some(friday));
        assert_eq!(evening.next(friday, &utc), Some(friday + 3 * DAY_S));
        // One day a week, just after it: a whole week on.
        let sunday = rule(0, SUNDAY);
        let at = MON + 6 * DAY_S;
        assert_eq!(sunday.next(MON, &utc), Some(at));
        assert_eq!(sunday.next(at, &utc), Some(at + 7 * DAY_S));
    }

    #[test]
    fn a_rule_goes_by_the_pcs_own_clock() {
        // 00:30 on Tuesday at the PC is 23:30 on Monday in UTC.
        let tuesday = rule(30, 0b000_0010);
        assert_eq!(tuesday.next(MON, &east), Some(MON + 23 * H + 1_800));
        // 23:30 on Sunday at the PC, from Sunday 23:00 there.
        let sunday = rule(23 * 60 + 30, SUNDAY);
        let at = MON + 6 * DAY_S + 22 * H + 1_800;
        assert_eq!(sunday.next(at - 1_800, &east), Some(at));
    }

    #[test]
    fn a_rule_that_is_off_has_no_days_or_no_clock_never_comes_due() {
        assert_eq!(Rule { on: false, ..rule(600, EVERY_DAY) }.next(MON, &utc), None);
        assert_eq!(rule(600, 0).next(MON, &utc), None);
        assert_eq!(rule(600, EVERY_DAY).next(MON, &unknown), None);
    }

    #[test]
    fn a_change_of_summer_time_gives_one_moment_a_day() {
        let every = |at| rule(at, EVERY_DAY);
        // 12:00 each day: an hour earlier in UTC while summer time holds.
        let noon = every(12 * 60);
        assert_eq!(noon.next(MON, &summer), Some(MON + 11 * H));
        assert_eq!(noon.next(MON + 11 * H, &summer), Some(MON + DAY_S + 10 * H));
        assert_eq!(noon.next(MON + 2 * DAY_S + 10 * H, &summer), Some(MON + 3 * DAY_S + 11 * H));
        // 02:30 on Tuesday is a time the clock skips: it comes due as if it had not, at 03:30.
        let night = every(2 * 60 + 30);
        let skipped = MON + DAY_S + H + 1_800;
        assert_eq!(night.next(MON + 2 * H, &summer), Some(skipped));
        // Wednesday's, in summer time.
        assert_eq!(night.next(skipped, &summer), Some(MON + 2 * DAY_S + 1_800));
        // 02:30 comes twice on Thursday: the first one only, then Friday's.
        let first = MON + 3 * DAY_S + 1_800;
        assert_eq!(night.next(MON + 2 * DAY_S + 1_800, &summer), Some(first));
        assert_eq!(night.next(first, &summer), Some(MON + 4 * DAY_S + H + 1_800));
    }

    #[test]
    fn the_next_sleep_is_the_once_or_the_rule_whichever_is_first() {
        let evening = rule(23 * 60 + 30, EVERY_DAY);
        let rules = MON + 23 * H + 1_800;
        assert_eq!(times(Some(MON + 13 * H), evening).next_sleep(MON + 12 * H, &utc), Some(MON + 13 * H));
        // The once itself is over: the rule is next.
        assert_eq!(times(Some(MON + 13 * H), evening).next_sleep(MON + 13 * H, &utc), Some(rules));
        assert_eq!(times(None, evening).next_sleep(MON, &utc), Some(rules));
        // The once needs no clock but its own.
        assert_eq!(times(Some(MON + 13 * H), evening).next_sleep(MON, &unknown), Some(MON + 13 * H));
        assert_eq!(Times::default().next_sleep(MON, &utc), None);
    }

    #[test]
    fn a_rule_is_read_back_from_exactly_its_three_fields() {
        let evening = rule(1_410, WORKDAYS);
        assert_eq!(evening.value().to_string(), r#"{"at":1410,"days":31,"on":true}"#);
        for rule in [evening, Rule { on: false, at: 0, days: 0 }, rule(1_439, EVERY_DAY)] {
            assert_eq!(Rule::read(&rule.value()), Some(rule));
        }
        for bad in [
            r#"{"at":1440,"days":31,"on":true}"#,
            r#"{"at":-1,"days":31,"on":true}"#,
            r#"{"at":600.5,"days":31,"on":true}"#,
            r#"{"at":"600","days":31,"on":true}"#,
            r#"{"at":600,"days":128,"on":true}"#,
            r#"{"at":600,"days":[1],"on":true}"#,
            r#"{"at":600,"days":31,"on":1}"#,
            r#"{"at":600,"days":31}"#,
            r#"{"at":600,"days":31,"on":true,"more":1}"#,
            "[600,31,true]",
            "null",
        ] {
            let value = serde_json::from_str(bad).expect("test data");
            assert_eq!(Rule::read(&value), None, "{bad}");
        }
    }

    /// `times`' three fields as one JSON object, and back.
    fn as_object(times: &Times) -> Map<String, Value> {
        times.fields().into_iter().map(|(name, value)| (name.to_string(), value)).collect()
    }

    #[test]
    fn the_times_are_read_back_from_their_fields() {
        for once in [None, Some(MON)] {
            let times = times(once, rule(1_410, WORKDAYS));
            assert_eq!(Times::read(&as_object(&times)), Some(times));
        }
        let good = as_object(&times(Some(MON), rule(1_410, WORKDAYS)));
        for (name, bad) in [
            ("once", Value::from("soon")),
            ("once", Value::from(1.5)),
            ("once", Value::from(-1)),
            ("sleep", Value::Null),
            ("wake", Value::from(true)),
        ] {
            let mut fields = good.clone();
            fields.insert(name.into(), bad);
            assert_eq!(Times::read(&fields), None, "{name}");
        }
        for name in TIMES_FIELDS {
            let mut fields = good.clone();
            fields.remove(name);
            assert_eq!(Times::read(&fields), None, "{name}");
        }
    }

    #[test]
    fn the_file_is_read_only_as_it_is_written() {
        let kept = Kept { times: times(Some(MON), rule(1_410, WORKDAYS)), n: 7, from: MON - 60, heard: Some(MON - 5) };
        let text = kept.text("rws-a");
        assert_eq!(
            text,
            format!(
                r#"{{"v":1,"p":"rws-a","n":7,"from":{},"heard":{},"once":{MON},"sleep":{{"at":1410,"days":31,"on":true}},"wake":{{"at":480,"days":127,"on":false}}}}"#,
                MON - 60,
                MON - 5,
            )
        );
        assert_eq!(Kept::parse(&text), Some(("rws-a".into(), kept)));
        let nothing = Kept::default();
        assert_eq!(Kept::parse(&nothing.text("rws-b")), Some(("rws-b".into(), nothing)));
        for bad in [
            text.replace("\"v\":1", "\"v\":2"),
            text.replace("\"n\":7", "\"n\":-7"),
            text.replace("\"n\":7,", ""),
            text.replace("\"n\":7,", "\"n\":7,\"n\":7,"),
            text.replace("\"at\":1410", "\"at\":1440"),
            text.replace("{\"v\"", "{ \"v\""),
            format!("{text}\n"),
            text[..text.len() - 1].to_string(),
            String::new(),
        ] {
            assert_eq!(Kept::parse(&bad), None, "{bad}");
        }
    }
}
