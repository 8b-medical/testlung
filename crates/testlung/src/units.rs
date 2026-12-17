//! Raw counts to engineering units, the way PneuView 1.1.6 does it.
//!
//! Integer math, truncating toward zero, per channel:
//!
//! | Channel   | Input            | Formula                                  | Unit       |
//! | --------- | ---------------- | ---------------------------------------- | ---------- |
//! | proximal  | `raw[0]`         | `(in − zero) · gain / 10000`             | 0.01 cmH2O |
//! | lung      | `raw[1]` (or 2)  | `(in − zero) · gain / 10000`             | 0.01 cmH2O |
//! | high      | `raw[3]`         | `(max(in, zero) − zero) · gain / 100000` | 0.1 psi    |
//! | user      | `raw[4]`         | `(in − zero) · gain / 10000`             | 0.01 V     |
//!
//! High pressure never goes below zero. `raw[2]` isn't used unless [`LungSensor::V2`] is
//! picked.

use crate::frame::Frame;
use crate::gains::Gains;

/// Which raw value feeds lung pressure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LungSensor {
    /// `raw[1]`, the lung pressure sensor. PneuView's normal choice.
    #[default]
    V1,
    /// `raw[2]`, which PneuView uses in place of `raw[1]` in another lung mode.
    V2,
}

/// Zero offsets in raw counts, one per channel, taken while the lung is vented to
/// atmosphere.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Zero {
    /// Proximal pressure offset.
    pub proximal: i32,
    /// Lung pressure offset.
    pub lung: i32,
    /// High pressure offset.
    pub high: i32,
    /// User input offset.
    pub user: i32,
}

impl Zero {
    /// PneuView zeros from the mean of this many frames.
    pub const PNEUVIEW_FRAMES: usize = 10;

    /// Zero offsets from frames taken while vented: each channel's mean, truncated.
    /// PneuView uses [`PNEUVIEW_FRAMES`](Self::PNEUVIEW_FRAMES). `None` if `frames` is
    /// empty.
    pub fn from_frames(frames: &[Frame], lung: LungSensor) -> Option<Self> {
        let n = i64::try_from(frames.len()).ok().filter(|&n| n > 0)?;
        let mut sums = [0i64; 4];
        for frame in frames {
            for (sum, v) in sums.iter_mut().zip(inputs(frame, lung)) {
                *sum += i64::from(v);
            }
        }
        let mean = |s: i64| i32::try_from(s / n).expect("mean of i32 values fits in i32");
        Some(Self { proximal: mean(sums[0]), lung: mean(sums[1]), high: mean(sums[2]), user: mean(sums[3]) })
    }
}

/// One reading in PneuView's integer units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Reading {
    /// Proximal (airway) pressure, 0.01 cmH2O.
    pub proximal: i32,
    /// Lung pressure, 0.01 cmH2O.
    pub lung: i32,
    /// High pressure, 0.1 psi, never negative.
    pub high: i32,
    /// User input, 0.01 V.
    pub user: i32,
}

impl Reading {
    /// Proximal (airway) pressure in cmH2O.
    pub fn proximal_cmh2o(&self) -> f64 {
        f64::from(self.proximal) / 100.0
    }

    /// Lung pressure in cmH2O.
    pub fn lung_cmh2o(&self) -> f64 {
        f64::from(self.lung) / 100.0
    }

    /// High pressure in psi.
    pub fn high_psi(&self) -> f64 {
        f64::from(self.high) / 10.0
    }

    /// User input in volts.
    pub fn user_volts(&self) -> f64 {
        f64::from(self.user) / 100.0
    }

    /// The channels in field order.
    pub fn to_array(self) -> [i32; 4] {
        [self.proximal, self.lung, self.high, self.user]
    }

    /// Build from channels in field order.
    pub fn from_array(a: [i32; 4]) -> Self {
        Self { proximal: a[0], lung: a[1], high: a[2], user: a[3] }
    }
}

/// The raw counts each channel reads: proximal, lung, high, user.
pub fn inputs(frame: &Frame, lung: LungSensor) -> [i32; 4] {
    let r = frame.raw.map(i32::from);
    let lung = match lung {
        LungSensor::V1 => r[1],
        LungSensor::V2 => r[2],
    };
    [r[0], lung, r[3], r[4]]
}

/// Convert one frame, unfiltered.
pub fn convert(frame: &Frame, zero: &Zero, gains: &Gains, lung: LungSensor) -> Reading {
    let [p, l, h, u] = inputs(frame, lung);
    let scale = |input: i32, zero: i32, gain: u32, div: i64| {
        let v = (i64::from(input) - i64::from(zero)) * i64::from(gain) / div;
        i32::try_from(v).expect("count × gain / divisor fits in i32")
    };
    Reading {
        proximal: scale(p, zero.proximal, gains.proximal, 10_000),
        lung: scale(l, zero.lung, gains.lung, 10_000),
        high: scale(h.max(zero.high), zero.high, gains.high, 100_000),
        user: scale(u, zero.user, gains.user, 10_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAINS: Gains = Gains { proximal: 40000, lung: 40100, high: 28000, user: 2500 };
    const ZERO: Zero = Zero { proximal: 620, lung: 600, high: 70, user: 80 };

    #[test]
    fn converts_like_pneuview() {
        let frame = Frame { raw: [110, 2000, 9, 3570, 4080] };
        let r = convert(&frame, &ZERO, &GAINS, LungSensor::V1);
        // (110 − 620) · 40000 / 10000 = −2040, i.e. −20.40 cmH2O.
        assert_eq!(r.proximal, -2040);
        // (2000 − 600) · 40100 / 10000 = 5614.
        assert_eq!(r.lung, 5614);
        // (3570 − 70) · 28000 / 100000 = 980, i.e. 98.0 psi.
        assert_eq!(r.high, 980);
        // (4080 − 80) · 2500 / 10000 = 1000, i.e. 10.00 V.
        assert_eq!(r.user, 1000);
        assert_eq!(r.proximal_cmh2o(), -20.4);
        assert_eq!(r.high_psi(), 98.0);
    }

    #[test]
    fn truncates_toward_zero() {
        // (619 − 620) · 40000 / 10000 = −4 exactly; (619 − 620) · 2500 / 10000 = −0.25 → 0.
        let frame = Frame { raw: [619, 600, 0, 70, 79] };
        let r = convert(&frame, &ZERO, &GAINS, LungSensor::V1);
        assert_eq!((r.proximal, r.user), (-4, 0));
    }

    #[test]
    fn high_pressure_clamps_at_zero() {
        let frame = Frame { raw: [620, 600, 0, 45, 80] };
        assert_eq!(convert(&frame, &ZERO, &GAINS, LungSensor::V1).high, 0);
    }

    #[test]
    fn v2_replaces_v1() {
        let frame = Frame { raw: [620, 600, 700, 70, 80] };
        assert_eq!(convert(&frame, &ZERO, &GAINS, LungSensor::V2).lung, 401);
    }

    #[test]
    fn zero_is_the_truncated_mean() {
        let frames = [Frame { raw: [620, 600, 0, 70, 80] }, Frame { raw: [621, 601, 0, 71, 81] }];
        assert_eq!(
            Zero::from_frames(&frames, LungSensor::V1),
            Some(Zero { proximal: 620, lung: 600, high: 70, user: 80 })
        );
        assert_eq!(Zero::from_frames(&[], LungSensor::V1), None);
    }
}
