mod signal;

use crate::{adb, audio, speaker, Server, Session};
use clap::Args;
use pocketperiph_proto::{AecModeKind, ControlMessage, Frame};
use serde_json::{json, Value};
use signal::{FRAME, RATE};
use std::{
    cell::RefCell,
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Args, Clone)]
pub struct Options {
    #[arg(long, default_value_t=8, value_parser=clap::value_parser!(u8).range(0..=15))]
    pub volume: u8,
    #[arg(long, value_delimiter = ',')]
    pub modes: Option<Vec<u8>>,
    #[arg(long, default_value_t = 5.)]
    pub floor_seconds: f64,
    #[arg(long, default_value_t = 20.)]
    pub mode_seconds: f64,
    #[arg(long, default_value_t = 5.)]
    pub convergence_seconds: f64,
    #[arg(long, default_value_t = 10.)]
    pub double_talk_seconds: f64,
    #[arg(long, default_value_t=true, num_args=0..=1, default_missing_value="true", action=clap::ArgAction::Set)]
    pub double_talk: bool,
    #[arg(long, default_value_t = 0.5)]
    pub near_end_volume: f64,
    #[arg(long)]
    pub serial: Option<String>,
    #[arg(long)]
    pub json: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Floor,
    Far(u8),
    NearFloor(u8),
    Warm(u8),
    Near(u8),
    Both(u8),
}
impl Phase {
    fn mode(self) -> u8 {
        match self {
            Self::Floor => 0,
            Self::NearFloor(mode)
            | Self::Warm(mode)
            | Self::Far(mode)
            | Self::Near(mode)
            | Self::Both(mode) => mode,
        }
    }
    fn plays(self) -> bool {
        matches!(self, Self::Far(_) | Self::Warm(_) | Self::Both(_))
    }
}
impl Options {
    fn phases(&self) -> io::Result<Vec<Phase>> {
        let modes = self.modes.clone().unwrap_or_else(|| vec![0, 3, 1, 2]);
        if modes.iter().any(|mode| *mode > 3)
            || !modes.contains(&0)
            || modes.iter().collect::<HashSet<_>>().len() != modes.len()
        {
            return Err(io::Error::other(
                "modes must include 0 and contain unique values in 0..3",
            ));
        }
        if ![
            self.floor_seconds,
            self.mode_seconds,
            self.double_talk_seconds,
        ]
        .iter()
        .all(|v| (0.4..=180.).contains(v))
            || !(0.0..self.mode_seconds - 0.35).contains(&self.convergence_seconds)
            || !(0.0..=1.).contains(&self.near_end_volume)
        {
            return Err(io::Error::other(
                "invalid duration, convergence window or near-end volume",
            ));
        }
        let mut phases = vec![Phase::Floor];
        phases.extend(modes.iter().copied().map(Phase::Far));
        if self.double_talk {
            let mode = if self.modes.is_none() {
                1
            } else {
                *modes.last().unwrap()
            };
            phases.extend([
                Phase::NearFloor(mode),
                Phase::Warm(mode),
                Phase::Near(mode),
                Phase::Both(mode),
            ]);
        }
        Ok(phases)
    }
    fn duration(&self, phase: Phase) -> Duration {
        Duration::from_secs_f64(match phase {
            Phase::Floor | Phase::NearFloor(_) => self.floor_seconds,
            Phase::Warm(_) => self.convergence_seconds,
            Phase::Far(_) => self.mode_seconds,
            _ => self.double_talk_seconds,
        })
    }
}

#[derive(Default)]
struct Track {
    decimator: signal::Decimator,
    pcm: Vec<f32>,
    powers: Vec<f64>,
    origins: Vec<f64>,
    previous: Option<u32>,
    gap: bool,
}
impl Track {
    fn push(&mut self, seq: u32, frame: &audio::Frame, time: f64) {
        self.gap |= self
            .previous
            .is_some_and(|prev| prev.wrapping_add(1) != seq);
        self.previous = Some(seq);
        self.powers.push(signal::power(frame));
        self.origins
            .push(time - self.pcm.len() as f64 / RATE as f64);
        self.decimator.extend(frame, &mut self.pcm);
    }
    fn origin(&self) -> f64 {
        let mut times = self.origins.clone();
        times.sort_unstable_by(f64::total_cmp);
        times[times.len() / 2]
    }
}
struct Record {
    phase: Phase,
    start: Instant,
    sent: Track,
    mic: Track,
    stats: Vec<(Duration, u8, i16, u16)>,
}
struct Trace {
    current: Option<Record>,
    ready_mic: bool,
    ready_speaker: bool,
    epoch: Instant,
}
#[derive(Clone)]
pub(crate) struct Tap(Arc<Mutex<Trace>>);
pub(crate) struct Reference {
    tap: Tap,
    seq: u32,
    pcm: Box<audio::Frame>,
}
impl Tap {
    pub(crate) fn reference(&self, seq: u32, pcm: &audio::Frame) -> Reference {
        Reference {
            tap: self.clone(),
            seq,
            pcm: Box::new(*pcm),
        }
    }
}
impl Reference {
    pub(crate) fn sent(&self, time: Instant) {
        let mut trace = self.tap.0.lock().unwrap();
        trace.ready_speaker = true;
        let stamp = time.duration_since(trace.epoch).as_secs_f64();
        if let Some(rec) = &mut trace.current {
            rec.sent.push(self.seq, &self.pcm, stamp);
        }
    }
}
struct Source {
    tap: Tap,
    signal: Vec<f32>,
    cursor: usize,
}
impl audio::SpeakerSource for Source {
    fn name(&self) -> String {
        "measure-aec".into()
    }
    fn read_frame(&mut self, frame: &mut audio::Frame) -> io::Result<bool> {
        let active = self
            .tap
            .0
            .lock()
            .unwrap()
            .current
            .as_ref()
            .is_some_and(|rec| rec.phase.plays());
        if !active {
            self.cursor = 0;
            return Ok(false);
        }
        for sample in frame {
            *sample = self.signal[self.cursor];
            self.cursor = (self.cursor + 1) % self.signal.len();
        }
        Ok(true)
    }
}

struct Playback {
    file: tempfile::NamedTempFile,
    child: Option<Child>,
}
impl Playback {
    fn new(opts: &Options) -> io::Result<Self> {
        let file = tempfile::Builder::new().suffix(".wav").tempfile()?;
        let mut wav = hound::WavWriter::new(
            file.as_file(),
            hound::WavSpec {
                channels: 1,
                sample_rate: audio::SAMPLE_RATE,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .map_err(io::Error::other)?;
        let pcm = signal::stimulus(0x4291, false);
        for sample in pcm
            .iter()
            .cycle()
            .take((opts.double_talk_seconds * 48000.) as usize)
        {
            wav.write_sample((f64::from(*sample) * opts.near_end_volume * 32767.) as i16)
                .map_err(io::Error::other)?;
        }
        wav.finalize().map_err(io::Error::other)?;
        Ok(Self { file, child: None })
    }
    fn command() -> io::Result<&'static str> {
        if cfg!(target_os = "macos") {
            Ok("afplay")
        } else if cfg!(target_os = "linux") {
            Ok("paplay")
        } else {
            Err(io::Error::other(
                "double talk requires afplay or paplay; use --no-double-talk",
            ))
        }
    }
    fn probe() -> io::Result<()> {
        let name = Self::command()?;
        Command::new(name).arg("--help").output().map_err(|err| {
            io::Error::other(format!(
                "near-end player {name} unavailable: {err}; use --no-double-talk"
            ))
        })?;
        Ok(())
    }
    fn start(&mut self) -> io::Result<()> {
        self.child = Some(
            Command::new(Self::command()?)
                .arg(self.file.path())
                .spawn()?,
        );
        Ok(())
    }
    fn check(&mut self) -> io::Result<()> {
        if let Some(child) = &mut self.child {
            if let Some(status) = child.try_wait()? {
                self.child = None;
                if !status.success() {
                    return Err(io::Error::other(format!("near-end player: {status}")));
                }
            }
        }
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
impl Drop for Playback {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(crate) struct Measurement {
    pub(super) tap: Tap,
    state: RefCell<State>,
}
struct State {
    opts: Options,
    phases: std::vec::IntoIter<Phase>,
    started: Option<Instant>,
    decoder: opus::Decoder,
    configured: bool,
    player: Option<Playback>,
    records: Arc<Mutex<Vec<Record>>>,
}
impl Measurement {
    /// Whether scored measurement has begun (the phone confirmed the stream configuration).
    /// A disconnect before that point is a retryable handshake hiccup, not a failed run.
    pub(super) fn in_progress(&self) -> bool {
        self.state.borrow().configured
    }
    /// Restart the "waiting for stream configuration" timer after a pre-measurement reconnect.
    pub(super) fn reset_wait(&self) {
        self.state.borrow_mut().started = None;
    }
    pub(super) fn configured(&self) {
        self.state.borrow_mut().configured = true;
    }
    pub(super) fn mic(&self, packet: &Frame) -> io::Result<()> {
        let now = Instant::now();
        let mut state = self.state.borrow_mut();
        if !state.configured {
            return Ok(());
        }
        let mut frame = [0.; audio::FRAME_SAMPLES];
        let count = state
            .decoder
            .decode_float(&packet.payload, &mut frame, false)
            .map_err(io::Error::other)?;
        if count != frame.len() {
            return Err(io::Error::other("mic packet is not 10 ms"));
        }
        let mut trace = self.tap.0.lock().unwrap();
        trace.ready_mic = true;
        let stamp = now.duration_since(trace.epoch).as_secs_f64();
        if let Some(rec) = &mut trace.current {
            rec.mic.push(packet.seq, &frame, stamp);
        }
        Ok(())
    }
    pub(super) fn stats(&self, mode: u8, erle: i16, delay: u16) {
        if let Some(rec) = &mut self.tap.0.lock().unwrap().current {
            rec.stats.push((rec.start.elapsed(), mode, erle, delay));
        }
    }
    pub(super) fn step(&self, session: &mut Session, server: &Server) -> io::Result<bool> {
        let mut state = self.state.borrow_mut();
        let mut trace = self.tap.0.lock().unwrap();
        if !(trace.ready_mic && trace.ready_speaker) {
            if state.started.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(12) {
                return Err(io::Error::other("timed out waiting for mic/speaker audio"));
            }
            return Ok(false);
        }
        if let Some(player) = &mut state.player {
            player.check()?;
        }
        if let Some(rec) = &trace.current {
            if rec.start.elapsed() < state.opts.duration(rec.phase) {
                return Ok(false);
            }
        }
        let previous_mode = trace.current.as_ref().map(|rec| rec.phase.mode());
        if let Some(rec) = trace.current.take() {
            if let Some(player) = &mut state.player {
                player.stop();
            }
            let min = (state.opts.duration(rec.phase).as_secs_f64() * 90.) as usize;
            if [&rec.mic, &rec.sent]
                .iter()
                .any(|track| track.gap || track.origins.len() < min)
            {
                return Err(io::Error::other(format!(
                    "incomplete audio in {:?}; retry measurement",
                    rec.phase
                )));
            }
            state.records.lock().unwrap().push(rec);
        }
        let Some(phase) = state.phases.next() else {
            return Ok(true);
        };
        if previous_mode != Some(phase.mode()) {
            session.send(
                server,
                ControlMessage::AecMode {
                    mode: AecModeKind::from_u8(phase.mode()),
                },
            )?;
        }
        if matches!(phase, Phase::Near(_) | Phase::Both(_)) {
            state.player.as_mut().unwrap().start()?;
        }
        log::info!("measurement phase={phase:?}");
        trace.current = Some(Record {
            phase,
            start: Instant::now(),
            sent: Track::default(),
            mic: Track::default(),
            stats: Vec::new(),
        });
        Ok(false)
    }
}

impl Server {
    pub fn measure(mut self, opts: &Options, stop: Arc<AtomicBool>) -> io::Result<Value> {
        let phases = opts.phases()?;
        let records = Arc::new(Mutex::new(Vec::new()));
        let tap = Tap(Arc::new(Mutex::new(Trace {
            current: None,
            ready_mic: false,
            ready_speaker: false,
            epoch: Instant::now(),
        })));
        self.speaker = Some(Arc::new(Mutex::new(speaker::Device::Test(Box::new(
            Source {
                tap: tap.clone(),
                signal: signal::stimulus(0x8953, true),
                cursor: 0,
            },
        )))));
        self.measurement = Some(Measurement {
            tap,
            state: RefCell::new(State {
                opts: opts.clone(),
                phases: phases.into_iter(),
                started: None,
                decoder: opus::Decoder::new(audio::SAMPLE_RATE, opus::Channels::Mono)
                    .map_err(io::Error::other)?,
                configured: false,
                player: if opts.double_talk {
                    Some(Playback::new(opts)?)
                } else {
                    None
                },
                records: records.clone(),
            }),
        });
        let result = self.run(stop.clone());
        let result = if stop.load(Ordering::Relaxed) {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "measurement interrupted",
            ))
        } else {
            result
        };
        let records = records.lock().unwrap();
        if let Err(error) = result {
            if !opts.double_talk
                || !opts
                    .phases()?
                    .iter()
                    .filter(|p| matches!(p, Phase::Far(_)))
                    .all(|p| records.iter().any(|r| r.phase == *p))
            {
                return Err(error);
            }
            let mut partial = report(opts, &records)?;
            partial["double_talk"] = json!({"error":error.to_string()});
            partial["criterion_3_pass"] = Value::Null;
            partial["mode_1_double_talk_pass"] = Value::Null;
            return Ok(partial);
        }
        report(opts, &records)
    }
}

fn report(opts: &Options, records: &[Record]) -> io::Result<Value> {
    let get = |phase| {
        records
            .iter()
            .find(|rec| rec.phase == phase)
            .ok_or_else(|| io::Error::other(format!("missing phase {phase:?}")))
    };
    let floor = &get(Phase::Floor)?.mic.powers[20..];
    let floor = signal::db(floor.iter().sum::<f64>() / floor.len() as f64);
    let off = get(Phase::Far(0))?;
    let trim = (opts.convergence_seconds * RATE as f64) as usize;
    let segment = |track: &Track| track.pcm.get(trim..).unwrap_or_default().len();
    let span = segment(&off.mic).min(segment(&off.sent));
    let limit = (RATE.min(span / 3)) as isize;
    let width = span.min(limit as usize + RATE);
    let mut windows = vec![0, (span - width) / 2, span - width];
    windows.dedup();
    let mut peaks: Vec<_> = windows
        .into_iter()
        .filter_map(|offset| {
            let window = trim.checked_add(offset)?..trim.checked_add(offset + width)?;
            signal::correlation(
                off.sent.pcm.get(window.clone())?,
                off.mic.pcm.get(window)?,
                -(FRAME as isize * 2),
                limit,
            )
        })
        .inspect(|(lag, quality)| {
            log::info!(
                "mode-0 correlation window: delay {:.1} ms, peak {quality:.3}",
                *lag as f64 * 1000. / RATE as f64
            )
        })
        .filter(|(_, quality)| *quality >= 0.25)
        .collect();
    peaks.sort_unstable_by_key(|&(lag, _)| lag);
    let &(lag, quality) = peaks
        .get(peaks.len() / 2)
        .ok_or_else(|| io::Error::other("no mode-0 correlation reference"))?;
    let latency = lag as f64 / RATE as f64 + off.mic.origin() - off.sent.origin();
    if quality < 0.25 || latency < 0. {
        return Err(io::Error::other(format!(
            "unreliable mode-0 acoustic reference (peak {quality:.3}, delay {:.1} ms)",
            latency * 1000.
        )));
    }
    let frame_delay =
        |rec: &Record| ((latency + rec.sent.origin() - rec.mic.origin()) * 100.).round() as isize;
    let level = |rec: &Record| {
        signal::gated(
            rec.sent.powers.get(trim.div_ceil(FRAME)..)?,
            rec.mic.powers.get(trim.div_ceil(FRAME)..)?,
            frame_delay(rec),
        )
    };
    let baseline = level(off).ok_or_else(|| io::Error::other("no active baseline frames"))?;
    let mut modes = Vec::new();
    let mut echo_pass = false;
    for rec in records {
        let Phase::Far(mode) = rec.phase else {
            continue;
        };
        let observed: Vec<_> = rec
            .stats
            .iter()
            .filter(|(when, ..)| when.as_secs_f64() >= opts.convergence_seconds)
            .collect();
        let available = observed.last().map(|(_, actual, ..)| *actual == mode);
        let stats: Vec<_> = observed
            .into_iter()
            .filter(|(_, actual, ..)| *actual == mode)
            .collect();
        let avg = |values: Vec<f64>| {
            (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
        };
        let echo = level(rec).ok_or_else(|| io::Error::other("no active far-end samples"))?;
        let (erle, limited) = signal::erle(baseline, echo, floor);
        echo_pass |= mode == 1 && available == Some(true) && erle >= 25.;
        let display = match available {
            Some(false) => "unavailable (phone reports a different mode)".into(),
            _ if limited => format!(">= {erle:.1} dB (noise-floor limited)"),
            _ => format!("{erle:.1} dB"),
        };
        modes.push(json!({
            "mode":mode, "available":available, "echo_dbfs":echo,
            "erle_db":(!limited && available!=Some(false)).then_some(erle),
            "erle_lower_bound_db":(limited && available!=Some(false)).then_some(erle), "erle_display":display,
            "phone_erle_db":avg(stats.iter().filter(|row|row.2!=i16::MIN).map(|row|f64::from(row.2)/100.).collect()),
            "phone_delay_ms":avg(stats.iter().map(|row|f64::from(row.3)).collect())
        }));
    }
    let mut double = Value::Null;
    let mut near_pass = false;
    if let Some(both) = records
        .iter()
        .find(|rec| matches!(rec.phase, Phase::Both(_)))
    {
        let mode = both.phase.mode();
        let near = get(Phase::Near(mode))?;
        let skip = ((opts.convergence_seconds + latency) * RATE as f64).ceil() as usize;
        let near_pcm = near.mic.pcm.get(skip..).unwrap_or_default();
        let mixed = both.mic.pcm.get(skip..).unwrap_or_default();
        let mode_floor = signal::power(&get(Phase::NearFloor(mode))?.mic.pcm[RATE / 5..]);
        let snr =
            signal::db((signal::power(near_pcm) - mode_floor).max(0.)) - signal::db(mode_floor);
        let range = (RATE.min(near_pcm.len().min(mixed.len()) / 4)) as isize;
        let measurement =
            signal::correlation(near_pcm, mixed, -range, range).and_then(|(lag, peak)| {
                let far_shift = frame_delay(both);
                signal::projection(near_pcm, mixed, lag, mode_floor, |start| {
                    let absolute = start + skip;
                    let frames = (absolute % FRAME + RATE / 10).div_ceil(FRAME);
                    (absolute / FRAME)
                        .checked_add_signed(-far_shift)
                        .and_then(|first| both.sent.powers.get(first..first + frames))
                        .is_some_and(|frames| frames.iter().all(|power| *power > 1e-6))
                })
                .map(|(attenuation, residual, scored_snr)| {
                    (peak, attenuation, residual, scored_snr)
                })
            });
        let confirmed = |rec: &Record| rec.stats.last().is_some_and(|row| row.1 == mode);
        if near_pcm.is_empty() || mixed.is_empty() {
            double = json!({"mode":mode,"error":"no audio after convergence and latency"});
        } else if snr < 15. || measurement.is_some_and(|row| row.3 < 15.) {
            double = json!({"mode":mode,"status":"near SNR too low","near_snr_db":measurement.map_or(snr, |row| row.3.min(snr))});
        } else if let Some((peak, attenuation, residual, scored_snr)) = measurement {
            near_pass =
                mode == 1 && confirmed(near) && confirmed(both) && peak >= 0.25 && attenuation < 6.;
            double = json!({"mode":mode,"alignment_peak":peak,"near_snr_db":scored_snr,"near_attenuation_db":attenuation,"residual_echo_upper_bound_dbfs":residual});
        } else {
            double = json!({"mode":mode,"error":"no aligned active double-talk blocks"});
        }
    }
    let evaluable = double["status"] != "near SNR too low" && double["error"].is_null();
    Ok(
        json!({"noise_floor_dbfs":floor,"loop_latency_ms":latency*1000.,"correlation_peak":quality,"modes":modes,"double_talk":double,"mode_1_erle_pass":echo_pass,"mode_1_double_talk_pass":evaluable.then_some(near_pass),"criterion_3_pass":evaluable.then_some(echo_pass && near_pass)}),
    )
}

struct Volume<'a> {
    adb: &'a Path,
    serial: String,
    armed: bool,
}
impl Volume<'_> {
    fn command(&self) -> Command {
        let mut command = Command::new(self.adb);
        command.args(["-s", &self.serial]);
        command
    }
    fn broadcast(&self, action: &str, level: Option<u8>) -> io::Result<()> {
        let mut command = self.command();
        command.args([
            "shell",
            "am",
            "broadcast",
            "-a",
            &format!("dev.pocketperiph.action.{action}_MEDIA_VOLUME"),
            "-n",
            "dev.pocketperiph/.TestHookReceiver",
        ]);
        if let Some(level) = level {
            command.args(["--ei", "level", &level.to_string()]);
        }
        let out = adb::output(&mut command)?;
        if out
            .lines()
            .any(|line| line.trim() == "Broadcast completed: result=-1")
        {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "volume hook not acknowledged: {out}"
            )))
        }
    }
    fn restore(&mut self) -> io::Result<()> {
        self.broadcast("RESTORE", None)?;
        self.armed = false;
        Ok(())
    }
}
impl Drop for Volume<'_> {
    fn drop(&mut self) {
        if self.armed {
            if let Err(error) = self.restore() {
                log::error!("restore phone volume: {error}");
            }
        }
    }
}
pub fn command(
    opts: Options,
    adb: &Path,
    name: String,
    port: u16,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    opts.phases()?;
    if opts.double_talk {
        Playback::probe()?;
    }
    let serial = loop {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let output = adb::output(Command::new(adb).arg("devices"))?;
        let devices = adb::devices(&output);
        if let Some(serial) = &opts.serial {
            if devices.contains(serial.as_str()) {
                break serial.clone();
            }
        } else if devices.len() == 1 {
            break devices.into_iter().next().unwrap().to_owned();
        } else if devices.len() > 1 {
            return Err(io::Error::other("multiple adb devices; specify --serial"));
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    let mut guard = Volume {
        adb,
        serial,
        armed: false,
    };
    let server = Server::bind(port, name, None, None)?;
    adb::output(guard.command().args([
        "reverse",
        "tcp:47800",
        &format!("tcp:{}", server.port()?),
    ]))?;
    // Raise the test volume before the phone connects: the broadcast blocks this thread for
    // ~0.5 s, and a phone whose HELLO goes unanswered that long gives up the handshake.
    guard.armed = true;
    guard.broadcast("SET", Some(opts.volume))?;
    adb::output(guard.command().args([
        "shell",
        "am",
        "start-foreground-service",
        "-n",
        "dev.pocketperiph/.ConnectionService",
    ]))?;
    let result = (|| {
        let report = server.measure(&opts, stop)?;
        let text = serde_json::to_string_pretty(&report)?;
        println!("{text}");
        eprintln!(
            "Criterion 3: {}",
            if report["double_talk"]["status"] == "near SNR too low" {
                "NOT EVALUATED (near SNR too low)"
            } else if report["criterion_3_pass"] == true {
                "PASS"
            } else {
                "NOT PASSED"
            }
        );
        if let Some(path) = opts.json {
            fs::write(path, format!("{text}\n"))?;
        }
        if let Some(error) = report["double_talk"]["error"].as_str() {
            return Err(io::Error::other(error.to_owned()));
        }
        Ok(())
    })();
    if let Err(error) = &result {
        eprintln!("measurement: {error}");
    }
    match (result, guard.restore()) {
        (Err(error), Err(restore)) => Err(io::Error::other(format!(
            "measurement: {error}; restore phone volume: {restore}"
        ))),
        (_, Err(restore)) => Err(io::Error::other(format!("restore phone volume: {restore}"))),
        (result, Ok(())) => result,
    }
}
