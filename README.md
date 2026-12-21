# testlung

An unofficial Rust library, command-line tool, desktop app, and web app for Michigan
Instruments, Inc. test lungs that use the PneuView serial interface. It reads the lung's data stream and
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

## Desktop app

The app shows live pressures and volume, saves your connection, check code, `.pvl` file,
and compliance setting between runs, and serves the [local API](#api) while it's open.
Connect to the lung through:

- **Serial port**: a USB-serial adapter on this computer.
- **RFC 2217**: a serial-over-network (RFC 2217) server such as `ser2net` on another
  machine, as `host:port`.
- **SSH**: an RFC 2217 server listening only on another machine's loopback. Give
  `user@host` and the server's port there (2217 by default). The app runs `ssh -L` for
  you with your SSH keys (no password prompts).

All channels zero when the app connects, so vent the lung to atmosphere first. The app
never connects on its own.

Build it with [Bun](https://bun.sh), Rust, and the
[Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform:

```sh
cargo install tauri-cli
cd app && bun install && cd ../crates/testlung-app
cargo tauri build
```

## Web app

`testlung serve` can serve the same app to browsers and phones on your network, for
example from a Raspberry Pi wired to the lung. Build the pages with [Bun](https://bun.sh)
and start the server:

```sh
cd app && bun install && bun run build && cd ..
testlung serve --listen 0.0.0.0 --host bench-pi.local --web app/dist \
  --settings settings.json --port /dev/ttyUSB0 --fixed
```

Then open `http://bench-pi.local:7217`.

- `--fixed` limits the server to the lung you name, so nobody can use it to reach other
  ports or machines. It's required when `--listen` isn't loopback. The server waits for
  someone to click Connect, because connecting zeros all channels.
- `--host` allows a name people use for the server; other names are refused. `localhost`
  and IP addresses always work.
- There's no sign-in or encryption: anyone who can reach the server can see the readings,
  zero the channels, and change the settings, which everyone shares. Keep it on a network
  you trust, never the open internet.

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
  `/dev/cu.usbserial-…` on macOS. For a lung on another machine, use
  `--rfc2217 host:2217` or `--ssh user@host` instead (see [Desktop app](#desktop-app);
  add `--remote-port` if the server isn't on 2217).
- `--compliance` is the lung's compliance setting in L/cmH2O (0.01–0.10), as on its
  compliance scale. It picks the `.pvl` row.
- `--check-code` takes the serial number and four numbers, or just the four numbers.
  Leave it out to log raw counts only.
- Columns: time in seconds, the five raw values `v0`–`v4`, proximal and lung pressure
  (cmH2O), high pressure (psi), user input (V), and volume (mL).
- Bad frames are reported on stderr and skipped. Stop with Ctrl+C, or add `--seconds 60`.

`testlung serve` runs the [API](#api) without the desktop app. Add
`--settings settings.json` to keep settings between runs, `--port`, `--rfc2217`, or
`--ssh` (or `--saved`) to connect at start, and `--listen-port` to use a port other than
7217.

To check a `.pvl` file, print volume at a few pressures:

```sh
testlung volume SL01234.pvl --compliance 0.10 --pressure 10 20
```

## API

The app and `testlung serve` listen on `http://127.0.0.1:7217`, on this computer only
(see [Web app](#web-app) to serve a network).
`GET /api` lists the endpoints. For example:

```sh
curl -X PATCH http://127.0.0.1:7217/api/settings -H 'content-type: application/json' \
  -d '{"check_code": "SL01234 40000 40000 28000 2500", "compliance": 0.10}'
curl -X PUT "http://127.0.0.1:7217/api/pvl?name=SL01234.pvl" --data-binary @SL01234.pvl
curl -X POST http://127.0.0.1:7217/api/connect -H 'content-type: application/json' \
  -d '{"kind": "serial", "port": "COM3"}'
# Once connected and zeroed:
curl http://127.0.0.1:7217/api/latest
```

`GET /api/stream` is a WebSocket. It starts with a `status` message and a `history`
message holding the current time `t` and the last 11 seconds of `samples`, oldest first.
After that, it sends a `sample` message for every frame (100 per second): `t`, raw values,
filtered and unfiltered readings, and volume. Times are in seconds since the lung
connected.

A client that falls too far behind gets fresh `status` and `history` messages; the new
`history` replaces the samples it has. A `status` message also comes on every change, and
every second while streaming.

The API only accepts requests addressed to `localhost`, an IP address, or a `--host` name.
Browser requests must also come from its own pages or an allowed origin
(`testlung serve --origin http://localhost:8080`). Scripts and `curl` need no origin.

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

`Lung::new` works over any `Read + Write` transport, such as a serial port, a raw TCP
stream, or a simulator. Two features, both on by default, add transports: `serial` adds
`open` for local ports (with the `serialport` crate), and `rfc2217` adds
`rfc2217::connect` for RFC 2217 servers such as `ser2net` (no extra dependencies). Turn
off default features if you don't need local serial ports. `Frame::encode` produces frames as the lung sends them, for simulators and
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
