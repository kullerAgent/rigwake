//! The 60 Hz clock. Pure: it is told the time and says what to do.
//! Tick k is due k/fps seconds after the start, so the rate never drifts.
//!
//! A tick that is more than one period late is skipped, with any others already
//! missed: the clock jumps to the tick for the time it is now and never catches up
//! in a burst. A tick that is late by less is kept and the next still comes on
//! schedule, so two frames can be closer together than a period, but never three.

/// What to do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Poll {
    /// Nothing is due. Wait this many nanoseconds.
    Wait(u64),
    /// Make frame `index` now. `skipped` ticks before it were missed.
    Tick { index: u64, skipped: u64 },
}

pub struct Pacer {
    fps: u64,
    next: u64,
}

impl Pacer {
    pub fn new(fps: u32) -> Pacer {
        assert!(fps > 0, "fps must be positive");
        Pacer { fps: u64::from(fps), next: 0 }
    }

    /// When tick `k` is due, in nanoseconds since the start. It doesn't drift:
    /// tick `fps` is due at exactly one second. At 60 fps the sum fits a `u64`
    /// for nine years of ticks.
    fn due(&self, k: u64) -> u64 {
        k * 1_000_000_000 / self.fps
    }

    /// `now_ns` is the time since the start, in nanoseconds, from a clock that never
    /// goes back. Start that clock when the first frame can be made: a first call at
    /// a later time counts every tick before it as skipped.
    pub fn poll(&mut self, now_ns: u64) -> Poll {
        let due = self.due(self.next);
        if now_ns < due {
            return Poll::Wait(due - now_ns);
        }
        let period = self.due(self.next + 1) - due;
        // More than one period late: skip ahead to the tick for the time it is now.
        // The test is strict on purpose. Only past the next tick's due time is the
        // division sure to land on a later tick, because `due` rounds down.
        let index = if now_ns - due > period { now_ns * self.fps / 1_000_000_000 } else { self.next };
        let skipped = index - self.next;
        self.next = index + 1;
        Poll::Tick { index, skipped }
    }
}

/// Stage 3, step 2 (reading 16): the clock's ticks to one picture, for `pictures` a second on a
/// clock of `fps`: 2 for Saver's 30 on the 60 Hz clock, 1 at 60. The caller checks that `fps` is a
/// whole multiple of `pictures`.
pub fn ticks_a_picture(fps: u32, pictures: u32) -> u64 {
    u64::from((fps / pictures.max(1)).max(1))
}

/// The picture tick `index` makes, numbered from 0, if it makes one: every `every`th tick does.
pub fn picture_of(index: u64, every: u64) -> Option<u64> {
    let every = every.max(1);
    (index % every == 0).then(|| index / every)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_tick_is_at_zero_and_the_next_a_period_later() {
        let mut pacer = Pacer::new(60);
        assert_eq!(pacer.poll(0), Poll::Tick { index: 0, skipped: 0 });
        assert_eq!(pacer.poll(0), Poll::Wait(16_666_666));
        assert_eq!(pacer.poll(16_666_665), Poll::Wait(1));
        assert_eq!(pacer.poll(16_666_666), Poll::Tick { index: 1, skipped: 0 });
    }

    #[test]
    fn sixty_ticks_take_exactly_one_second() {
        let mut pacer = Pacer::new(60);
        for k in 0..=60u64 {
            assert_eq!(pacer.poll(k * 1_000_000_000 / 60), Poll::Tick { index: k, skipped: 0 });
        }
        assert_eq!(pacer.due(60), 1_000_000_000);
    }

    #[test]
    fn a_tick_less_than_a_period_late_is_kept() {
        let mut pacer = Pacer::new(60);
        for now in [0, 16_666_666, 33_333_333, 50_000_000, 66_666_666] {
            pacer.poll(now);
        }
        assert_eq!(pacer.poll(93_333_333), Poll::Tick { index: 5, skipped: 0 });
        assert_eq!(pacer.poll(93_333_333), Poll::Wait(6_666_667));
    }

    #[test]
    fn a_tick_exactly_one_period_late_is_kept_and_the_next_is_on_time() {
        let mut pacer = Pacer::new(60);
        pacer.poll(0);
        pacer.poll(16_666_666);
        // Tick 2 was due at 33,333,333 and its period is 16,666,667: this is exactly one period late.
        assert_eq!(pacer.poll(50_000_000), Poll::Tick { index: 2, skipped: 0 });
        assert_eq!(pacer.poll(50_000_000), Poll::Tick { index: 3, skipped: 0 });
        assert_eq!(pacer.poll(50_000_000), Poll::Wait(16_666_666));
    }

    #[test]
    fn a_tick_one_nanosecond_more_than_a_period_late_is_skipped() {
        let mut pacer = Pacer::new(60);
        pacer.poll(0);
        pacer.poll(16_666_666);
        // Tick 2 was due at 33,333,333 and its period is 16,666,667: this is 1 ns more than that.
        assert_eq!(pacer.poll(50_000_001), Poll::Tick { index: 3, skipped: 1 });
        assert_eq!(pacer.poll(50_000_001), Poll::Wait(16_666_665));
    }

    #[test]
    fn three_hours_of_ticks_stay_on_the_second() {
        let mut pacer = Pacer::new(60);
        let mut last_due = 0;
        for k in 0..=(3 * 3600 * 60u64) {
            let due = pacer.due(k);
            // A tick asked for at the very nanosecond it is due is made, not waited for or skipped.
            assert_eq!(pacer.poll(due), Poll::Tick { index: k, skipped: 0 });
            // 1/60 s isn't a whole number of nanoseconds, so the gaps take turns.
            if k > 0 {
                assert!(matches!(due - last_due, 16_666_666 | 16_666_667), "gap before tick {k}");
            }
            if k % 60 == 0 {
                assert_eq!(due, k / 60 * 1_000_000_000, "tick {k} is on a whole second");
            }
            last_due = due;
        }
    }

    /// Stage 3, build step 2, Part H (reading 16): Saver's 30 pictures a second are every second tick
    /// of the 60 Hz clock, numbered from 0. At 60, every tick makes one.
    #[test]
    fn saver_makes_30_pictures() {
        assert_eq!((ticks_a_picture(60, 30), ticks_a_picture(60, 60)), (2, 1));
        for (pictures, every) in [(30, 2), (60, 1)] {
            let mut pacer = Pacer::new(60);
            let mut made = Vec::new();
            for k in 0..60u64 {
                if let Poll::Tick { index, .. } = pacer.poll(pacer.due(k)) {
                    made.extend(picture_of(index, ticks_a_picture(60, pictures)).map(|picture| (picture, index)));
                }
            }
            assert_eq!(made.len() as u32, pictures);
            for (n, (picture, index)) in made.into_iter().enumerate() {
                assert_eq!((picture, index), (n as u64, n as u64 * every), "{pictures}");
            }
        }
        // A late clock that lands on a tick of no picture waits for the next one: none lost for good,
        // never two closer than a tick.
        let every = ticks_a_picture(60, 30);
        let mut pacer = Pacer::new(60);
        let mut take = |now: u64| match pacer.poll(now) {
            Poll::Tick { index, .. } => picture_of(index, every),
            Poll::Wait(_) => None,
        };
        assert_eq!(take(0), Some(0));
        // Tick 2, one skipped on the way.
        assert_eq!(take(41_666_667), Some(1));
        // Tick 3: none.
        assert_eq!(take(60_000_000), None);
        assert_eq!(take(66_666_667), Some(2));
    }

    #[test]
    fn ticks_more_than_a_period_late_are_skipped() {
        let mut pacer = Pacer::new(60);
        pacer.poll(0);
        assert_eq!(pacer.poll(41_666_667), Poll::Tick { index: 2, skipped: 1 });
        assert_eq!(pacer.poll(41_666_667), Poll::Wait(8_333_333));

        let mut stalled = Pacer::new(60);
        stalled.poll(0);
        assert_eq!(stalled.poll(1_000_000_000), Poll::Tick { index: 60, skipped: 59 });
        assert_eq!(stalled.poll(1_000_000_000), Poll::Wait(16_666_666));
    }
}
