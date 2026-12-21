//! Evenly spaced times for frames that arrive in clumps.

/// The lung's nominal frame period, in seconds.
const PERIOD: f64 = 0.01;
/// How much of each frame's timing error goes into its time. With `PERIOD_GAIN`,
/// critically damped, settling in a few seconds.
const TIME_GAIN: f64 = 0.02;
/// How much of each frame's timing error goes into the period.
const PERIOD_GAIN: f64 = 0.0001;
/// An error past this means a stall or an outage, not clumping.
const STALL: f64 = 0.1;

/// Works out when each frame was sent from when it arrived.
///
/// The lung sends at a steady rate, but USB adapters and networks deliver frames in clumps
/// (often every 16 ms) and sometimes late. This follows the lung's own rate instead.
#[derive(Debug)]
pub(crate) struct FrameClock {
    last: Option<f64>,
    period: f64,
    /// When frames started arriving late, while they still are.
    late_since: Option<f64>,
}

impl FrameClock {
    pub(crate) fn new() -> Self {
        Self { last: None, period: PERIOD, late_since: None }
    }

    /// The time of a frame that arrived at `arrival` seconds. Always later than the last.
    pub(crate) fn tick(&mut self, arrival: f64) -> f64 {
        let t = match self.last {
            None => arrival,
            Some(last) => {
                let expected = last + self.period;
                let error = arrival - expected;
                if error > STALL {
                    // A backlog catches up at once and keeps its own times. If frames are
                    // still late after that, some were never sent: skip over the outage.
                    let since = *self.late_since.get_or_insert(arrival);
                    if arrival - since > STALL { arrival } else { expected }
                } else {
                    self.late_since = None;
                    if error < -STALL {
                        // Ahead of the lung: wait for it.
                        last + 0.01 * self.period
                    } else {
                        self.period = (self.period + PERIOD_GAIN * error).clamp(0.9 * PERIOD, 1.1 * PERIOD);
                        // Never backward, however early a frame seems.
                        (expected + TIME_GAIN * error).max(last + 0.01 * self.period)
                    }
                }
            }
        };
        self.last = Some(t);
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A measured lung: 99.2 frames/s through an adapter that delivers every 16 ms.
    const REAL_PERIOD: f64 = 1.0 / 99.2;

    fn clumped(t: f64) -> f64 {
        (t / 0.016).ceil() * 0.016
    }

    #[test]
    fn evens_out_clumps() {
        let mut clock = FrameClock::new();
        let times: Vec<f64> = (0..3000).map(|i| clock.tick(clumped(i as f64 * REAL_PERIOD))).collect();
        for pair in times[500..].windows(2) {
            assert!((pair[1] - pair[0] - REAL_PERIOD).abs() < 0.0005, "{pair:?}");
        }
        // Never far from the truth: the average clump delay is 8 ms.
        assert!((times[2999] - 2999.0 * REAL_PERIOD - 0.008).abs() < 0.002);
    }

    /// Check every frame's time when those sent during the stall arrive together after it.
    fn check_burst(stall: std::ops::Range<f64>) {
        let mut clock = FrameClock::new();
        let mut last = -1.0;
        for i in 0..3000 {
            let sent = i as f64 * REAL_PERIOD;
            let arrival = if stall.contains(&sent) { stall.end } else { clumped(sent) };
            let t = clock.tick(arrival);
            assert!(t > last);
            assert!(i < 500 || (t - sent - 0.008).abs() < 0.02, "frame {i}: sent {sent}, got {t}");
            last = t;
        }
    }

    #[test]
    fn a_late_burst_keeps_its_own_times() {
        check_burst(20.0..20.4);
        check_burst(20.0..23.0);
    }

    #[test]
    fn skips_an_outage() {
        let mut clock = FrameClock::new();
        let mut last = -1.0;
        for i in 0..3000 {
            // The lung is off from 15 to 20 s.
            let sent = i as f64 * REAL_PERIOD + if i < 1488 { 0.0 } else { 5.0 };
            let t = clock.tick(clumped(sent));
            assert!(t > last);
            // Only the first few frames after it are misplaced.
            assert!(i < 500 || (1488..1502).contains(&i) || (t - sent - 0.008).abs() < 0.02, "frame {i}: {sent}, {t}");
            last = t;
        }
    }
}
