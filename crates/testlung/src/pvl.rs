//! The per-lung `.pvl` calibration file: lung pressure to volume.
//!
//! A `.pvl` file is plain text holding 40 numbers, one per line: 10 rows of 4
//! coefficients. Row *i* belongs to compliance setting *i*. For lung pressure *P* in
//! cmH2O:
//!
//! ```text
//! V (mL) = c0·P + c1·P² + c2·P³ + c3·P⁴
//! ```
//!
//! There is no constant term. Each lung has its own file, named after its serial number
//! (for example `SL01234.pvl`), from the manufacturer.

use std::path::Path;
use std::str::FromStr;

/// Rows in a `.pvl` file, one per compliance setting.
pub const ROWS: usize = 10;

/// Which row of the calibration to use: the lung's compliance setting.
///
/// Rows 0–9 are the settings 0.01–0.10 L/cmH2O, in steps of 0.01, as on the lung's
/// compliance scale and PneuView's menu. Row 9 (0.10 L/cmH2O) is the one the manual's
/// calibration check uses: a 1 L syringe should give 10 cmH2O.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ComplianceSetting(u8);

impl ComplianceSetting {
    /// Setting `row`, or `None` if it's 10 or more.
    pub fn new(row: u8) -> Option<Self> {
        (usize::from(row) < ROWS).then_some(Self(row))
    }

    /// The setting for a compliance in L/cmH2O (0.01–0.10, in steps of 0.01), or `None`
    /// if it isn't one of those.
    pub fn from_l_per_cmh2o(compliance: f64) -> Option<Self> {
        let hundredths = (compliance * 100.0).round();
        if (compliance * 100.0 - hundredths).abs() > 1e-6 || !(1.0..=10.0).contains(&hundredths) {
            return None;
        }
        Self::new(hundredths as u8 - 1)
    }

    /// The row index, 0–9.
    pub fn row(self) -> usize {
        usize::from(self.0)
    }

    /// The compliance in L/cmH2O.
    pub fn l_per_cmh2o(self) -> f64 {
        f64::from(self.0 + 1) / 100.0
    }
}

/// A parsed `.pvl` file.
#[derive(Clone, Debug, PartialEq)]
pub struct Calibration {
    rows: [[f64; 4]; ROWS],
}

/// Why a `.pvl` file didn't load.
#[derive(Debug, thiserror::Error)]
pub enum PvlError {
    /// The file couldn't be read.
    #[error("reading the .pvl file: {0}")]
    Io(#[from] std::io::Error),
    /// A token isn't a number.
    #[error(".pvl value {index} is `{token}`, not a number")]
    NotANumber {
        /// Position of the token, from 0.
        index: usize,
        /// The token.
        token: String,
    },
    /// The file doesn't hold exactly 40 numbers.
    #[error(".pvl file holds {0} numbers, expected 40")]
    Count(usize),
}

impl FromStr for Calibration {
    type Err = PvlError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let values = s
            .split_whitespace()
            .enumerate()
            .map(|(index, token)| {
                token
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| PvlError::NotANumber { index, token: token.to_owned() })
            })
            .collect::<Result<Vec<f64>, _>>()?;
        if values.len() != ROWS * 4 {
            return Err(PvlError::Count(values.len()));
        }
        let mut rows = [[0.0; 4]; ROWS];
        for (row, chunk) in rows.iter_mut().zip(values.chunks_exact(4)) {
            row.copy_from_slice(chunk);
        }
        Ok(Self { rows })
    }
}

impl Calibration {
    /// Load a `.pvl` file.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, PvlError> {
        std::fs::read_to_string(path)?.parse()
    }

    /// Build from coefficients directly.
    pub fn from_rows(rows: [[f64; 4]; ROWS]) -> Self {
        Self { rows }
    }

    /// The coefficients for a setting: `[c0, c1, c2, c3]`.
    pub fn row(&self, setting: ComplianceSetting) -> [f64; 4] {
        self.rows[setting.row()]
    }

    /// Volume in mL for lung pressure in cmH2O.
    pub fn volume_ml(&self, setting: ComplianceSetting, lung_cmh2o: f64) -> f64 {
        let [c0, c1, c2, c3] = self.row(setting);
        let p = lung_cmh2o;
        p * (c0 + p * (c1 + p * (c2 + p * c3)))
    }

    /// Volume as PneuView shows it: whole mL, truncated toward zero, from lung pressure
    /// in 0.01 cmH2O (a [`Reading`](crate::Reading)'s `lung`).
    pub fn volume_ml_pneuview(&self, setting: ComplianceSetting, lung: i32) -> i32 {
        self.volume_ml(setting, 0.01 * f64::from(lung)).trunc() as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> String {
        // Row i: c0 = 10·(i + 1), c1 = 0.1, c2 = −0.001, c3 = 0.00001. CRLF, as the files are.
        (0..ROWS).flat_map(|i| [format!("{}", 10 * (i + 1)), "0.1".into(), "-0.001".into(), "0.00001".into()]).fold(
            String::new(),
            |mut s, v| {
                s.push_str(&v);
                s.push_str("\r\n");
                s
            },
        )
    }

    #[test]
    fn parses_and_evaluates() {
        let cal: Calibration = sample().parse().unwrap();
        let row9 = ComplianceSetting::new(9).unwrap();
        assert_eq!(cal.row(row9), [100.0, 0.1, -0.001, 0.00001]);
        // 100·10 + 0.1·100 − 0.001·1000 + 0.00001·10000 = 1000 + 10 − 1 + 0.1
        assert!((cal.volume_ml(row9, 10.0) - 1009.1).abs() < 1e-9);
        assert_eq!(cal.volume_ml_pneuview(row9, 1000), 1009);
        assert_eq!(cal.volume_ml(row9, 0.0), 0.0);
    }

    #[test]
    fn rejects_wrong_counts_and_junk() {
        assert!(matches!("1 2 3".parse::<Calibration>(), Err(PvlError::Count(3))));
        let junk = sample().replacen("0.1", "x", 1);
        assert!(matches!(junk.parse::<Calibration>(), Err(PvlError::NotANumber { index: 1, .. })));
        assert!(matches!(format!("{} 1", sample()).parse::<Calibration>(), Err(PvlError::Count(41))));
    }

    #[test]
    fn settings_stop_at_nine() {
        assert_eq!(ComplianceSetting::new(9).map(ComplianceSetting::row), Some(9));
        assert_eq!(ComplianceSetting::new(10), None);
    }

    #[test]
    fn settings_from_compliance() {
        let s = |c| ComplianceSetting::from_l_per_cmh2o(c).map(ComplianceSetting::row);
        assert_eq!((s(0.01), s(0.03), s(0.1)), (Some(0), Some(2), Some(9)));
        assert_eq!((s(0.0), s(0.11), s(0.015)), (None, None, None));
        assert_eq!(ComplianceSetting::new(4).unwrap().l_per_cmh2o(), 0.05);
    }
}
