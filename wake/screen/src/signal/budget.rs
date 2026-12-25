//! The helper's daily cap on what it publishes to ntfy, and what ntfy's two 429 replies
//! stop. Pure: the clock is passed in, in unix seconds.

use serde_json::Value;

use crate::json;

/// The most messages the helper publishes in one UTC day. 100, as the page's own count a day,
/// since the owner's "Raise it" of 2026-12-20 (10 before). ntfy.sh's own daily quota for one
/// sender stays above it.
pub const DAILY_CAP: u32 = 100;
/// How long ntfy's short-term 429 stops publishing.
pub const RATE_BACKOFF_S: u64 = 60;
const DAY_S: u64 = 86_400;

/// The UTC day a moment falls on, as whole days since 1970-01-01.
pub fn utc_day(unix_s: u64) -> u64 {
    unix_s / DAY_S
}

/// ntfy's two 429 replies: its daily message quota is used up, or too many came at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitKind {
    Daily,
    Rate,
}

/// What `screen-counts.json` keeps: the day the count is for, the messages sent that
/// day, and the day ntfy's daily 429 stopped publishing, if it did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    pub day: u64,
    pub sent: u32,
    pub stopped_day: Option<u64>,
}

impl Counts {
    /// The file's text: `{"day":…,"sent":…,"stopped":…|null}`.
    pub fn text(&self) -> String {
        json::object(&[
            ("day", self.day.into()),
            ("sent", self.sent.into()),
            ("stopped", self.stopped_day.map_or(Value::Null, Value::from)),
        ])
    }

    /// Reads the file's text. Anything but exactly those three fields, each a whole
    /// number in range (`stopped` may be null), gives None.
    pub fn parse(text: &str) -> Option<Counts> {
        let fields = json::exact(text, &["day", "sent", "stopped"])?;
        let day = fields["day"].as_u64()?;
        let sent = u32::try_from(fields["sent"].as_u64()?).ok()?;
        let stopped_day = match &fields["stopped"] {
            Value::Null => None,
            stopped => Some(stopped.as_u64()?),
        };
        Some(Counts { day, sent, stopped_day })
    }
}

/// Why a message may not be published now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// The helper's own cap: `DAILY_CAP` sent today.
    Cap,
    /// ntfy's daily 429 came today.
    DailyLimit,
    /// ntfy's short-term 429 came less than `RATE_BACKOFF_S` ago.
    RateLimit,
}

/// The day's count and the two stops. The caller saves the `Counts` that `charge` and
/// `limited` give back; the short-term stop is never saved.
pub struct Budget {
    counts: Counts,
    rate_until: Option<u64>,
}

impl Budget {
    /// Starts from the counts read from the file (or the default, if there was none).
    pub fn new(counts: Counts) -> Budget {
        Budget { counts, rate_until: None }
    }

    /// Ok if a message may be published at `now`. When more than one stop holds, the
    /// daily 429 is named first, then the cap, then the short-term 429.
    pub fn check(&self, now: u64) -> Result<(), Held> {
        let today = utc_day(now);
        if self.counts.stopped_day == Some(today) {
            return Err(Held::DailyLimit);
        }
        if self.counts.day == today && self.counts.sent >= DAILY_CAP {
            return Err(Held::Cap);
        }
        if self.rate_until.is_some_and(|until| now < until) {
            return Err(Held::RateLimit);
        }
        Ok(())
    }

    /// Counts one message, as it is handed over to be sent, whatever comes of it.
    /// Gives the counts to save.
    pub fn charge(&mut self, now: u64) -> Counts {
        self.roll(now);
        self.counts.sent = self.counts.sent.saturating_add(1);
        self.counts.clone()
    }

    /// ntfy answered 429. Daily stops publishing until UTC midnight, and is in the counts
    /// given back to save; Rate stops it for `RATE_BACKOFF_S`, in memory only.
    pub fn limited(&mut self, kind: LimitKind, now: u64) -> Counts {
        self.roll(now);
        match kind {
            LimitKind::Daily => self.counts.stopped_day = Some(utc_day(now)),
            LimitKind::Rate => self.rate_until = Some(now.saturating_add(RATE_BACKOFF_S)),
        }
        self.counts.clone()
    }

    /// The counts as they stand.
    pub fn counts(&self) -> &Counts {
        &self.counts
    }

    /// On a new UTC day the count starts from zero, and an older daily stop is dropped.
    fn roll(&mut self, now: u64) {
        let today = utc_day(now);
        if self.counts.day != today {
            self.counts.day = today;
            self.counts.sent = 0;
        }
        if self.counts.stopped_day.is_some_and(|day| day != today) {
            self.counts.stopped_day = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-09, as UTC days since 1970, and its midnight and noon in unix seconds.
    const DAY: u64 = 20_796;
    const MIDNIGHT: u64 = DAY * 86_400;
    const NOON: u64 = MIDNIGHT + 43_200;

    #[test]
    fn a_hundred_a_day() {
        assert_eq!(utc_day(MIDNIGHT), DAY);
        assert_eq!(utc_day(NOON), DAY);
        let mut budget = Budget::new(Counts::default());
        for sent in 1..=DAILY_CAP {
            assert_eq!(budget.check(NOON), Ok(()), "before message {sent}");
            assert_eq!(budget.charge(NOON), Counts { day: DAY, sent, stopped_day: None });
        }
        // The owner's "Raise it" of 2026-12-20: the page's own count a day, 100.
        assert_eq!(DAILY_CAP, 100);
        assert_eq!(budget.check(NOON), Err(Held::Cap));
        assert_eq!(budget.check(MIDNIGHT + 86_399), Err(Held::Cap));
    }

    #[test]
    fn a_new_utc_day_starts_from_zero() {
        let mut budget = Budget::new(Counts { day: DAY, sent: DAILY_CAP, stopped_day: None });
        assert_eq!(budget.check(MIDNIGHT + 86_399), Err(Held::Cap));
        let tomorrow = MIDNIGHT + 86_400;
        assert_eq!(utc_day(tomorrow), DAY + 1);
        assert_eq!(budget.check(tomorrow), Ok(()));
        assert_eq!(budget.charge(tomorrow), Counts { day: DAY + 1, sent: 1, stopped_day: None });
        // Counts saved on an older day count for nothing today.
        let budget = Budget::new(Counts { day: DAY - 3, sent: DAILY_CAP, stopped_day: Some(DAY - 3) });
        assert_eq!(budget.check(NOON), Ok(()));
    }

    #[test]
    fn counted_when_sent() {
        // A message is charged when it is handed over, whatever comes of it: neither
        // 429 gives it back, and counts saved earlier today carry on.
        let mut budget = Budget::new(Counts { day: DAY, sent: 4, stopped_day: None });
        let saved = budget.charge(NOON);
        assert_eq!(saved, Counts { day: DAY, sent: 5, stopped_day: None });
        assert_eq!(budget.counts(), &saved);
        assert_eq!(budget.limited(LimitKind::Rate, NOON).sent, 5);
        assert_eq!(budget.limited(LimitKind::Daily, NOON).sent, 5);
        assert_eq!(budget.counts().sent, 5);
    }

    #[test]
    fn the_daily_limit_holds_until_utc_midnight() {
        let mut budget = Budget::new(Counts::default());
        budget.charge(NOON);
        let saved = budget.limited(LimitKind::Daily, NOON);
        assert_eq!(saved, Counts { day: DAY, sent: 1, stopped_day: Some(DAY) });
        assert_eq!(budget.check(NOON), Err(Held::DailyLimit));
        assert_eq!(budget.check(MIDNIGHT + 86_399), Err(Held::DailyLimit));
        // The stop is in what is saved, so a restart keeps it.
        assert_eq!(Budget::new(saved).check(NOON + 1), Err(Held::DailyLimit));
        // Midnight ends it, and the next save drops it.
        let tomorrow = MIDNIGHT + 86_400;
        assert_eq!(budget.check(tomorrow), Ok(()));
        assert_eq!(budget.charge(tomorrow), Counts { day: DAY + 1, sent: 1, stopped_day: None });
    }

    #[test]
    fn the_rate_limit_holds_60_s() {
        let mut budget = Budget::new(Counts::default());
        let saved = budget.limited(LimitKind::Rate, NOON);
        assert_eq!(saved, Counts { day: DAY, sent: 0, stopped_day: None });
        assert_eq!(budget.check(NOON), Err(Held::RateLimit));
        assert_eq!(budget.check(NOON + RATE_BACKOFF_S - 1), Err(Held::RateLimit));
        assert_eq!(budget.check(NOON + RATE_BACKOFF_S), Ok(()));
        // It isn't saved: a restart forgets it.
        assert_eq!(Budget::new(saved).check(NOON), Ok(()));
        // A second 429 starts the 60 s again.
        budget.limited(LimitKind::Rate, NOON + 30);
        assert_eq!(budget.check(NOON + 89), Err(Held::RateLimit));
        assert_eq!(budget.check(NOON + 90), Ok(()));
    }

    #[test]
    fn counts_read_and_write_as_json() {
        let counts = Counts { day: DAY, sent: 3, stopped_day: None };
        assert_eq!(counts.text(), r#"{"day":20796,"sent":3,"stopped":null}"#);
        assert_eq!(Counts::parse(&counts.text()), Some(counts));
        let stopped = Counts { day: DAY, sent: 10, stopped_day: Some(DAY) };
        assert_eq!(stopped.text(), r#"{"day":20796,"sent":10,"stopped":20796}"#);
        assert_eq!(Counts::parse(&stopped.text()), Some(stopped));
        assert_eq!(Counts::parse(r#"{"stopped":null,"sent":2,"day":5}"#), Some(Counts { day: 5, sent: 2, stopped_day: None }));
        for bad in [
            "",
            "null",
            "[]",
            "{}",
            r#"{"day":20796,"sent":3}"#,
            r#"{"day":20796,"sent":3,"stopped":null,"more":1}"#,
            r#"{"day":-1,"sent":3,"stopped":null}"#,
            r#"{"day":20796,"sent":3.5,"stopped":null}"#,
            r#"{"day":20796,"sent":3.0,"stopped":null}"#,
            r#"{"day":20796,"sent":4294967296,"stopped":null}"#,
            r#"{"day":"20796","sent":3,"stopped":null}"#,
            r#"{"day":20796,"sent":3,"stopped":"20796"}"#,
            r#"{"day":20796,"sent":3,"stopped":false}"#,
        ] {
            assert_eq!(Counts::parse(bad), None, "{bad}");
        }
    }
}
