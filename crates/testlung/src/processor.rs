use crate::filter::Filter;
use crate::frame::Frame;
use crate::gains::Gains;
use crate::pvl::{Calibration, ComplianceSetting};
use crate::units::{LungSensor, Reading, Zero, convert};

/// Turns frames into readings the way PneuView does: convert, filter, and (with a
/// calibration) compute volume.
#[derive(Clone, Debug)]
pub struct Processor {
    gains: Gains,
    zero: Zero,
    lung_sensor: LungSensor,
    volume: Option<(Calibration, ComplianceSetting)>,
    filter: Filter,
}

/// One processed frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// The frame as received.
    pub frame: Frame,
    /// Converted, before filtering.
    pub unfiltered: Reading,
    /// Converted and filtered: what PneuView shows.
    pub reading: Reading,
    /// Volume in whole mL, from the filtered lung pressure, if a calibration is set.
    pub volume_ml: Option<i32>,
}

impl Processor {
    /// A processor with fresh filter state.
    pub fn new(gains: Gains, zero: Zero) -> Self {
        Self { gains, zero, lung_sensor: LungSensor::default(), volume: None, filter: Filter::new() }
    }

    /// Read lung pressure from another sensor.
    pub fn with_lung_sensor(mut self, lung_sensor: LungSensor) -> Self {
        self.lung_sensor = lung_sensor;
        self
    }

    /// Compute volume with this calibration and compliance setting.
    pub fn with_volume(mut self, calibration: Calibration, setting: ComplianceSetting) -> Self {
        self.volume = Some((calibration, setting));
        self
    }

    /// Change the compliance setting (for example when the lung's spring is moved).
    /// Does nothing without a calibration.
    pub fn set_compliance(&mut self, setting: ComplianceSetting) {
        if let Some((_, s)) = &mut self.volume {
            *s = setting;
        }
    }

    /// Replace the zero offsets. The filter keeps its state.
    pub fn set_zero(&mut self, zero: Zero) {
        self.zero = zero;
    }

    /// The zero offsets in use.
    pub fn zero(&self) -> Zero {
        self.zero
    }

    /// Which sensor feeds lung pressure.
    pub fn lung_sensor(&self) -> LungSensor {
        self.lung_sensor
    }

    /// Process the next frame.
    pub fn process(&mut self, frame: Frame) -> Sample {
        let unfiltered = convert(&frame, &self.zero, &self.gains, self.lung_sensor);
        let reading = self.filter.apply(unfiltered);
        let volume_ml = self.volume.as_ref().map(|(cal, setting)| cal.volume_ml_pneuview(*setting, reading.lung));
        Sample { frame, unfiltered, reading, volume_ml }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settles_to_converted_values_and_volume() {
        let gains = Gains { proximal: 40000, lung: 40000, high: 28000, user: 2500 };
        let zero = Zero { proximal: 600, lung: 600, high: 70, user: 80 };
        let mut rows = [[0.0; 4]; crate::pvl::ROWS];
        rows[9] = [100.0, 0.0, 0.0, 0.0];
        let setting = ComplianceSetting::new(9).unwrap();
        let mut p = Processor::new(gains, zero).with_volume(Calibration::from_rows(rows), setting);
        // Lung at 600 + 250 counts = 10.00 cmH2O, so 1000 mL once the filter settles.
        let frame = Frame { raw: [600, 850, 0, 70, 80] };
        let mut last = p.process(frame);
        assert_eq!(last.unfiltered.lung, 1000);
        for _ in 0..100 {
            last = p.process(frame);
        }
        assert!((last.reading.lung - 1000).abs() <= 1);
        assert!((last.volume_ml.unwrap() - 1000).abs() <= 1);
    }
}
