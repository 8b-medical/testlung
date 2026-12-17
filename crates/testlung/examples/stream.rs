//! The README's library example: stream lung pressure and volume.
//!
//! `cargo run --example stream -- COM3 "SL01234 40000 40000 28000 2500" SL01234.pvl`

use testlung::{Calibration, CheckCode, ComplianceSetting, LungSensor, Processor, Zero};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let [_, port, code, pvl] = args.as_slice() else {
        return Err("usage: stream PORT CHECK_CODE PVL_FILE".into());
    };

    let code: CheckCode = code.parse()?;
    let calibration = Calibration::load(pvl)?;

    let mut lung = testlung::open(port)?; // or "/dev/ttyUSB0"
    lung.start()?;

    // Zero with the lung vented, as PneuView does. V1 is the lung pressure sensor.
    let mut vented = Vec::new();
    while vented.len() < Zero::PNEUVIEW_FRAMES {
        if let Ok(frame) = lung.next_frame()? {
            vented.push(frame);
        }
    }
    let zero = Zero::from_frames(&vented, LungSensor::V1).unwrap();

    let setting = ComplianceSetting::from_l_per_cmh2o(0.10).unwrap();
    let mut processor = Processor::new(code.gains, zero).with_volume(calibration, setting);
    loop {
        match lung.next_frame()? {
            Ok(frame) => {
                let sample = processor.process(frame);
                println!("{:.2} cmH2O, {:?} mL", sample.reading.lung_cmh2o(), sample.volume_ml);
            }
            Err(bad) => eprintln!("{bad}"),
        }
    }
}
