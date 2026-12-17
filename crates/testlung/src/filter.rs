//! PneuView's smoothing.
//!
//! Each channel of a [`Reading`] goes through an 8-sample moving average (integer,
//! truncating toward zero), then a 4-pole IIR low-pass:
//!
//! ```text
//! y = 0.289459096·x + 1.066022414·y1 − 0.42615142·y2 + 0.075714494·y3 − 0.005044584·y4
//! ```
//!
//! That is four cascaded one-pole filters, each with its pole at about 0.2665 (at
//! 100 Hz), and unity gain at DC. The filter keeps full precision internally; its output is
//! truncated toward zero.
//!
//! Both stages start at zero, so the first ~20 outputs ramp up from 0. PneuView does
//! the same; [`Filter::new`] matches it. Results match PneuView's except, rarely, by one
//! unit where its 80-bit x87 arithmetic and our `f64` round differently.

use crate::units::Reading;

const B0: f64 = 0.289459096;
const A: [f64; 4] = [1.066022414, -0.42615142, 0.075714494, -0.005044584];

#[derive(Clone, Copy, Debug, Default)]
struct Channel {
    ring: [i32; 8],
    y: [f64; 4],
}

impl Channel {
    fn step(&mut self, slot: usize, x: i32) -> i32 {
        self.ring[slot] = x;
        let average = self.ring.iter().map(|&v| i64::from(v)).sum::<i64>() / 8;
        let y = B0 * average as f64 + A.iter().zip(&self.y).map(|(a, y)| a * y).sum::<f64>();
        self.y = [y, self.y[0], self.y[1], self.y[2]];
        y.trunc() as i32
    }
}

/// PneuView's moving average plus low-pass, for all four channels.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    channels: [Channel; 4],
    count: usize,
}

impl Filter {
    /// A filter with all state at zero, as PneuView starts.
    pub fn new() -> Self {
        Self::default()
    }

    /// Filter the next reading.
    pub fn apply(&mut self, reading: Reading) -> Reading {
        let slot = self.count % 8;
        self.count = self.count.wrapping_add(1);
        let mut out = reading.to_array();
        for (channel, v) in self.channels.iter_mut().zip(&mut out) {
            *v = channel.step(slot, *v);
        }
        Reading::from_array(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coefficients_are_four_one_pole_stages_with_unity_dc_gain() {
        let pole = A[0] / 4.0;
        assert!((pole - 0.2665).abs() < 1e-4, "pole {pole}");
        assert!((B0 - (1.0 - pole).powi(4)).abs() < 1e-8);
        let dc = B0 / (1.0 - A.iter().sum::<f64>());
        assert!((dc - 1.0).abs() < 1e-8, "DC gain {dc}");
    }

    #[test]
    fn settles_on_a_constant_input() {
        let mut filter = Filter::new();
        let input = Reading { proximal: 1234, lung: -567, high: 89, user: 0 };
        let first = filter.apply(input);
        assert!(first.proximal.abs() < 100, "starts near zero, got {first:?}");
        let mut last = first;
        for _ in 0..100 {
            last = filter.apply(input);
        }
        for (got, want) in last.to_array().into_iter().zip(input.to_array()) {
            assert!((got - want).abs() <= 1, "settled at {got}, input {want}");
        }
    }

    #[test]
    fn averages_eight_samples() {
        // A one-sample spike of 800 moves the 8-sample average by 100 for 8 samples.
        let mut filter = Filter::new();
        let spike = Reading { proximal: 800, ..Reading::default() };
        let out: Vec<i32> = std::iter::once(spike)
            .chain(std::iter::repeat_n(Reading::default(), 30))
            .map(|r| filter.apply(r).proximal)
            .collect();
        let peak = *out.iter().max().unwrap();
        assert!((60..100).contains(&peak), "peak {peak}");
        assert_eq!(*out.last().unwrap(), 0);
    }
}
