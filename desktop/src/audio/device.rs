//! CoreAudio virtual devices and WASAPI render/loopback devices.

use super::{
    convert::{downmix, frame_ring, upmix, AudioSample, FrameReader, FrameWriter, RateConverter},
    Frame, MicSink, SpeakerSource, FRAME_SAMPLES, SAMPLE_RATE,
};
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    Device, Host, SampleFormat, SizedSample, Stream, SupportedStreamConfig,
    SupportedStreamConfigRange,
};
use std::{
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    thread,
};

/// Runs `job` on one process-wide audio thread that never exits.
///
/// cpal's WASAPI backend keeps a process-wide COM device enumerator in a `OnceLock`,
/// created in the (thread-local, STA) COM apartment of the first thread that touches it.
/// When that thread exits, COM is uninitialised and later calls from any other thread
/// crash with an access violation (seen on the Windows CI runner). Every cpal host,
/// device and stream call (enumerate, open, build, drop) therefore goes through here.
fn on_audio_thread<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> T {
    type Job = Box<dyn FnOnce() + Send>;
    static QUEUE: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (sender, receiver) = mpsc::channel::<Job>();
        thread::Builder::new()
            .name("pocketperiph-audio".into())
            .spawn(move || {
                for job in receiver {
                    // A panicking job must not kill the thread that owns the COM apartment.
                    let _ = catch_unwind(AssertUnwindSafe(job));
                }
            })
            .expect("spawn audio thread");
        Mutex::new(sender)
    });
    let (done, result) = mpsc::sync_channel(1);
    queue
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .send(Box::new(move || {
            let _ = done.send(job());
        }))
        .expect("audio thread is alive");
    result.recv().expect("audio thread job panicked")
}

#[cfg(windows)]
const MIC: &str = "CABLE Input (VB-Audio Virtual Cable)";
#[cfg(target_os = "macos")]
const MIC: &str = "BlackHole 2ch";
const SPEAKER: &str = "BlackHole 16ch";
const LOOPBACK: bool = cfg!(windows);

fn names(device: &Device) -> Option<Vec<String>> {
    let desc = device.description().ok()?;
    let mut names = Vec::new();
    if cfg!(windows) {
        names.extend(desc.extended().iter().cloned());
    }
    names.push(desc.name().to_owned());
    Some(names)
}

fn devices(host: &Host, output: bool) -> io::Result<Vec<Device>> {
    Ok(if output {
        host.output_devices().map_err(io::Error::other)?.collect()
    } else {
        host.input_devices().map_err(io::Error::other)?.collect()
    })
}

fn named(devices: &[Device], wanted: &str) -> Option<usize> {
    let wanted = wanted.to_lowercase();
    devices
        .iter()
        .enumerate()
        .filter_map(|(index, device)| {
            names(device)?
                .iter()
                .filter_map(|name| {
                    let name = name.to_lowercase();
                    name.starts_with(&wanted).then_some((name != wanted, index))
                })
                .min()
        })
        .min()
        .map(|(_, index)| index)
}

fn select(name: Option<&str>, mic: bool) -> io::Result<Device> {
    let host = cpal::default_host();
    if LOOPBACK && !mic && name.is_none() {
        return host.default_output_device().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no default render device for WASAPI loopback",
            )
        });
    }
    let wanted = name.unwrap_or(if mic { MIC } else { SPEAKER });
    let mut choices = devices(&host, mic || LOOPBACK)?;
    let index = named(&choices, wanted).ok_or_else(|| {
        let hint = if LOOPBACK && mic {
            "install VB-CABLE"
        } else if LOOPBACK {
            "install or connect the render device"
        } else if mic {
            "install BlackHole 2ch"
        } else {
            "install BlackHole 16ch"
        };
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("audio device '{wanted}' not found; {hint}"),
        )
    })?;
    Ok(choices.swap_remove(index))
}

fn configurations(
    default: Option<SupportedStreamConfig>,
    ranges: Vec<SupportedStreamConfigRange>,
) -> Vec<SupportedStreamConfig> {
    let nominal_48k = default
        .as_ref()
        .is_some_and(|config| config.sample_rate() == SAMPLE_RATE);
    let mut candidates = Vec::new();
    for range in ranges {
        if range.channels() == 0 || range.sample_format().is_dsd() {
            continue;
        }
        if nominal_48k && (range.min_sample_rate()..=range.max_sample_rate()).contains(&SAMPLE_RATE)
        {
            candidates.push((0, range.with_sample_rate(SAMPLE_RATE)));
        }
        for rate in [range.min_sample_rate(), range.max_sample_rate()] {
            if rate > 0 {
                candidates.push((2, range.with_sample_rate(rate)));
            }
        }
    }
    if let Some(config) = default.filter(|config| {
        config.channels() > 0 && config.sample_rate() > 0 && !config.sample_format().is_dsd()
    }) {
        candidates.push((1, config));
    }
    candidates.sort_by_key(|(priority, config)| {
        (
            *priority,
            config.sample_rate().abs_diff(SAMPLE_RATE),
            config.sample_format() != SampleFormat::F32,
            config.channels(),
        )
    });
    let mut ordered = Vec::new();
    for (_, config) in candidates {
        if !ordered.contains(&config) {
            ordered.push(config);
        }
    }
    ordered
}

pub fn list_devices() -> io::Result<()> {
    on_audio_thread(print_devices)
}

fn print_devices() -> io::Result<()> {
    let host = cpal::default_host();
    for output in [true, false] {
        println!("{} devices:", if output { "Output" } else { "Input" });
        let choices = devices(&host, output)?;
        let mic = output.then(|| named(&choices, MIC)).flatten();
        let speaker = if LOOPBACK && output {
            host.default_output_device()
                .and_then(|dev| dev.id().ok())
                .and_then(|id| {
                    choices
                        .iter()
                        .position(|dev| dev.id().ok().as_ref() == Some(&id))
                })
        } else if !LOOPBACK && !output {
            named(&choices, SPEAKER)
        } else {
            None
        };
        for (index, device) in choices.iter().enumerate() {
            let config = if output {
                device.default_output_config()
            } else {
                device.default_input_config()
            };
            println!(
                "  {}: {}{}{}",
                label(device),
                config
                    .map(|conf| format!(
                        "{} Hz, {} ch, {}",
                        conf.sample_rate(),
                        conf.channels(),
                        conf.sample_format()
                    ))
                    .unwrap_or_else(|err| format!("default config unavailable: {err}")),
                if mic == Some(index) {
                    " [virtual mic]"
                } else {
                    ""
                },
                if speaker == Some(index) {
                    " [speaker capture]"
                } else {
                    ""
                }
            );
        }
    }
    Ok(())
}

fn label(device: &Device) -> String {
    names(device)
        .and_then(|list| list.into_iter().next())
        .unwrap_or_else(|| "unknown device".into())
}

struct Running {
    name: String,
    stream: Option<Stream>,
    failed: Arc<AtomicBool>,
}
impl Running {
    fn open<Queue>(
        device: &Device,
        output: bool,
        mut build: impl FnMut(&SupportedStreamConfig, Arc<AtomicBool>) -> io::Result<(Stream, Queue)>,
    ) -> io::Result<(Self, Queue)> {
        let (default, ranges) = if output {
            (
                device.default_output_config(),
                device.supported_output_configs().map(Iterator::collect),
            )
        } else {
            (
                device.default_input_config(),
                device.supported_input_configs().map(Iterator::collect),
            )
        };
        let name = label(device);
        let mut last_error = io::Error::other("no supported PCM audio configuration");
        for config in configurations(default.ok(), ranges.unwrap_or_default()) {
            let failed = Arc::new(AtomicBool::new(false));
            match build(&config, failed.clone()) {
                Ok((stream, queue)) => {
                    stream.play().map_err(io::Error::other)?;
                    log::info!(
                        "audio device '{name}' opened at {} Hz",
                        config.sample_rate()
                    );
                    return Ok((
                        Self {
                            name,
                            stream: Some(stream),
                            failed,
                        },
                        queue,
                    ));
                }
                Err(err) => last_error = err,
            }
        }
        Err(last_error)
    }
    /// Drops the stream on the audio thread (see `on_audio_thread`).
    fn stop(&mut self) {
        if let Some(stream) = self.stream.take() {
            on_audio_thread(move || drop(stream));
        }
    }
    fn check(&self) -> io::Result<()> {
        if self.stream.is_none() || self.failed.load(Ordering::Acquire) {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                format!("device:{} stream stopped", self.name),
            ))
        } else {
            Ok(())
        }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}
fn fail(flag: &AtomicBool, error: impl std::fmt::Display) {
    if !flag.swap(true, Ordering::AcqRel) {
        log::error!("audio device stream failed: {error}");
    }
}

macro_rules! extra_formats { ($($format:ty),*) => {$(impl AudioSample for $format {
    fn from_mono(value: f32) -> Self {cpal::Sample::to_sample(value.clamp(-1., 1.-f32::EPSILON))}
    fn to_mono(self) -> f32 {cpal::Sample::to_sample(self)}
})*}; }
extra_formats!(i8, u8, cpal::I24, cpal::U24, i32, u32, i64, u64, f64);

macro_rules! build {
    ($builder:ident,$device:expr,$config:expr,$queue:expr,$flag:expr) => {{
        macro_rules! typed {
            ($sample:ty) => {
                $builder::<$sample>($device, $config, $queue, $flag)
            };
        }
        match $config.sample_format() {
            SampleFormat::F32 => typed!(f32),
            SampleFormat::I16 => typed!(i16),
            SampleFormat::U16 => typed!(u16),
            SampleFormat::F64 => typed!(f64),
            SampleFormat::I8 => typed!(i8),
            SampleFormat::U8 => typed!(u8),
            SampleFormat::I24 => typed!(cpal::I24),
            SampleFormat::U24 => typed!(cpal::U24),
            SampleFormat::I32 => typed!(i32),
            SampleFormat::U32 => typed!(u32),
            SampleFormat::I64 => typed!(i64),
            SampleFormat::U64 => typed!(u64),
            _ => Err(io::Error::other("unsupported device sample format")),
        }
    }};
}

fn render<T: SizedSample + AudioSample>(
    device: &Device,
    config: &SupportedStreamConfig,
    mut reader: FrameReader,
    flag: Arc<AtomicBool>,
) -> io::Result<Stream> {
    let channels = usize::from(config.channels());
    let mut converter = RateConverter::new(SAMPLE_RATE, config.sample_rate(), FRAME_SAMPLES)?;
    let mut pending = Vec::with_capacity(converter.output_capacity(FRAME_SAMPLES));
    let mut offset = 0;
    let errors = flag.clone();
    device
        .build_output_stream(
            &config.config(),
            move |out: &mut [T], _| {
                for channels in out.chunks_mut(channels) {
                    while offset == pending.len() {
                        let mut frame = [0.; FRAME_SAMPLES];
                        reader.playback(&mut frame);
                        match converter.process(&frame) {
                            Ok(samples) => {
                                pending.clear();
                                pending.extend_from_slice(samples);
                                offset = 0;
                            }
                            Err(err) => {
                                fail(&flag, err);
                                break;
                            }
                        }
                    }
                    if let Some(sample) = pending.get(offset) {
                        upmix(*sample, channels);
                        offset += 1;
                    } else {
                        upmix(0., channels);
                    }
                }
            },
            move |err| fail(&errors, err),
            None,
        )
        .map_err(io::Error::other)
}

fn capture<T: SizedSample + AudioSample>(
    device: &Device,
    config: &SupportedStreamConfig,
    mut writer: FrameWriter,
    flag: Arc<AtomicBool>,
) -> io::Result<Stream> {
    let channels = usize::from(config.channels());
    let block = (config.sample_rate() / 100).max(1) as usize;
    let mut converter = RateConverter::new(config.sample_rate(), SAMPLE_RATE, block)?;
    let mut input = Vec::with_capacity(block);
    let mut frame = [0.; FRAME_SAMPLES];
    let mut used = 0;
    let errors = flag.clone();
    device
        .build_input_stream(
            &config.config(),
            move |data: &[T], _| {
                for group in data.chunks_exact(channels) {
                    input.push(downmix(group));
                    if input.len() == block {
                        match converter.process(&input) {
                            Ok(samples) => {
                                for &sample in samples {
                                    frame[used] = sample;
                                    used += 1;
                                    if used == FRAME_SAMPLES {
                                        writer.push(&frame);
                                        used = 0;
                                    }
                                }
                            }
                            Err(err) => fail(&flag, err),
                        }
                        input.clear();
                    }
                }
            },
            move |err| fail(&errors, err),
            None,
        )
        .map_err(io::Error::other)
}

/// CPAL cannot detect downstream consumers: the phone mic stays enabled while this sink runs.
pub struct DeviceMicSink {
    running: Running,
    writer: FrameWriter,
}
impl DeviceMicSink {
    pub fn open(name: Option<&str>) -> io::Result<Self> {
        let name = name.map(str::to_owned);
        on_audio_thread(move || {
            let device = select(name.as_deref(), true)?;
            let (running, writer) = Running::open(&device, true, |config, failed| {
                let (writer, reader) = frame_ring();
                Ok((build!(render, &device, config, reader, failed)?, writer))
            })?;
            Ok(Self { running, writer })
        })
    }
}
impl MicSink for DeviceMicSink {
    fn name(&self) -> String {
        format!("device:{}", self.running.name)
    }
    fn write_frame(&mut self, frame: &Frame) -> io::Result<()> {
        self.running.check()?;
        self.writer.push(frame);
        Ok(())
    }
    fn close(&mut self) -> io::Result<()> {
        self.running.stop();
        Ok(())
    }
}

pub struct DeviceSpeakerSource {
    running: Running,
    reader: FrameReader,
}
impl DeviceSpeakerSource {
    pub fn open(name: Option<&str>) -> io::Result<Self> {
        let name = name.map(str::to_owned);
        on_audio_thread(move || {
            let device = select(name.as_deref(), false)?;
            let (running, reader) = Running::open(&device, LOOPBACK, |config, failed| {
                let (writer, reader) = frame_ring();
                Ok((build!(capture, &device, config, writer, failed)?, reader))
            })?;
            Ok(Self { running, reader })
        })
    }
}
impl SpeakerSource for DeviceSpeakerSource {
    fn name(&self) -> String {
        format!("device:{}", self.running.name)
    }
    fn read_frame(&mut self, frame: &mut Frame) -> io::Result<bool> {
        self.running.check()?;
        Ok(self.reader.capture(frame))
    }
    fn close(&mut self) -> io::Result<()> {
        self.running.stop();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_rate_range_uses_nominal_then_endpoints() {
        let range = SupportedStreamConfigRange::new(
            2,
            32000,
            96000,
            cpal::SupportedBufferSize::Unknown,
            SampleFormat::F32,
        );
        for (nominal, expected) in [
            (44100, vec![44100, 32000, 96000]),
            (48000, vec![48000, 32000, 96000]),
        ] {
            let configs = configurations(Some(range.with_sample_rate(nominal)), vec![range]);
            assert_eq!(
                configs
                    .iter()
                    .map(SupportedStreamConfig::sample_rate)
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[test]
    fn virtual_microphone() {
        if let Err(err) = on_audio_thread(|| select(None, true).map(drop)) {
            assert_eq!(err.kind(), io::ErrorKind::NotFound);
            eprintln!("Skipping virtual microphone: {err}");
            return;
        }
        let mut mic = DeviceMicSink::open(None).unwrap();
        assert!(mic.has_consumers());
        mic.write_frame(&[0.; FRAME_SAMPLES]).unwrap();
        mic.close().unwrap();
        assert!(mic.write_frame(&[0.; FRAME_SAMPLES]).is_err());
    }

    #[test]
    fn speaker_capture() {
        if let Err(err) = on_audio_thread(|| select(None, false).map(drop)) {
            assert_eq!(err.kind(), io::ErrorKind::NotFound);
            eprintln!("Skipping speaker capture: {err}");
            return;
        }
        let mut source = DeviceSpeakerSource::open(None).unwrap();
        let mut frame = [0.; FRAME_SAMPLES];
        source.read_frame(&mut frame).unwrap();
        source.close().unwrap();
        assert!(source.read_frame(&mut frame).is_err());
    }

    #[test]
    fn default_output_plays_silence() {
        let Some(name) = on_audio_thread(|| {
            cpal::default_host()
                .default_output_device()
                .and_then(|device| names(&device))
                .and_then(|list| list.into_iter().next())
        }) else {
            eprintln!("Skipping output smoke test: no usable default output");
            return;
        };
        let mut mic = DeviceMicSink::open(Some(&name)).unwrap();
        mic.write_frame(&[0.; FRAME_SAMPLES]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        mic.write_frame(&[0.; FRAME_SAMPLES]).unwrap();
        mic.close().unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn default_input_captures_a_frame() {
        let Some(name) = on_audio_thread(|| {
            cpal::default_host()
                .default_input_device()
                .and_then(|device| names(&device))
                .and_then(|list| list.into_iter().next())
        }) else {
            eprintln!("Skipping input smoke test: no usable default input");
            return;
        };
        let mut source = DeviceSpeakerSource::open(Some(&name)).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut frame = [0.; FRAME_SAMPLES];
        while !source.read_frame(&mut frame).unwrap() {
            assert!(
                std::time::Instant::now() < deadline,
                "no capture callback from {name}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(frame.iter().all(|sample| sample.is_finite()));
    }
}
