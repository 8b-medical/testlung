//! `testlung`: stream a test lung to CSV, serve its API, or check a `.pvl` file.

use std::io::{self, Write};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use testlung::{Calibration, CheckCode, ComplianceSetting, LungSensor, Processor, Zero};
use testlung_server::connection::{self, RFC2217_PORT};
use testlung_server::{Access, Connection, DEFAULT_PORT, Engine, Store};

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
        #[command(flatten)]
        link: LinkArgs,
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
    /// Serve the HTTP and WebSocket API, and the web app with --web, until Ctrl+C.
    ///
    /// GET /api lists the endpoints. Settings (connection, check code, .pvl file, and
    /// compliance) are set through the API and saved to --settings. Only this computer
    /// can reach the server unless you change --listen, which needs --fixed. There's no
    /// sign-in: anyone who can reach the server can use it.
    ///
    /// With --port, --rfc2217, --ssh, or --saved, the server connects at start, unless
    /// --fixed is set.
    Serve {
        /// Address to listen on: 0.0.0.0 for every IPv4 network this machine is on.
        #[arg(long, default_value = "127.0.0.1")]
        listen: IpAddr,
        /// Port to listen on.
        #[arg(long, default_value_t = DEFAULT_PORT)]
        listen_port: u16,
        /// Save settings to this JSON file (and load them at start). Without it, settings
        /// last until the server stops.
        #[arg(long)]
        settings: Option<PathBuf>,
        /// A browser origin allowed to call the API, such as http://localhost:8080. Repeat
        /// for more. Requests without an Origin header (scripts, curl) are always allowed.
        #[arg(long = "origin")]
        origins: Vec<String>,
        /// A host name people use for this machine, such as bench-pi.local. Repeat for
        /// more. localhost and IP addresses always work.
        #[arg(long = "host")]
        hosts: Vec<String>,
        /// Serve the web app from this folder (app/dist once built).
        #[arg(long)]
        web: Option<PathBuf>,
        /// Allow only the lung connection given here, and wait for someone to click
        /// Connect instead of connecting at start. Required when --listen isn't loopback.
        #[arg(long, requires = "OptionalLinkArgs", conflicts_with = "saved")]
        fixed: bool,
        #[command(flatten)]
        link: OptionalLinkArgs,
        /// Connect at start using the connection in --settings.
        #[arg(long, conflicts_with_all = ["port", "rfc2217", "ssh"])]
        saved: bool,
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

/// Where the lung is. One of these is required.
#[derive(Args)]
#[group(required = true, multiple = false)]
struct LinkArgs {
    /// Serial port, such as COM3 or /dev/ttyUSB0.
    #[arg(long)]
    port: Option<String>,
    /// RFC 2217 serial server (such as ser2net), host:port.
    #[arg(long)]
    rfc2217: Option<String>,
    /// RFC 2217 server on another machine's loopback, through `ssh -L` (user@host).
    #[arg(long)]
    ssh: Option<String>,
    /// The RFC 2217 server's port on the --ssh machine.
    #[arg(long, default_value_t = RFC2217_PORT, requires = "ssh")]
    remote_port: u16,
}

/// Where the lung is, if anywhere yet.
#[derive(Args)]
#[group(required = false, multiple = false)]
struct OptionalLinkArgs {
    /// Serial port, such as COM3 or /dev/ttyUSB0.
    #[arg(long)]
    port: Option<String>,
    /// RFC 2217 serial server (such as ser2net), host:port.
    #[arg(long)]
    rfc2217: Option<String>,
    /// RFC 2217 server on another machine's loopback, through `ssh -L` (user@host).
    #[arg(long)]
    ssh: Option<String>,
    /// The RFC 2217 server's port on the --ssh machine.
    #[arg(long, default_value_t = RFC2217_PORT, requires = "ssh")]
    remote_port: u16,
}

fn connection(
    port: Option<String>,
    rfc2217: Option<String>,
    ssh: Option<String>,
    remote_port: u16,
) -> Option<Connection> {
    match (port, rfc2217, ssh) {
        (Some(port), _, _) => Some(Connection::Serial { port }),
        (_, Some(address), _) => Some(Connection::Rfc2217 { address }),
        (_, _, Some(destination)) => Some(Connection::Ssh { destination, remote_port }),
        _ => None,
    }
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
        Command::Stream { link, check_code, pvl, compliance, lung_sensor, zero_frames, seconds } => {
            let LinkArgs { port, rfc2217, ssh, remote_port } = link;
            let link = connection(port, rfc2217, ssh, remote_port).expect("clap requires one");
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
            stream(&link, check_code, volume, lung_sensor, zero_frames, seconds)
        }
        Command::Serve { listen, listen_port, settings, origins, hosts, web, fixed, link, saved } => {
            let OptionalLinkArgs { port, rfc2217, ssh, remote_port } = link;
            let link = connection(port, rfc2217, ssh, remote_port);
            let engine = Engine::new(settings.map_or_else(Store::memory, Store::file))?;
            let start = match link {
                Some(link) if fixed => {
                    engine.fix_connection(link);
                    None
                }
                Some(link) => Some(Some(link)),
                None => saved.then_some(None),
            };
            serve((listen, listen_port), engine, &Access { hosts, origins, web }, start)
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

/// Serve until told to stop. `start` is what to connect to first, if anything:
/// `Some(None)` is the saved connection.
#[tokio::main]
async fn serve(
    listen: (IpAddr, u16),
    engine: Engine,
    access: &Access,
    start: Option<Option<Connection>>,
) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("listening on {}:{}", listen.0, listen.1))?;
    let shutdown = stop_signal()?;
    if let Some(link) = start {
        let e = engine.clone();
        tokio::task::spawn_blocking(move || e.connect(link)).await?.context("connecting")?;
    }
    let path = if access.web.is_some() { "/" } else { "/api" };
    eprintln!("testlung on http://{}{path} (Ctrl+C to stop)", listener.local_addr()?);
    let served = testlung_server::serve(listener, engine.clone(), access, shutdown).await;
    // Send the lung its stop command.
    tokio::task::spawn_blocking(move || engine.disconnect()).await?;
    served
}

/// Resolves on Ctrl+C or SIGTERM (how systemd stops a service).
#[cfg(unix)]
fn stop_signal() -> Result<impl Future<Output = ()> + Send + 'static> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

/// Resolves on Ctrl+C.
#[cfg(windows)]
fn stop_signal() -> Result<impl Future<Output = ()> + Send + 'static> {
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    Ok(async move {
        interrupt.recv().await;
    })
}

fn stream(
    link: &Connection,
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

    let mut link = connection::open(link)?;
    let lung = &mut link.lung;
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
