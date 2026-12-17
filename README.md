# testlung

An unofficial Rust library and command-line tool for Michigan Instruments, Inc. test
lungs that use the PneuView serial interface. It reads the lung's data stream and
converts it to pressures using the lung's own check code. With the lung's `.pvl`
calibration file, it also computes volume. For the supported channels on a Model 3600i
Single Lung, the pressure and volume calculations match PneuView 1.1.6.

**Not affiliated with or endorsed by Michigan Instruments, Inc.** This is not a medical
device, and it is not validated for clinical use, patient care, or regulatory testing.
Use it for bench testing and research, and check readings against calibrated
instruments where accuracy matters.

## Status

- Tested on one Model 3600i Single Lung, over a USB-serial adapter.
- Supported: proximal and lung pressure, the high-pressure port, the 0–10 V user input,
  and volume from the `.pvl` file.
- Not yet supported: flow and dual-lung models.

The protocol is written up in [PROTOCOL.md](PROTOCOL.md).

## What you need

- **The lung's check code.** PneuView asks for the lung's serial number followed by four
  numbers, for example `SL01234 40000 40000 28000 2500` (a made-up example; use your
  lung's own). The four numbers are the channel gains. They came with the lung.
- **The lung's `.pvl` file**, named after its serial number (e.g. `SL01234.pvl`). It came
  with the lung, usually on the PneuView CD. You only need it for volume.
- **A straight-through DB9 serial cable** from the lung to a standard USB-serial adapter.
  The lung's port is wired like a modem, so a null-modem cable won't work.

You don't need to open the lung.

## Command line

```sh
cargo install --git https://github.com/8b-medical/testlung testlung-cli
```

Vent the lung to atmosphere before you start: readings are zeroed against the first
10 frames, which take a tenth of a second. Then stream CSV with a header row to stdout:

```sh
testlung stream --port COM3 --check-code "SL01234 40000 40000 28000 2500" --pvl SL01234.pvl --compliance 0.10 > run.csv
```

- `--port` is the serial device: `COM3` on Windows, `/dev/ttyUSB0` on Linux,
  `/dev/cu.usbserial-…` on macOS.
- `--compliance` is the lung's compliance setting in L/cmH2O (0.01–0.10), as on its
  compliance scale. It picks the `.pvl` row.
- `--check-code` takes the serial number and four numbers, or just the four numbers.
  Leave it out to log raw counts only.
- Columns: time in seconds, the five raw values `v0`–`v4`, proximal and lung pressure
  (cmH2O), high pressure (psi), user input (V), and volume (mL).
- Bad frames are reported on stderr and skipped. Stop with Ctrl+C, or add `--seconds 60`.

To check a `.pvl` file, print volume at a few pressures:

```sh
testlung volume SL01234.pvl --compliance 0.10 --pressure 10 20
```

## Library

```toml
[dependencies]
testlung = { git = "https://github.com/8b-medical/testlung" }
```

```rust
use testlung::{Calibration, CheckCode, ComplianceSetting, LungSensor, Processor, Zero};

let code: CheckCode = "SL01234 40000 40000 28000 2500".parse()?;
let calibration = Calibration::load("SL01234.pvl")?;

let mut lung = testlung::open("COM3")?; // or "/dev/ttyUSB0"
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
```

`Lung` works over any `Read + Write` transport, such as a serial port, a TCP connection
to a serial server, or a simulator. The `serial` feature, on by default, adds `open` for
local ports. `Frame::encode` produces frames as the lung sends them, for simulators and
tests.

## Interoperability

We built this to log data and automate bench tests with our own Model 3600i Single
Lung from our own software. We documented the interface by recording the serial traffic
between PneuView 1.1.6 and the lung, and by studying how PneuView processes that data.
This repository contains no code or files from Michigan Instruments, Inc.: bring your
lung's own `.pvl` file and check code.

PneuView is a registered trademark of Michigan Instruments, Inc.

## License

Licensed under either the [MIT License](LICENSE-MIT) or the
[Apache License 2.0](LICENSE-APACHE), at your option.
