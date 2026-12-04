//! The client's estimate of the server clock, from time-sync samples.
//!
//! Each `00 05` / `00 06` exchange bounds the offset between the server's
//! clock and ours. The server stamped its reply with tick `S` at some moment
//! between our request (`sent`) and the reply's arrival (`recv`), and its
//! clock read somewhere in `[10·S, 10·S + 10)` ms then. So, in ms,
//!
//! ```text
//! 10·S − recv  ≤  server − local  <  10·S + 10 − sent
//! ```
//!
//! an interval `rtt + 10` ms wide. The estimate is the middle of the
//! intersection of the recent samples' intervals: a sample with a short round
//! trip gives a narrow interval and so counts most, a slow one hardly at all,
//! and samples taken at different points in the server's tick narrow the
//! 10 ms tick quantisation. Taking the middle assumes the two directions are
//! equally fast, as `rtt/2` does.
//!
//! The offset is kept in milliseconds, so tick boundaries fall where the
//! server's do rather than where `now % 10 == 0` locally. A new estimate close
//! to the current one is reached by slewing: the clock runs 2% fast or slow
//! until it gets there, so ticks are never skipped or repeated. A large change
//! (the first sample, or the server's clock jumping) is applied at once.

/// Samples whose intervals are intersected (16 cover 80 s at a 5 s interval).
const SAMPLES: usize = 16;
/// A correction larger than this (ms) is applied at once; up to it, it slews.
pub(crate) const STEP_MS: i64 = 50;
/// While slewing, the clock moves 1 ms per this many ms of local time.
pub(crate) const SLEW_MS: u64 = 50;

/// The bounds one time sync puts on `server − local`, in ms.
#[derive(Clone, Copy, Default, Debug)]
struct Bounds {
    lo: i64,
    hi: i64,
}

/// The estimated server clock, as an offset in ms from the local clock.
#[derive(Default, Debug)]
pub(crate) struct ServerClock {
    samples: [Bounds; SAMPLES],
    len: usize,
    newest: usize,
    /// The offset at `since`, slewing towards `target`.
    from: i64,
    target: i64,
    since: u64,
}

impl ServerClock {
    /// `server − local` in ms at local time `now`. 0 before the first sample.
    pub(crate) fn offset(&self, now: u64) -> i64 {
        let d = self.target - self.from;
        let moved = (now.saturating_sub(self.since) / SLEW_MS) as i64;
        if d.abs() <= moved {
            self.target
        } else {
            self.from + d.signum() * moved
        }
    }

    /// Whether any sample has been taken.
    #[cfg(test)]
    fn is_set(&self) -> bool {
        self.len > 0
    }

    /// Adds a sample: a request sent at local `sent` ms was answered with
    /// server tick `server`, and the answer arrived at local `recv` ms.
    pub(crate) fn add(&mut self, sent: u64, recv: u64, server: u32) {
        let rtt = recv.saturating_sub(sent) as i64;
        // Ticks are 31 bits and wrap: take the server's tick relative to ours.
        let ahead = (((server.wrapping_sub(crate::ticks(recv))) << 1) as i32 >> 1) as i64;
        let lo = ahead * 10 - (recv % 10) as i64;
        let s = Bounds {
            lo,
            hi: lo + 10 + rtt,
        };
        let first = self.len == 0;
        self.newest = if first {
            0
        } else {
            (self.newest + 1) % SAMPLES
        };
        self.samples[self.newest] = s;
        self.len = (self.len + 1).min(SAMPLES);

        // Intersect from the newest back, stopping before it would be empty
        // (the clock moved, or an old sample is wrong): the newest wins. This
        // takes the two clocks' rates as equal over the window (80 s): a
        // drift of 20 ppm moves the offset under 2 ms in that time.
        let (mut lo, mut hi) = (s.lo, s.hi);
        for k in 1..self.len {
            let b = self.samples[(self.newest + SAMPLES - k) % SAMPLES];
            let (l, h) = (lo.max(b.lo), hi.min(b.hi));
            if l > h {
                break;
            }
            (lo, hi) = (l, h);
        }
        let est = (lo + hi).div_euclid(2);

        let now = self.offset(recv);
        if first || (est - now).abs() > STEP_MS {
            self.from = est;
        } else {
            self.from = now;
        }
        self.target = est;
        self.since = recv;
    }

    /// The server's tick at local time `now` (31 bits).
    pub(crate) fn ticks(&self, now: u64) -> u32 {
        ((now as i64 + self.offset(now)).div_euclid(10) as u32) & 0x7FFF_FFFF
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    /// The server's clock: `skew` ms ahead of the local one.
    fn server_tick(local: u64, skew: i64) -> u32 {
        ((local as i64 + skew).div_euclid(10) as u32) & 0x7FFF_FFFF
    }

    /// One sync at local `t`: `up`/`down` ms each way.
    fn sync(c: &mut ServerClock, t: u64, up: u64, down: u64, skew: i64) {
        c.add(t, t + up + down, server_tick(t + up, skew));
    }

    /// Runs syncs every `every` ms with each direction `base ± jitter` ms,
    /// reading the clock every ms. Returns the largest error in ms against
    /// the true server time after `settle` ms, the number of times the read
    /// tick moved by anything but 0 or 1, and the largest change of offset
    /// between two reads 1 ms apart.
    fn run(
        skew: i64,
        base: u64,
        jitter: u64,
        every: u64,
        settle: u64,
        seed: u64,
    ) -> (i64, u32, i64) {
        let mut rng = Rng(seed);
        let mut c = ServerClock::default();
        let start = 1_000_000;
        let end = start + 120_000;
        let mut next = start;
        let (mut worst, mut jumps, mut biggest) = (0, 0, 0);
        let mut last: Option<(u32, i64)> = None;
        for t in start..end {
            if t == next {
                let up = base - jitter + rng.below(2 * jitter + 1);
                let down = base - jitter + rng.below(2 * jitter + 1);
                // The answer arrives later; feed it at its arrival time.
                sync(&mut c, t - up - down, up, down, skew);
                next += every;
            }
            if !c.is_set() {
                continue;
            }
            let (tick, off) = (c.ticks(t), c.offset(t));
            if t >= start + settle {
                worst = worst.max((off - skew).abs());
            }
            if let Some((pt, po)) = last {
                let moved = tick.wrapping_sub(pt) & 0x7FFF_FFFF;
                if moved > 1 {
                    jumps += 1;
                }
                biggest = biggest.max((off - po).abs());
            }
            last = Some((tick, off));
        }
        (worst, jumps, biggest)
    }

    #[test]
    fn jittery_syncs_never_move_the_clock_by_whole_ticks() {
        // The latency audit's profiles, up to a 180 ms ±40 round trip (90 ±20
        // each way): after the first sample the clock only ever slews, 1 ms
        // at a time, and after 30 s it is within half the one-way jitter
        // (plus the 5 ms tick quantisation) of the server's.
        for (base, jitter) in [(0, 0), (20, 3), (50, 10), (90, 20)] {
            for seed in 1..20 {
                let skew = 123_456 + seed as i64 * 7;
                let (worst, jumps, biggest) = run(skew, base.max(1), jitter, 5_000, 30_000, seed);
                assert_eq!(
                    jumps, 0,
                    "base {base} jitter {jitter} seed {seed}: tick skipped"
                );
                assert!(
                    biggest <= 1,
                    "base {base} jitter {jitter} seed {seed}: offset moved {biggest} ms at once"
                );
                assert!(
                    worst <= jitter as i64 / 2 + 6,
                    "base {base} jitter {jitter} seed {seed}: {worst} ms off"
                );
            }
        }
    }

    #[test]
    fn the_first_sample_sets_the_clock_at_once() {
        let mut c = ServerClock::default();
        assert_eq!(c.offset(5_000), 0);
        sync(&mut c, 5_000, 40, 40, -2_000_000);
        // [10·S − recv, 10·S + 10 − sent]: the middle is within 5 ms.
        assert!((c.offset(5_080) + 2_000_000).abs() <= 5);
    }

    #[test]
    fn a_small_correction_slews_and_a_large_one_steps() {
        let mut c = ServerClock::default();
        sync(&mut c, 0, 10, 10, 1_000);
        let before = c.offset(20);
        // A later sample alone says 30 ms more: the clock moves 1 ms per
        // SLEW_MS until it gets there.
        c.add(10_000, 10_000, server_tick(10_000, before + 30));
        // The intersection with the first sample is empty, so the newest wins.
        assert_eq!(c.offset(10_000), before);
        assert_eq!(c.offset(10_000 + 10 * SLEW_MS), before + 10);
        assert_eq!(c.offset(10_000 + 100 * SLEW_MS), c.target);
        // The server's clock jumps by a second: no slewing that.
        c.add(20_000, 20_000, server_tick(20_000, before + 1_000));
        assert!((c.offset(20_000) - (before + 1_000)).abs() <= 10);
    }

    #[test]
    fn the_server_tick_wraps_at_31_bits() {
        let mut c = ServerClock::default();
        // The server stamps its reply 5 ms before its tick wraps to 0.
        let skew = (0x7FFF_FFFFi64 + 1) * 10 - 5 - 1_000_000;
        sync(&mut c, 999_980, 20, 20, skew);
        assert_eq!(server_tick(1_000_000, skew), 0x7FFF_FFFF);
        let t = c.ticks(1_000_040);
        assert!(t <= 4 || t >= 0x7FFF_FFFE, "{t:#x}");
        assert!(c.ticks(1_000_100) < 10);
    }
}
