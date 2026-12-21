//! Runs one lung: a reader thread per connection, readings out on a broadcast channel.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Serialize;
use testlung::{Calibration, CheckCode, ComplianceSetting, Frame, Processor, Reading, Zero};
use tokio::sync::broadcast;

use crate::clock::FrameClock;
use crate::connection::{self, Connection};
use crate::settings::{PvlFile, Sensor, Settings, Store};

/// Re-send the start command this often while no data arrives.
const RESTART_EVERY: Duration = Duration::from_secs(1);
/// Push a status update at least this often while streaming.
const STATUS_EVERY: Duration = Duration::from_secs(1);
/// How many samples to keep for new and returning listeners: about 11 seconds.
const KEEP_SAMPLES: usize = 1100;

/// What the link is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Not connected.
    Disconnected,
    /// Opening the port or tunnel.
    Connecting,
    /// Connected, collecting frames for the zero offsets.
    Zeroing,
    /// Connected and streaming.
    Streaming,
    /// Connected, but no frames are arriving.
    Waiting,
    /// The link failed; see `error`.
    Error,
}

/// Zero offsets in raw counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ZeroCounts {
    /// Proximal pressure.
    pub proximal: i32,
    /// Lung pressure.
    pub lung: i32,
    /// High pressure.
    pub high: i32,
    /// User input.
    pub user: i32,
}

impl From<Zero> for ZeroCounts {
    fn from(z: Zero) -> Self {
        Self { proximal: z.proximal, lung: z.lung, high: z.high, user: z.user }
    }
}

/// Everything about the link and settings, for the API.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Status {
    /// Link state.
    pub state: State,
    /// Why the link failed, or why there's no data.
    pub error: Option<String>,
    /// The connection in use, or the one that will be used.
    pub connection: Option<Connection>,
    /// Whether `connection` is the only one allowed.
    pub connection_fixed: bool,
    /// Good frames since connecting.
    pub frames: u64,
    /// Bad frames and resyncs since connecting.
    pub bad_frames: u64,
    /// Good frames per second, over the last second.
    pub frame_rate_hz: f64,
    /// Zero offsets, once taken.
    pub zero: Option<ZeroCounts>,
    /// The lung's check code, as entered.
    pub check_code: Option<String>,
    /// The `.pvl` file's name.
    pub pvl: Option<String>,
    /// Compliance setting, L/cmH2O.
    pub compliance: f64,
    /// Which raw value is lung pressure.
    pub lung_sensor: Sensor,
    /// Frames averaged for the zero offsets.
    pub zero_frames: usize,
}

/// Readings in engineering units.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Units {
    /// Proximal (airway) pressure, cmH2O.
    pub proximal_cmh2o: f64,
    /// Lung pressure, cmH2O.
    pub lung_cmh2o: f64,
    /// High pressure port, psi. Never below zero.
    pub high_psi: f64,
    /// User input, volts.
    pub user_volts: f64,
}

impl From<Reading> for Units {
    fn from(r: Reading) -> Self {
        Self {
            proximal_cmh2o: r.proximal_cmh2o(),
            lung_cmh2o: r.lung_cmh2o(),
            high_psi: r.high_psi(),
            user_volts: r.user_volts(),
        }
    }
}

/// One frame.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SampleMessage {
    /// Frame number since connecting, counting from 0.
    pub seq: u64,
    /// Seconds since connecting, evenly spaced to match the lung's frame rate.
    pub t: f64,
    /// The five raw values, `v0`–`v4`.
    pub raw: [u16; 5],
    /// Filtered readings, as PneuView shows them. Needs a check code and zero offsets.
    pub reading: Option<Units>,
    /// The same before filtering.
    pub unfiltered: Option<Units>,
    /// Volume in mL from the filtered lung pressure. Needs a `.pvl` file too.
    pub volume_ml: Option<i32>,
}

/// What the WebSocket sends.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Event {
    /// The status changed.
    Status(Status),
    /// The last few seconds of samples, oldest first, replacing any sent before. Sent when
    /// a client connects, and again if it falls too far behind.
    History {
        /// Seconds since connecting, now. `null` if not connected since the server started.
        t: Option<f64>,
        /// The samples.
        samples: Vec<SampleMessage>,
    },
    /// A frame arrived.
    Sample(SampleMessage),
}

/// A request the engine refused.
#[derive(Debug)]
pub enum Refused {
    /// The input is wrong.
    Invalid(String),
    /// Not possible right now.
    Conflict(String),
    /// Saving settings failed.
    Failed(anyhow::Error),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Invalid(m) | Refused::Conflict(m) => f.write_str(m),
            Refused::Failed(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for Refused {}

/// Settings to change. Absent fields stay as they are.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPatch {
    /// A check code, or `null` to clear it.
    #[serde(default, deserialize_with = "some")]
    pub check_code: Option<Option<String>>,
    /// Compliance setting, L/cmH2O.
    pub compliance: Option<f64>,
    /// Which raw value is lung pressure.
    pub lung_sensor: Option<Sensor>,
    /// Frames averaged for the zero offsets.
    pub zero_frames: Option<usize>,
}

/// Lets a field tell "absent" (outer `None`) from `null` (`Some(None)`).
fn some<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    serde::Deserialize::deserialize(d).map(Some)
}

/// The lung engine. Cheap to clone.
#[derive(Clone)]
pub struct Engine(Arc<Inner>);

struct Inner {
    shared: Mutex<Shared>,
    events: broadcast::Sender<Event>,
    store: Store,
}

struct Shared {
    settings: Settings,
    connection_fixed: bool,
    /// Bumped on every settings change, so the reader rebuilds its processor.
    generation: u64,
    state: State,
    error: Option<String>,
    frames: u64,
    bad_frames: u64,
    frame_rate_hz: f64,
    zero: Option<Zero>,
    rezero: bool,
    /// The last `KEEP_SAMPLES` samples, oldest first.
    recent: VecDeque<SampleMessage>,
    /// When the current or last connection started: `t` = 0.
    started: Option<Instant>,
    run: Option<Run>,
}

struct Run {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Engine {
    /// An engine with settings from `store`.
    pub fn new(store: Store) -> anyhow::Result<Self> {
        let settings = store.load()?;
        let (events, _) = broadcast::channel(1024);
        Ok(Self(Arc::new(Inner {
            shared: Mutex::new(Shared {
                settings,
                connection_fixed: false,
                generation: 0,
                state: State::Disconnected,
                error: None,
                frames: 0,
                bad_frames: 0,
                frame_rate_hz: 0.0,
                zero: None,
                rezero: false,
                recent: VecDeque::new(),
                started: None,
                run: None,
            }),
            events,
            store,
        })))
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.0.shared.lock().expect("engine lock poisoned")
    }

    /// Current status.
    pub fn status(&self) -> Status {
        status_of(&self.lock())
    }

    /// The most recent frame, if streaming.
    pub fn latest(&self) -> Option<SampleMessage> {
        self.lock().recent.back().cloned()
    }

    /// The status and recent samples, then a receiver for everything after them.
    pub fn subscribe(&self) -> ([Event; 2], broadcast::Receiver<Event>) {
        // Samples are sent under this lock too, so none is missed or repeated.
        let shared = self.lock();
        let history = Event::History {
            t: shared.started.map(|t0| t0.elapsed().as_secs_f64()),
            samples: shared.recent.iter().cloned().collect(),
        };
        ([Event::Status(status_of(&shared)), history], self.0.events.subscribe())
    }

    fn publish_status(&self, shared: &Shared) {
        let _ = self.0.events.send(Event::Status(status_of(shared)));
    }

    /// Use only `connection` from now on. Doesn't connect.
    pub fn fix_connection(&self, connection: Connection) {
        let mut shared = self.lock();
        shared.settings.connection = Some(connection);
        shared.connection_fixed = true;
        self.publish_status(&shared);
    }

    /// Connect, replacing any current link. With `None`, reuse the saved connection.
    /// Blocks while the old link closes (up to about half a second).
    pub fn connect(&self, connection: Option<Connection>) -> Result<Status, Refused> {
        {
            let shared = self.lock();
            if shared.connection_fixed && connection.is_some() && connection != shared.settings.connection {
                return Err(Refused::Invalid("this server is fixed to one lung connection".into()));
            }
        }
        self.disconnect();
        let mut shared = self.lock();
        if let Some(c) = connection {
            shared.settings.connection = Some(c);
            self.save(&mut shared)?;
        }
        let Some(connection) = shared.settings.connection.clone() else {
            return Err(Refused::Invalid("no connection given and none saved".into()));
        };
        // Set before the reader starts; it waits for this lock, so its first state
        // change lands after this one.
        shared.state = State::Connecting;
        shared.error = None;
        let stop = Arc::new(AtomicBool::new(false));
        let engine = self.clone();
        let flag = stop.clone();
        let thread = thread::Builder::new()
            .name("testlung-reader".into())
            .spawn(move || engine.read(connection, &flag))
            .map_err(|e| Refused::Failed(e.into()))?;
        shared.run = Some(Run { stop, thread });
        self.publish_status(&shared);
        Ok(status_of(&shared))
    }

    /// Stop streaming and close the link. Blocks until the reader exits.
    pub fn disconnect(&self) -> Status {
        let run = self.lock().run.take();
        if let Some(run) = run {
            run.stop.store(true, Ordering::SeqCst);
            let _ = run.thread.join();
        }
        let mut shared = self.lock();
        shared.state = State::Disconnected;
        shared.error = None;
        shared.recent.clear();
        self.publish_status(&shared);
        status_of(&shared)
    }

    /// Take new zero offsets from the next frames. The lung must be vented.
    pub fn rezero(&self) -> Result<Status, Refused> {
        let mut shared = self.lock();
        if !matches!(shared.state, State::Zeroing | State::Streaming) {
            return Err(Refused::Conflict("the lung isn't streaming".into()));
        }
        shared.rezero = true;
        Ok(status_of(&shared))
    }

    /// Change settings.
    pub fn update(&self, patch: SettingsPatch) -> Result<Status, Refused> {
        let mut shared = self.lock();
        let mut next = shared.settings.clone();
        if let Some(code) = patch.check_code {
            next.check_code = match code.map(|c| c.trim().to_owned()).filter(|c| !c.is_empty()) {
                Some(c) => {
                    let parsed: CheckCode =
                        c.parse().map_err(|e: testlung::gains::ParseCheckCodeError| Refused::Invalid(e.to_string()))?;
                    Some(parsed.to_string())
                }
                None => None,
            };
        }
        if let Some(c) = patch.compliance {
            if ComplianceSetting::from_l_per_cmh2o(c).is_none() {
                return Err(Refused::Invalid(format!("{c} isn't a compliance setting from 0.01 to 0.10 L/cmH2O")));
            }
            next.compliance = c;
        }
        let sensor_changed = patch.lung_sensor.is_some_and(|s| s != next.lung_sensor);
        if let Some(s) = patch.lung_sensor {
            next.lung_sensor = s;
        }
        if let Some(n) = patch.zero_frames {
            if !(1..=1000).contains(&n) {
                return Err(Refused::Invalid("zero_frames must be from 1 to 1000".into()));
            }
            next.zero_frames = n;
        }
        shared.settings = next;
        // The zero offsets depend on which sensor is lung pressure.
        shared.rezero |= sensor_changed;
        self.save(&mut shared)?;
        Ok(status_of(&shared))
    }

    /// Set the `.pvl` calibration.
    pub fn set_pvl(&self, name: String, text: String) -> Result<Status, Refused> {
        text.parse::<Calibration>().map_err(|e| Refused::Invalid(format!("{name}: {e}")))?;
        let mut shared = self.lock();
        shared.settings.pvl = Some(PvlFile { name, text });
        self.save(&mut shared)?;
        Ok(status_of(&shared))
    }

    /// Forget the `.pvl` calibration.
    pub fn clear_pvl(&self) -> Result<Status, Refused> {
        let mut shared = self.lock();
        shared.settings.pvl = None;
        self.save(&mut shared)?;
        Ok(status_of(&shared))
    }

    fn save(&self, shared: &mut Shared) -> Result<(), Refused> {
        shared.generation += 1;
        self.publish_status(shared);
        self.0.store.save(&shared.settings).map_err(Refused::Failed)
    }

    fn set_state(&self, state: State, error: Option<String>) {
        let mut shared = self.lock();
        if shared.state != state || shared.error != error {
            shared.state = state;
            shared.error = error;
            self.publish_status(&shared);
        }
    }

    /// The reader thread.
    fn read(&self, connection: Connection, stop: &AtomicBool) {
        {
            let mut shared = self.lock();
            shared.frames = 0;
            shared.bad_frames = 0;
            shared.frame_rate_hz = 0.0;
            shared.zero = None;
            shared.rezero = false;
            shared.recent.clear();
            shared.started = None;
        }
        let mut link = match connection::open(&connection) {
            Ok(link) => link,
            Err(e) => return self.set_state(State::Error, Some(format!("{e:#}"))),
        };
        if stop.load(Ordering::SeqCst) {
            return;
        }
        if let Err(e) = link.lung.start() {
            return self.set_state(State::Error, Some(format!("sending start: {e}")));
        }
        self.set_state(State::Zeroing, None);

        let t0 = Instant::now();
        self.lock().started = Some(t0);
        let mut last_start = t0;
        let mut last_status = t0;
        let mut clock = FrameClock::new();
        let mut rate_window = (t0, 0u64);
        let mut zeroing: Vec<Frame> = Vec::new();
        let mut processor: Option<Processor> = None;
        let mut generation = u64::MAX;
        let mut result = Ok(());

        while !stop.load(Ordering::SeqCst) {
            let frame = match link.lung.next_frame() {
                Ok(Ok(frame)) => frame,
                Ok(Err(_)) => {
                    self.lock().bad_frames += 1;
                    continue;
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {
                    self.set_state(State::Waiting, Some("no data from the lung".into()));
                    if last_start.elapsed() >= RESTART_EVERY {
                        last_start = Instant::now();
                        if let Err(e) = link.lung.start() {
                            result = Err(format!("sending start: {e}"));
                            break;
                        }
                    }
                    continue;
                }
                Err(e) => {
                    result = Err(format!("reading from the lung: {e}"));
                    break;
                }
            };

            let now = Instant::now();
            let mut shared = self.lock();
            let seq = shared.frames;
            shared.frames += 1;
            if now - rate_window.0 >= Duration::from_secs(1) {
                shared.frame_rate_hz = (shared.frames - rate_window.1) as f64 / (now - rate_window.0).as_secs_f64();
                rate_window = (now, shared.frames);
            }
            if std::mem::take(&mut shared.rezero) {
                zeroing.clear();
                shared.zero = None;
                processor = None;
            }
            if shared.zero.is_none() {
                zeroing.push(frame);
                if zeroing.len() >= shared.settings.zero_frames {
                    shared.zero = Zero::from_frames(&zeroing, shared.settings.lung_sensor.into());
                    zeroing.clear();
                    generation = u64::MAX;
                }
            }
            if generation != shared.generation {
                generation = shared.generation;
                processor = build_processor(&shared.settings, shared.zero);
            }
            let sample = processor.as_mut().map(|p| p.process(frame));
            let message = SampleMessage {
                seq,
                t: clock.tick((now - t0).as_secs_f64()),
                raw: frame.raw,
                reading: sample.map(|s| s.reading.into()),
                unfiltered: sample.map(|s| s.unfiltered.into()),
                volume_ml: sample.and_then(|s| s.volume_ml),
            };
            if shared.recent.len() == KEEP_SAMPLES {
                shared.recent.pop_front();
            }
            shared.recent.push_back(message.clone());
            let state = if shared.zero.is_some() { State::Streaming } else { State::Zeroing };
            if shared.state != state || shared.error.is_some() || now - last_status >= STATUS_EVERY {
                shared.state = state;
                shared.error = None;
                last_status = now;
                self.publish_status(&shared);
            }
            let _ = self.0.events.send(Event::Sample(message));
        }

        let stopped = link.lung.stop();
        drop(link);
        match result {
            Err(e) => self.set_state(State::Error, Some(e)),
            Ok(()) => {
                if let Err(e) = stopped {
                    self.set_state(State::Error, Some(format!("sending stop: {e}")));
                }
            }
        }
    }
}

fn build_processor(settings: &Settings, zero: Option<Zero>) -> Option<Processor> {
    let zero = zero?;
    let gains = settings.check_code()?.gains;
    let mut p = Processor::new(gains, zero).with_lung_sensor(settings.lung_sensor.into());
    if let (Some(cal), Some(setting)) = (settings.calibration(), settings.compliance_setting()) {
        p = p.with_volume(cal, setting);
    }
    Some(p)
}

fn status_of(shared: &Shared) -> Status {
    let s = &shared.settings;
    Status {
        state: shared.state,
        error: shared.error.clone(),
        connection: s.connection.clone(),
        connection_fixed: shared.connection_fixed,
        frames: shared.frames,
        bad_frames: shared.bad_frames,
        frame_rate_hz: (shared.frame_rate_hz * 10.0).round() / 10.0,
        zero: shared.zero.map(Into::into),
        check_code: s.check_code.clone(),
        pvl: s.pvl.as_ref().map(|p| p.name.clone()),
        compliance: s.compliance,
        lung_sensor: s.lung_sensor,
        zero_frames: s.zero_frames,
    }
}
