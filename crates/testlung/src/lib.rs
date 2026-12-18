//! Unofficial driver for Michigan Instruments test lungs that use the PneuView serial
//! interface (tested on a Model 3600i Single Lung).
//!
//! The pieces, from the wire up:
//!
//! - [`command`]: the start and stop commands, and the link settings.
//! - [`frame`]: the 12-byte stream frames and a resyncing [`frame::Decoder`].
//! - [`gains`]: the four channel gains, which are the lung's check code.
//! - [`units`]: raw counts to cmH2O, psi, and volts, using the gains and zero offsets.
//! - [`filter`]: PneuView's smoothing (8-sample average, then a 4-pole low-pass).
//! - [`pvl`]: the per-lung `.pvl` calibration file, which turns lung pressure into volume.
//! - [`Processor`]: all of the above for one stream.
//! - [`Lung`]: the link to a lung over any `Read + Write` transport, with a serial-port
//!   backend behind the `serial` feature and a network one ([`rfc2217`], for a serial
//!   server such as `ser2net`) behind the `rfc2217` feature.
//!
//! See `PROTOCOL.md` in the repository for the protocol itself.
//!
//! Not a medical device. For bench testing only.

#![warn(missing_docs)]

pub mod command;
pub mod filter;
pub mod frame;
pub mod gains;
mod lung;
mod processor;
pub mod pvl;
#[cfg(feature = "rfc2217")]
pub mod rfc2217;
pub mod units;

pub use frame::{Frame, FrameError};
pub use gains::{CheckCode, Gains};
pub use lung::Lung;
#[cfg(feature = "serial")]
pub use lung::open;
pub use processor::{Processor, Sample};
pub use pvl::{Calibration, ComplianceSetting};
pub use units::{LungSensor, Reading, Zero};
