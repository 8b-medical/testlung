//! `testlung`: stream a test lung to CSV, or check a `.pvl` file.

use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use testlung::{Calibration, CheckCode, ComplianceSetting, LungSensor, Processor, Zero};

#[derive(Parser)]
#[command(version, about = "Unofficial tool for Michigan Instruments test lungs with the PneuView serial interface")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Stream readings as CSV to stdout until Ctrl+C or --seconds.
    ///
    /// Without --check-code, prints raw counts only. With it, zeros every channel on
    /// the first frames (vent the lung before starting, and leave the user input at
    /// 0 V) and adds pressures. With --pvl too, adds volume. Bad frames are reported on
    /// stderr and skipped.
    Stream {
        /// Serial port, such as COM3 or /dev/ttyUSB0.
        #[arg(long)]
        port: String,
        /// The lung's check code: four numbers, optionally after the serial number,
        /// e.g. "SL01234 40000 40000 28000 2500".
        #[arg(long)]
        check_code: Option<CheckCode>,
        /// The lung's .pvl calibration file.
        #[arg(long, requires_all = ["check_code", "compliance"])]
        pvl: Option<PathBuf>,
        /// The lung's compliance setting in L/cmH2O, 0.01–0.10, as on its compliance scale.
        #[arg(long, value_parser = parse_setting)]
        compliance: Option<ComplianceSetting>,
        /// Which raw value is lung pressure.
        #[arg(long, value_enum, default_value_t = Sensor::V1)]
        lung_sensor: Sensor,
        /// Frames to average for the zero offsets.
        #[arg(long, default_value_t = Zero::PNEUVIEW_FRAMES)]
        zero_frames: usize,
        /// Stop after this many seconds.
        #[arg(long)]
        seconds: Option<f64>,
    },
    /// Print volume against lung pressure from a .pvl file, for checking it.
    Volume {
        /// The .pvl file.
        pvl: PathBuf,
        /// Compliance setting in L/cmH2O, 0.01–0.10.
        #[arg(long, value_parser = parse_setting)]
        compliance: ComplianceSetting,
        /// Lung pressures in cmH2O.
        #[arg(long, num_args = 1.., default_values_t = [5.0, 10.0, 20.0, 40.0])]
        pressure: Vec<f64>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Sensor {
    V1,
    V2,
}

fn parse_setting(s: &str) -> Result<ComplianceSetting, String> {
    s.parse::<f64>()
        .ok()
        .and_then(ComplianceSetting::from_l_per_cmh2o)
        .ok_or_else(|| format!("`{s}` isn't a compliance setting from 0.01 to 0.10 L/cmH2O"))
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Stream { port, check_code, pvl, compliance, lung_sensor, zero_frames, seconds } => {
            let lung_sensor = match lung_sensor {
                Sensor::V1 => LungSensor::V1,
                Sensor::V2 => LungSensor::V2,
            };
            let volume = match (pvl, compliance) {
                (Some(path), Some(setting)) => {
                    Some((Calibration::load(&path).with_context(|| format!("loading {}", path.display()))?, setting))
                }
                _ => None,
            };
            stream(&port, check_code, volume, lung_sensor, zero_frames, seconds)
        }
        Command::Volume { pvl, compliance, pressure } => {
            let cal = Calibration::load(&pvl).with_context(|| format!("loading {}", pvl.display()))?;
            println!("lung_cmh2o,volume_ml");
            for p in pressure {
                println!("{p},{:.1}", cal.volume_ml(compliance, p));
            }
            Ok(())
        }
    }
}

fn stream(
    port: &str,
    check_code: Option<CheckCode>,
    volume: Option<(Calibration, ComplianceSetting)>,
    lung_sensor: LungSensor,
    zero_frames: usize,
    seconds: Option<f64>,
) -> Result<()> {
    if check_code.is_some() && zero_frames == 0 {
        bail!("--zero-frames must be at least 1");
    }
    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();
    ctrlc::set_handler(move || r.store(false, Ordering::SeqCst)).context("installing the Ctrl+C handler")?;

    let mut lung = testlung::open(port).with_context(|| format!("opening {port}"))?;
    lung.start().context("sending start")?;
    let t0 = Instant::now();
    let deadline = seconds.map(|s| t0 + Duration::from_secs_f64(s));

    let mut out = io::stdout().lock();
    let mut processor: Option<Processor> = None;
    let mut zeroing = Vec::with_capacity(zero_frames);
    let mut bad = 0u64;
    let result = (|| -> Result<()> {
        let header = match (&check_code, &volume) {
            (None, _) => "t_s,v0,v1,v2,v3,v4",
            (Some(_), None) => "t_s,v0,v1,v2,v3,v4,proximal_cmh2o,lung_cmh2o,high_psi,user_v",
            (Some(_), Some(_)) => "t_s,v0,v1,v2,v3,v4,proximal_cmh2o,lung_cmh2o,high_psi,user_v,volume_ml",
        };
        writeln!(out, "{header}")?;
        if check_code.is_some() {
            eprintln!("Zeroing on the first {zero_frames} frames; the lung must be vented to atmosphere.");
        }
        while running.load(Ordering::SeqCst) && deadline.is_none_or(|d| Instant::now() < d) {
            let frame = match lung.next_frame().context("reading from the lung")? {
                Ok(frame) => frame,
                Err(e) => {
                    bad += 1;
                    eprintln!("bad data: {e}");
                    continue;
                }
            };
            let t = t0.elapsed().as_secs_f64();
            let [v0, v1, v2, v3, v4] = frame.raw;
            let Some(code) = &check_code else {
                writeln!(out, "{t:.3},{v0},{v1},{v2},{v3},{v4}")?;
                continue;
            };
            if processor.is_none() {
                zeroing.push(frame);
                if zeroing.len() < zero_frames {
                    continue;
                }
                let zero = Zero::from_frames(&zeroing, lung_sensor).expect("zeroing frames isn't empty");
                eprintln!("Zero offsets: {zero:?}");
                let mut p = Processor::new(code.gains, zero).with_lung_sensor(lung_sensor);
                if let Some((cal, setting)) = volume.clone() {
                    p = p.with_volume(cal, setting);
                }
                processor = Some(p);
                continue;
            }
            let s = processor.as_mut().expect("set above").process(frame);
            let r = s.reading;
            write!(
                out,
                "{t:.3},{v0},{v1},{v2},{v3},{v4},{:.2},{:.2},{:.1},{:.2}",
                r.proximal_cmh2o(),
                r.lung_cmh2o(),
                r.high_psi(),
                r.user_volts()
            )?;
            match s.volume_ml {
                Some(v) => writeln!(out, ",{v}")?,
                None => writeln!(out)?,
            }
        }
        Ok(())
    })();
    let stopped = lung.stop().context("sending stop");
    if bad > 0 {
        eprintln!("{bad} bad frame(s) or resyncs");
    }
    result.and(stopped)
}
