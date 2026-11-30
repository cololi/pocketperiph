use crate::audio::{Frame, SpeakerSource, FRAME_SAMPLES, SAMPLE_RATE};
use crate::writer::Writer;
use pocketperiph_proto::{Channel, Frame as Packet, MAX_PAYLOAD};
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(10);
pub(crate) type Source = Arc<Mutex<Device>>;

pub(crate) enum Device {
    Test(Box<dyn SpeakerSource>),
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    Live(LiveDevice),
}

#[cfg(all(target_os = "linux", feature = "pipewire"))]
use crate::audio::pipewire_sink::PipeWireSpeaker;

#[cfg(all(target_os = "linux", feature = "pipewire"))]
pub(crate) struct LiveDevice {
    source: PipeWireSpeaker,
    retry_at: Instant,
    opening: Option<thread::JoinHandle<io::Result<PipeWireSpeaker>>>,
}

#[cfg(all(target_os = "linux", feature = "pipewire"))]
impl LiveDevice {
    fn enable(&mut self) {
        self.source.clear();
        if self.source.dead() && self.opening.is_none() && Instant::now() >= self.retry_at {
            self.opening = Some(thread::spawn(|| {
                PipeWireSpeaker::new("PocketPeriph Speaker")
            }));
        }
    }
    fn recovered(&mut self) -> bool {
        if !self
            .opening
            .as_ref()
            .is_some_and(thread::JoinHandle::is_finished)
        {
            return false;
        }
        self.retry_at = Instant::now() + Duration::from_secs(1);
        match self.opening.take().unwrap().join() {
            Ok(Ok(source)) => {
                source.clear();
                self.source = source;
                true
            }
            Ok(Err(error)) => {
                log::warn!("speaker reopen failed: {error}");
                false
            }
            Err(_) => {
                log::warn!("speaker reopen worker panicked");
                false
            }
        }
    }
}

impl Device {
    fn source(&mut self) -> &mut dyn SpeakerSource {
        match self {
            Self::Test(source) => source.as_mut(),
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            Self::Live(device) => &mut device.source,
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Err(error) = self.source().close() {
            log::warn!("speaker close: {error}");
        }
    }
}

struct Tone {
    hz: f64,
    phase: f64,
}

impl SpeakerSource for Tone {
    fn name(&self) -> String {
        format!("tone:{}", self.hz)
    }
    fn read_frame(&mut self, frame: &mut Frame) -> io::Result<bool> {
        for sample in frame {
            *sample = (self.phase * std::f64::consts::TAU).sin() as f32 * 0.25118864;
            self.phase = (self.phase + self.hz / f64::from(SAMPLE_RATE)).fract();
        }
        Ok(true)
    }
}

struct Wave {
    name: String,
    pcm: Vec<i16>,
    offset: usize,
}

impl Wave {
    fn open(path: &str) -> io::Result<Self> {
        let reader = hound::WavReader::open(path).map_err(io::Error::other)?;
        let spec = reader.spec();
        if spec.sample_rate != SAMPLE_RATE
            || spec.channels != 1
            || spec.bits_per_sample != 16
            || spec.sample_format != hound::SampleFormat::Int
            || reader.duration() == 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected non-empty 48 kHz mono 16-bit PCM WAV",
            ));
        }
        let pcm = reader
            .into_samples()
            .collect::<Result<Vec<_>, _>>()
            .map_err(io::Error::other)?;
        Ok(Self {
            name: format!("wav:{path}"),
            pcm,
            offset: 0,
        })
    }
}

impl SpeakerSource for Wave {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn read_frame(&mut self, frame: &mut Frame) -> io::Result<bool> {
        for sample in frame {
            *sample = f32::from(self.pcm[self.offset]) / 32768.;
            self.offset = (self.offset + 1) % self.pcm.len();
        }
        Ok(true)
    }
}

pub(crate) fn open(spec: Option<&str>) -> io::Result<Option<Source>> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("unavailable speaker source: {spec:?}"),
        )
    };
    let mut device = match spec {
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        None | Some("pipewire") => {
            match crate::audio::pipewire_sink::PipeWireSpeaker::new("PocketPeriph Speaker") {
                Ok(source) => Device::Live(LiveDevice {
                    source,
                    retry_at: Instant::now(),
                    opening: None,
                }),
                Err(error) if spec.is_none() => {
                    log::warn!(
                        "default PipeWire speaker unavailable: {error}; falling back to none"
                    );
                    return open(Some("none"));
                }
                Err(error) => return Err(error),
            }
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        None => match crate::audio::device::DeviceSpeakerSource::open(None) {
            Ok(source) => Device::Test(Box::new(source)),
            Err(error) => {
                log::warn!("default speaker device unavailable: {error}; falling back to none");
                return open(Some("none"));
            }
        },
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        Some("device") => Device::Test(Box::new(crate::audio::device::DeviceSpeakerSource::open(
            None,
        )?)),
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        Some(spec) if spec.starts_with("device:") && spec.len() > 7 => Device::Test(Box::new(
            crate::audio::device::DeviceSpeakerSource::open(Some(&spec[7..]))?,
        )),
        #[cfg(not(any(
            all(target_os = "linux", feature = "pipewire"),
            target_os = "macos",
            target_os = "windows"
        )))]
        None => return open(Some("none")),
        Some("none") => {
            log::info!("speaker source=none");
            return Ok(None);
        }
        Some(spec) if spec.starts_with("tone:") => {
            let hz = spec[5..].parse::<f64>().map_err(|_| invalid())?;
            if !(hz > 0. && hz < f64::from(SAMPLE_RATE) / 2.) {
                return Err(invalid());
            }
            Device::Test(Box::new(Tone { hz, phase: 0. }))
        }
        Some(spec) if spec.starts_with("wav:") => Device::Test(Box::new(Wave::open(&spec[4..])?)),
        _ => return Err(invalid()),
    };
    log::info!("speaker source={}", device.source().name());
    Ok(Some(Arc::new(Mutex::new(device))))
}

pub(crate) fn encoder() -> io::Result<opus::Encoder> {
    let configure = || -> opus::Result<_> {
        let mut encoder =
            opus::Encoder::new(SAMPLE_RATE, opus::Channels::Mono, opus::Application::Audio)?;
        encoder.set_bitrate(opus::Bitrate::Bits(64000))?;
        encoder.set_complexity(5)?;
        encoder.set_inband_fec(true)?;
        encoder.set_packet_loss_perc(5)?;
        Ok(encoder)
    };
    configure().map_err(io::Error::other)
}

fn take_tick(next: &mut Instant, now: Instant) -> Option<(Instant, u64)> {
    let late = now.checked_duration_since(*next)?;
    let (tick, skipped) = if late > Duration::from_millis(200) {
        (now, (late.as_millis() / TICK.as_millis()) as u64)
    } else {
        (*next, 0)
    };
    *next = tick + TICK;
    Some((tick, skipped))
}
pub(crate) struct Sender {
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Sender {
    pub(crate) fn start(
        source: Source,
        writer: Arc<Writer>,
        epoch: Instant,
        mut encoder: opus::Encoder,
        measurement: Option<crate::measure::Tap>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let worker = thread::spawn(move || {
            let mut device = source.lock().unwrap();
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            if let Device::Live(live) = &mut *device {
                live.enable();
            }
            let mut failed = false;
            let mut encode_failed = false;
            let mut next = Instant::now();
            let mut stats = next;
            let mut seq = 0u32;
            let mut skipped = 0;
            loop {
                thread::sleep(next.saturating_duration_since(Instant::now()));
                if stopped.load(Ordering::Acquire) {
                    break;
                }
                let now = Instant::now();
                let Some((tick, missed)) = take_tick(&mut next, now) else {
                    continue;
                };
                #[cfg(all(target_os = "linux", feature = "pipewire"))]
                if let Device::Live(live) = &mut *device {
                    if live.recovered() {
                        failed = false;
                    }
                }
                if missed != 0 {
                    skipped += missed;
                    seq = seq.wrapping_add(missed as u32);
                    #[cfg(all(target_os = "linux", feature = "pipewire"))]
                    if let Device::Live(live) = &mut *device {
                        live.source.clear();
                    }
                }
                let mut pcm = [0.; FRAME_SAMPLES];
                let captured = !failed
                    && match device.source().read_frame(&mut pcm) {
                        Ok(value) => value,
                        Err(error) => {
                            failed = true;
                            log::warn!("speaker error=source: {error}");
                            false
                        }
                    };
                let read = Instant::now();
                if !captured {
                    pcm.fill(0.);
                }
                match encoder.encode_vec_float(&pcm, MAX_PAYLOAD) {
                    Ok(payload) => {
                        let bytes = Packet {
                            channel: Channel::SpeakerDown,
                            seq,
                            timestamp_us: tick.duration_since(epoch).as_micros() as u64,
                            payload,
                        }
                        .encode()
                        .expect("bounded speaker frame");
                        writer.audio(
                            tick,
                            read,
                            bytes,
                            !captured,
                            measurement.as_ref().map(|tap| tap.reference(seq, &pcm)),
                        );
                        encode_failed = false;
                    }
                    Err(error) => {
                        if !encode_failed {
                            log::warn!("speaker error=encoder: {error}");
                        }
                        encode_failed = true;
                        skipped += 1;
                    }
                }
                seq = seq.wrapping_add(1);
                if now.duration_since(stats) >= Duration::from_secs(5) {
                    let stats_now = writer.stats();
                    log::info!(
                        "speaker stats sent={} silence={} dropped={} writer_us={:?}",
                        stats_now.sent,
                        stats_now.silence,
                        stats_now.dropped + skipped,
                        stats_now.writer_us
                    );
                    stats = now;
                }
            }
        });
        Self {
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pocketperiph_proto::FrameDecoder;
    use std::{
        io::Read,
        net::{TcpListener, TcpStream},
    };

    #[test]
    fn underflow_still_sends_decodable_silence() {
        struct Empty(bool);
        impl SpeakerSource for Empty {
            fn name(&self) -> String {
                "empty".into()
            }
            fn read_frame(&mut self, _frame: &mut Frame) -> io::Result<bool> {
                if self.0 {
                    return Err(io::Error::other("source read after failure"));
                }
                self.0 = true;
                Ok(false)
            }
        }
        let source = Arc::new(Mutex::new(Device::Test(Box::new(Empty(false)))));
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut phone = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        phone
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let (socket, _) = listener.accept().unwrap();
        let writer = Arc::new(Writer::new(socket.try_clone().unwrap(), socket));
        let _sender = Sender::start(source, writer, Instant::now(), encoder().unwrap(), None);
        let mut decoder = FrameDecoder::new();
        let mut opus = opus::Decoder::new(SAMPLE_RATE, opus::Channels::Mono).unwrap();
        let mut bytes = [0; 512];
        for seq in 0..8 {
            let frame = loop {
                if let Some(frame) = decoder.next_frame().unwrap() {
                    break frame;
                }
                let read = phone.read(&mut bytes).unwrap();
                assert_ne!(read, 0);
                decoder.push(&bytes[..read]);
            };
            assert_eq!((frame.channel, frame.seq), (Channel::SpeakerDown, seq));
            let mut pcm = [1.; FRAME_SAMPLES];
            assert_eq!(
                opus.decode_float(&frame.payload, &mut pcm, false).unwrap(),
                FRAME_SAMPLES
            );
            assert!(pcm.iter().all(|sample| sample.abs() < 0.001));
        }
    }

    #[test]
    fn tick_clock_catches_up_or_skips() {
        let epoch = Instant::now();
        let mut next = epoch;
        let now = epoch + TICK * 5;
        let mut emitted = Vec::new();
        while let Some((tick, missed)) = take_tick(&mut next, now) {
            assert_eq!(missed, 0);
            emitted.push(tick);
        }
        assert_eq!(
            emitted,
            (0..=5)
                .map(|index| epoch + TICK * index)
                .collect::<Vec<_>>()
        );
        let late = next + TICK * 21;
        assert_eq!(take_tick(&mut next, late), Some((late, 21)));
        assert_eq!(take_tick(&mut next, late), None);
    }

    #[test]
    fn wav_loops_across_frame_boundaries() {
        let path = std::env::temp_dir().join(format!("pp-speaker-wave-{}.wav", std::process::id()));
        let mut file = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: SAMPLE_RATE,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for sample in [-32768i16, 0, 16384, 8192, 4096, 2048, 1024] {
            file.write_sample(sample).unwrap();
        }
        file.finalize().unwrap();
        let mut source = Wave::open(path.to_str().unwrap()).unwrap();
        std::fs::remove_file(path).unwrap();
        let mut frame = [0.; FRAME_SAMPLES];
        for tick in 0..2 {
            assert!(source.read_frame(&mut frame).unwrap());
            for (index, sample) in frame.iter().enumerate() {
                assert_eq!(
                    *sample,
                    [-1., 0., 0.5, 0.25, 0.125, 0.0625, 0.03125]
                        [(tick * FRAME_SAMPLES + index) % 7]
                );
            }
        }
    }
}
