//! Channel gains, from the lung's check code.
//!
//! Each lung ships with a serial number and a four-number check code, entered together
//! in PneuView (for example `SL01234 40000 40000 28000 2500`). The four numbers are the
//! gains of the four channels, in the order of [`Gains`]'s fields.

use std::fmt;
use std::str::FromStr;

/// Gains for the four channels. See [`crate::units`] for how each is applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Gains {
    /// Proximal (airway) pressure, in 0.0001 × 0.01 cmH2O per count.
    pub proximal: u32,
    /// Lung pressure, in 0.0001 × 0.01 cmH2O per count.
    pub lung: u32,
    /// High pressure, in 0.00001 × 0.1 psi per count.
    pub high: u32,
    /// User input, in 0.0001 × 0.01 V per count.
    pub user: u32,
}

/// A lung's serial number (optional) and check code.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CheckCode {
    /// Serial number, such as `SL01234`, if one was given.
    pub serial: Option<String>,
    /// The four gains.
    pub gains: Gains,
}

/// A check code that doesn't parse.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("expected four whole numbers, optionally after a serial number (e.g. `SL01234 40000 40000 28000 2500`): {0}")]
pub struct ParseCheckCodeError(String);

impl FromStr for CheckCode {
    type Err = ParseCheckCodeError;

    /// Parse `SERIAL A B C D` or `A B C D`, separated by spaces, commas, or dashes.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let fail = |why: &str| ParseCheckCodeError(why.to_owned());
        let mut parts: Vec<&str> =
            s.split(|c: char| c.is_whitespace() || c == ',' || c == '-').filter(|p| !p.is_empty()).collect();
        let serial = match parts.len() {
            4 => None,
            5 => Some(parts.remove(0).to_owned()),
            n => return Err(fail(&format!("found {n} parts"))),
        };
        if serial.as_ref().is_some_and(|s| s.parse::<u32>().is_ok()) {
            return Err(fail("five numbers; the serial number comes first and isn't all digits"));
        }
        let mut g = [0u32; 4];
        for (slot, part) in g.iter_mut().zip(&parts) {
            *slot = part.parse().map_err(|_| fail(&format!("`{part}` isn't a whole number")))?;
        }
        Ok(Self { serial, gains: Gains { proximal: g[0], lung: g[1], high: g[2], user: g[3] } })
    }
}

impl fmt::Display for CheckCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(serial) = &self.serial {
            write!(f, "{serial} ")?;
        }
        let g = &self.gains;
        write!(f, "{} {} {} {}", g.proximal, g.lung, g.high, g.user)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_with_and_without_serial() {
        let gains = Gains { proximal: 40000, lung: 40100, high: 28000, user: 2500 };
        let with: CheckCode = "SL01234 40000 40100 28000 2500".parse().unwrap();
        assert_eq!(with, CheckCode { serial: Some("SL01234".into()), gains });
        let without: CheckCode = "40000-40100-28000-2500".parse().unwrap();
        assert_eq!(without, CheckCode { serial: None, gains });
        assert_eq!(with.to_string(), "SL01234 40000 40100 28000 2500");
    }

    #[test]
    fn rejects_malformed_codes() {
        for bad in ["", "1 2 3", "SL01234 1 2 3", "1 2 3 x", "1 2 3 4 5", "A B 1 2 3"] {
            assert!(bad.parse::<CheckCode>().is_err(), "{bad:?} parsed");
        }
    }
}
