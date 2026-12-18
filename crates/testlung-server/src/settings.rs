//! Settings that persist between runs: where the lung is and how to read it.

use std::path::PathBuf;
use std::{fs, io};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use testlung::{Calibration, CheckCode, ComplianceSetting, LungSensor};

use crate::connection::Connection;

/// Which raw value is lung pressure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sensor {
    /// `v1`, the lung pressure sensor (PneuView's normal choice).
    #[default]
    V1,
    /// `v2`, the third pressure sensor.
    V2,
}

impl From<Sensor> for LungSensor {
    fn from(s: Sensor) -> Self {
        match s {
            Sensor::V1 => LungSensor::V1,
            Sensor::V2 => LungSensor::V2,
        }
    }
}

/// A `.pvl` calibration file, kept whole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PvlFile {
    /// File name, for display.
    pub name: String,
    /// Contents.
    pub text: String,
}

/// Everything the user sets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The last connection used.
    pub connection: Option<Connection>,
    /// The lung's check code, as entered. Always valid when set.
    pub check_code: Option<String>,
    /// The lung's `.pvl` file. Always valid when set.
    pub pvl: Option<PvlFile>,
    /// Compliance setting in L/cmH2O, 0.01–0.10.
    pub compliance: f64,
    /// Which raw value is lung pressure.
    pub lung_sensor: Sensor,
    /// Frames averaged for the zero offsets.
    pub zero_frames: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            connection: None,
            check_code: None,
            pvl: None,
            compliance: 0.10,
            lung_sensor: Sensor::V1,
            zero_frames: testlung::Zero::PNEUVIEW_FRAMES,
        }
    }
}

impl Settings {
    /// The parsed check code.
    pub fn check_code(&self) -> Option<CheckCode> {
        self.check_code.as_deref().and_then(|c| c.parse().ok())
    }

    /// The parsed calibration.
    pub fn calibration(&self) -> Option<Calibration> {
        self.pvl.as_ref().and_then(|p| p.text.parse().ok())
    }

    /// The compliance setting.
    pub fn compliance_setting(&self) -> Option<ComplianceSetting> {
        ComplianceSetting::from_l_per_cmh2o(self.compliance)
    }
}

/// Where settings are saved. `None` keeps them in memory only.
#[derive(Clone, Debug, Default)]
pub struct Store {
    path: Option<PathBuf>,
}

impl Store {
    /// Save to (and load from) this JSON file.
    pub fn file(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    /// Don't save.
    pub fn memory() -> Self {
        Self { path: None }
    }

    /// The saved settings, or the defaults if there's no file yet.
    pub fn load(&self) -> Result<Settings> {
        let Some(path) = &self.path else { return Ok(Settings::default()) };
        match fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).with_context(|| format!("reading {}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Save, replacing the file in one step.
    pub fn save(&self, settings: &Settings) -> Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(settings)?)
            .with_context(|| format!("writing {}", tmp.display()))?;
        fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))
    }
}
