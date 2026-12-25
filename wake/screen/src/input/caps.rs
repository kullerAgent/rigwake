//! The rate caps: one bucket of tokens for each, filling at its rate.
//! Design: "Rate caps" in docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//! A bucket starts full. A take that asks for more than the bucket holds takes nothing, so a
//! refused event costs no tokens. An up never goes through a cap: the gate takes no token for
//! one. The time is handed in, as the time since the helper's time base. Pure.

use std::time::Duration;

/// One of the six caps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cap {
    /// Every packet, before it is read. The excess is dropped unread (`flood`).
    Packets,
    /// Each pointer move a packet's state asks for. The excess is skipped and counted.
    Moves,
    /// Each button down, key down, tap (a tap of 5 costs 5) and character key. The excess is
    /// refused (`cap`).
    Presses,
    /// Each wheel event. A cap of its own, so scrolling doesn't use up the clicks.
    Wheel,
    /// Each UTF-16 unit of typed text. A text over the cap is refused whole.
    Text,
    /// Each down or tap of Left Ctrl or Left Alt, beside its presses' token, under `full` reach
    /// only: so a page can't change them often enough to keep the stop keys from being read.
    /// The excess is refused (`cap`). Design: "For the plan" in
    /// docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md.
    CtrlAlt,
}

impl Cap {
    pub const ALL: [Cap; 6] = [Cap::Packets, Cap::Moves, Cap::Presses, Cap::Wheel, Cap::Text, Cap::CtrlAlt];

    /// Tokens a second.
    pub const fn rate(self) -> u32 {
        match self {
            Cap::Packets => 500,
            Cap::Moves => 240,
            Cap::Presses => 60,
            Cap::Wheel => 120,
            Cap::Text => 2000,
            Cap::CtrlAlt => 6,
        }
    }

    /// The bucket: the most tokens it holds, so the most that can be taken at once after a rest.
    pub const fn size(self) -> u32 {
        match self {
            Cap::Packets => 500,
            Cap::Moves => 60,
            Cap::Presses => 60,
            Cap::Wheel => 30,
            Cap::Text => 2000,
            Cap::CtrlAlt => 6,
        }
    }

    /// Its place in `ALL`.
    const fn index(self) -> usize {
        match self {
            Cap::Packets => 0,
            Cap::Moves => 1,
            Cap::Presses => 2,
            Cap::Wheel => 3,
            Cap::Text => 4,
            Cap::CtrlAlt => 5,
        }
    }
}

/// One token in the bucket's own unit. Kept in billionths of a token, so a token a second is one
/// unit a nanosecond and no fraction is lost between takes.
const WHOLE: u128 = 1_000_000_000;

/// A bucket of tokens that fills at its rate, up to its size.
#[derive(Clone, Debug)]
pub struct Bucket {
    rate: u32,
    size: u32,
    /// What it holds, in billionths of a token.
    level: u128,
    /// The time it was last filled to.
    filled: Duration,
}

impl Bucket {
    /// A full bucket of `size` tokens that fills at `rate` tokens a second, from `now`.
    pub fn new(rate: u32, size: u32, now: Duration) -> Bucket {
        Bucket { rate, size, level: u128::from(size) * WHOLE, filled: now }
    }

    /// Takes `count` tokens if the bucket holds them all, and says whether it did.
    pub fn take(&mut self, count: u32, now: Duration) -> bool {
        self.fill(now);
        let cost = u128::from(count) * WHOLE;
        if cost > self.level {
            return false;
        }
        self.level -= cost;
        true
    }

    /// The whole tokens the bucket holds at `now`.
    pub fn left(&mut self, now: Duration) -> u32 {
        self.fill(now);
        // At most `size`, so it fits.
        u32::try_from(self.level / WHOLE).unwrap_or(self.size)
    }

    /// Adds what the time since the last fill brings, up to the size. A time before the latest
    /// one seen brings nothing, and the bucket keeps that latest time: so no stretch of time is
    /// counted twice, whatever order the times come in.
    fn fill(&mut self, now: Duration) {
        let full = u128::from(self.size) * WHOLE;
        let Some(passed) = now.checked_sub(self.filled) else {
            return;
        };
        let gained = passed.as_nanos().saturating_mul(u128::from(self.rate));
        self.level = self.level.saturating_add(gained).min(full);
        self.filled = now;
    }
}

/// The six caps of one input thread.
#[derive(Clone, Debug)]
pub struct Caps {
    buckets: [Bucket; 6],
}

impl Caps {
    /// Every bucket full, from `now`.
    pub fn new(now: Duration) -> Caps {
        Caps { buckets: Cap::ALL.map(|cap| Bucket::new(cap.rate(), cap.size(), now)) }
    }

    /// Takes `count` tokens from the cap's bucket if it holds them all, and says whether it did.
    pub fn take(&mut self, cap: Cap, count: u32, now: Duration) -> bool {
        self.buckets[cap.index()].take(count, now)
    }

    /// The whole tokens the cap's bucket holds at `now`.
    pub fn left(&mut self, cap: Cap, now: Duration) -> u32 {
        self.buckets[cap.index()].left(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn the_six_caps_are_the_designs() {
        let table: Vec<(Cap, u32, u32)> = Cap::ALL.iter().map(|&cap| (cap, cap.rate(), cap.size())).collect();
        assert_eq!(
            table,
            [
                (Cap::Packets, 500, 500),
                (Cap::Moves, 240, 60),
                (Cap::Presses, 60, 60),
                (Cap::Wheel, 120, 30),
                (Cap::Text, 2000, 2000),
                (Cap::CtrlAlt, 6, 6),
            ]
        );
    }

    #[test]
    fn a_full_bucket_gives_its_size_at_once_then_nothing() {
        let start = ms(1000);
        for cap in Cap::ALL {
            let mut caps = Caps::new(start);
            assert_eq!(caps.left(cap, start), cap.size(), "{cap:?}");
            for taken in 0..cap.size() {
                assert!(caps.take(cap, 1, start), "{cap:?}: token {taken}");
            }
            assert!(!caps.take(cap, 1, start), "{cap:?}: one more");
            assert_eq!(caps.left(cap, start), 0, "{cap:?}");
        }
    }

    #[test]
    fn it_fills_at_its_rate_to_the_nanosecond() {
        // 60 a second: one token every 16.67 ms.
        let mut bucket = Bucket::new(60, 60, Duration::ZERO);
        assert!(bucket.take(60, Duration::ZERO));
        assert!(!bucket.take(1, ms(16)));
        assert!(bucket.take(1, ms(17)));
        assert!(!bucket.take(1, ms(17)));
        // 50 ms more is 3.0 tokens, with the 0.02 left over from before.
        assert!(bucket.take(3, ms(67)));
        assert!(!bucket.take(1, ms(67)));
        // 1 token is 16,666,667 ns: one ns short of it is not enough.
        let mut exact = Bucket::new(60, 60, Duration::ZERO);
        assert!(exact.take(60, Duration::ZERO));
        assert!(!exact.take(1, Duration::from_nanos(16_666_666)));
        assert!(exact.take(1, Duration::from_nanos(16_666_667)));
    }

    #[test]
    fn it_never_holds_more_than_its_size_after_a_rest() {
        let mut bucket = Bucket::new(120, 30, Duration::ZERO);
        assert!(bucket.take(30, Duration::ZERO));
        assert_eq!(bucket.left(Duration::from_secs(3600)), 30);
        assert!(!bucket.take(31, Duration::from_secs(3600)));
        assert!(bucket.take(30, Duration::from_secs(3600)));
        // Days of rest, and the largest time there is, don't overflow it.
        assert_eq!(bucket.left(Duration::from_secs(90 * 86_400)), 30);
        assert_eq!(bucket.left(Duration::MAX), 30);
    }

    #[test]
    fn a_take_it_can_not_give_whole_takes_nothing() {
        let now = ms(5);
        let mut caps = Caps::new(now);
        assert!(caps.take(Cap::Text, 1500, now));
        // A text of 120 units when 500 are left passes; one of 600 is refused whole.
        assert!(!caps.take(Cap::Text, 600, now));
        assert_eq!(caps.left(Cap::Text, now), 500);
        assert!(caps.take(Cap::Text, 500, now));
        assert!(!caps.take(Cap::Text, 1, now));
        // A tap of 5 costs 5.
        assert!(caps.take(Cap::Presses, 57, now));
        assert!(!caps.take(Cap::Presses, 5, now));
        assert!(caps.take(Cap::Presses, 3, now));
        // Taking nothing always passes, and costs nothing.
        assert!(caps.take(Cap::Presses, 0, now));
    }

    #[test]
    fn the_caps_are_apart_so_scrolling_leaves_the_clicks() {
        let now = Duration::ZERO;
        let mut caps = Caps::new(now);
        assert!(caps.take(Cap::Wheel, 30, now));
        assert!(!caps.take(Cap::Wheel, 1, now));
        for cap in [Cap::Packets, Cap::Moves, Cap::Presses, Cap::Text, Cap::CtrlAlt] {
            assert_eq!(caps.left(cap, now), cap.size(), "{cap:?}");
        }
    }

    #[test]
    fn taken_as_fast_as_asked_no_cap_passes_its_size_plus_its_rate_a_second() {
        for cap in Cap::ALL {
            let mut caps = Caps::new(Duration::ZERO);
            let mut taken = 0u64;
            // Ten seconds, asking every 100 microseconds.
            for step in 0..=100_000u64 {
                if caps.take(cap, 1, Duration::from_micros(step * 100)) {
                    taken += 1;
                }
            }
            let most = u64::from(cap.size()) + 10 * u64::from(cap.rate());
            assert!(taken <= most && taken + 1 >= most, "{cap:?}: {taken} taken, {most} the most");
        }
    }

    #[test]
    fn time_that_went_back_is_never_counted_twice() {
        let mut bucket = Bucket::new(60, 60, ms(1000));
        assert!(bucket.take(60, ms(1000)));
        assert!(!bucket.take(1, ms(500)));
        assert_eq!(bucket.left(ms(500)), 0);
        // 500 to 1,000 ms was counted already: nothing comes back until the latest time seen is
        // passed, then it fills at its rate from there.
        assert!(!bucket.take(1, ms(517)));
        assert!(!bucket.take(1, ms(1016)));
        assert!(bucket.take(1, ms(1017)));
    }
}
