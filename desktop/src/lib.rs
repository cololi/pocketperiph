mod adb;
pub mod audio;
pub mod latency;
pub mod measure;
mod mic;
mod speaker;
#[path = "audio/wav.rs"]
mod wav;
pub mod wifi;
mod writer;

use pocketperiph_proto::{
    ByeReason, Channel, ControlMessage, Frame, FrameDecoder, HelloStatus, Role, MAX_NAME_LEN,
    PROTOCOL_VERSION,
};
use std::{
    io::{self, Read},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_millis(25);
const PING_PERIOD: Duration = Duration::from_secs(1);
const SPEAKER_PROBE_BIT: u64 = 1 << 63;
const IDLE: Duration = Duration::from_secs(5);

pub struct Server {
    wifi: Option<wifi::Wifi>,
    listener: TcpListener,
    start: Instant,
    name: String,
    adb: Option<PathBuf>,
    exit_after_pongs: Option<u64>,
    mic: Option<mic::Mic>,
    speaker: Option<speaker::Source>,
    measurement: Option<measure::Measurement>,
    latency: Option<latency::Probe>,
}

impl Server {
    pub fn bind(
        port: u16,
        mut name: String,
        adb: Option<PathBuf>,
        exit_after_pongs: Option<u64>,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        listener.set_nonblocking(true)?;
        name.truncate(name.floor_char_boundary(MAX_NAME_LEN));
        Ok(Self {
            wifi: None,
            listener,
            start: Instant::now(),
            name,
            adb,
            exit_after_pongs,
            mic: None,
            speaker: None,
            measurement: None,
            latency: None,
        })
    }

    pub fn port(&self) -> io::Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }

    pub fn with_speaker_source(mut self, spec: Option<&str>) -> io::Result<Self> {
        self.speaker = speaker::open(spec)?;
        Ok(self)
    }

    pub fn with_wifi(mut self, wifi: Option<wifi::Wifi>) -> Self {
        self.wifi = wifi;
        self
    }

    pub fn with_mic_sink(mut self, spec: &str, seconds: Option<u64>) -> io::Result<Self> {
        self.set_mic_sink(spec, seconds)?;
        Ok(self)
    }

    /// The platform's virtual microphone: PipeWire on Linux, BlackHole 2ch on macOS,
    /// VB-CABLE on Windows. Falls back to no sink (with a warning) when it is missing.
    pub fn with_default_mic_sink(mut self, seconds: Option<u64>) -> io::Result<Self> {
        let default = if cfg!(all(target_os = "linux", feature = "pipewire")) {
            Some("pipewire")
        } else if cfg!(any(target_os = "macos", target_os = "windows")) {
            Some("device")
        } else {
            None
        };
        if let Some(spec) = default {
            match self.set_mic_sink(spec, seconds) {
                Ok(()) => return Ok(self),
                Err(error) => log::warn!(
                    "default virtual microphone unavailable: {error}; falling back to none"
                ),
            }
            return self.with_mic_sink("none", None);
        }
        self.with_mic_sink("none", seconds)
    }

    fn set_mic_sink(&mut self, spec: &str, seconds: Option<u64>) -> io::Result<()> {
        let sink: Box<dyn audio::MicSink> = match spec {
            "none" if seconds.is_none() => {
                log::info!("mic sink=none");
                return Ok(());
            }
            "none" => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "mic duration requires a sink",
                ))
            }
            #[cfg(all(target_os = "linux", feature = "pipewire"))]
            "pipewire" => Box::new(audio::pipewire::PipeWireSource::new(
                "PocketPeriph Microphone",
            )?),
            path if path.starts_with("wav:") && path.len() > 4 => {
                Box::new(wav::Wav::new(path[4..].as_ref())?)
            }
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            "device" => Box::new(audio::device::DeviceMicSink::open(None)?),
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            name if name.starts_with("device:") && name.len() > 7 => {
                Box::new(audio::device::DeviceMicSink::open(Some(&name[7..]))?)
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unavailable mic sink: {spec}"),
                ))
            }
        };
        log::info!("mic sink={}", sink.name());
        self.mic = Some(mic::Mic::new(sink, seconds));
        Ok(())
    }

    pub fn run(mut self, shutdown: Arc<AtomicBool>) -> io::Result<u64> {
        let port = self.port()?;
        log::info!("listening on 127.0.0.1:{port}");
        let (stop_adb, receiver) = mpsc::channel();
        let connected = Arc::new(AtomicBool::new(false));
        let watcher = self.adb.take().map(|path| {
            let connected = connected.clone();
            thread::spawn(move || adb::watch(path, port, receiver, connected))
        });
        let mut active: Option<Session> = None;
        let mut usb_probe: Option<Session> = None;
        let result = thread::scope(|drains| loop {
            connected.store(active.is_some(), Ordering::Release);
            if let Some(measurement) = &self.measurement {
                measurement.poll_volume()?;
            }
            if self.latency.is_some() && self.start.elapsed() > Duration::from_secs(45) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "latency measurement timed out waiting for phone",
                ));
            }
            if self.measurement.is_some()
                && active.as_ref().is_none_or(|s| s.name.is_none())
                && self.start.elapsed() > Duration::from_secs(45)
            {
                return Err(io::Error::new(io::ErrorKind::TimedOut,"no phone handshake; check foreground service, USB reverse, and microphone permission"));
            }
            let mut mic_goal = false;
            if self.mic.as_ref().is_some_and(mic::Mic::finished) {
                if let Some(mic) = self.mic.take() {
                    mic.close()?;
                    mic_goal = true;
                }
            }
            if shutdown.load(Ordering::Relaxed) || mic_goal {
                if let Some(mut session) = active.take() {
                    let pongs = session.pongs;
                    session.bye(&self, ByeReason::Shutdown);
                    session.close(drains);
                    log::info!("phone disconnected reason=shutdown");
                    return Ok(pongs);
                }
                return Ok(0);
            }
            if let Some(mut session) = active.take() {
                match session.step(&self) {
                    Ok(Progress::Goal) => {
                        let pongs = session.pongs;
                        if let Some(probe) = &self.latency {
                            probe.finish(&self, &session);
                        }
                        session.bye(&self, ByeReason::Shutdown);
                        session.close(drains);
                        log::info!("phone disconnected reason=pong limit");
                        return Ok(pongs);
                    }
                    Ok(Progress::Open) => active = Some(session),
                    Ok(Progress::Closed(reason)) => {
                        if self.measurement.as_ref().is_some_and(|m| m.in_progress()) {
                            session.close(drains);
                            return Err(io::Error::other(format!(
                                "measurement disconnected: {reason}"
                            )));
                        }
                        if let Some(measurement) = &self.measurement {
                            measurement.reset_wait();
                        }
                        if let Some(mic) = &self.mic {
                            mic.configure(false);
                        }
                        log::info!("phone disconnected reason={reason}");
                        session.close(drains);
                    }
                    Err(error) => {
                        if self.measurement.as_ref().is_some_and(|m| m.in_progress()) {
                            session.bye(&self, ByeReason::Shutdown);
                            session.close(drains);
                            return Err(error);
                        }
                        if let Some(measurement) = &self.measurement {
                            measurement.reset_wait();
                        }
                        if let Some(mic) = &self.mic {
                            mic.configure(false);
                        }
                        log::info!("phone disconnected reason={error}");
                        if error.kind() == io::ErrorKind::InvalidData {
                            session.bye(&self, ByeReason::ProtocolError);
                        }
                        session.close(drains);
                    }
                }
            }
            if let Some(mut probe) = usb_probe.take() {
                match active.as_ref() {
                    None => active = Some(probe),
                    Some(old) => match probe.usb_name() {
                        Ok(Some(name))
                            if old.peer.is_some() && old.name.as_ref() == Some(&name) =>
                        {
                            if let Some(mut old) = active.take() {
                                old.bye(&self, ByeReason::Shutdown);
                                old.close(drains);
                            }
                            if let Some(mic) = &self.mic {
                                mic.configure(false);
                            }
                            active = Some(probe);
                        }
                        Ok(None) if probe.last_frame.elapsed() < IDLE => usb_probe = Some(probe),
                        _ => {
                            let _ = probe.ack(&self, HelloStatus::Busy);
                            probe.close(drains);
                        }
                    },
                }
            }
            if let Some((socket, peer)) = self
                .wifi
                .as_ref()
                .and_then(|wifi| wifi.incoming.try_recv().ok())
            {
                if let Ok(mut session) = Session::new(Socket::Wifi(Box::new(socket)), Some(peer)) {
                    if active.is_some() {
                        let _ = session.ack(&self, HelloStatus::Busy);
                        session.close(drains);
                    } else {
                        active = Some(session);
                    }
                }
            }
            match self.listener.accept() {
                Ok((socket, _)) => match Session::new(Socket::Usb(socket), None) {
                    Ok(session)
                        if active.as_ref().is_some_and(|old| old.peer.is_some())
                            && usb_probe.is_none() =>
                    {
                        usb_probe = Some(session)
                    }
                    Ok(mut other) if active.is_some() => {
                        if let Err(error) = other.ack(&self, HelloStatus::Busy) {
                            log::debug!("busy reply failed: {error}");
                        }
                        other.close(drains);
                    }
                    Ok(session) => active = Some(session),
                    Err(error) => log::warn!("socket setup failed: {error}"),
                },
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if active.is_none() {
                        thread::sleep(POLL);
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::ConnectionReset
                    ) => {}
                Err(error) => {
                    log::warn!("accept failed: {error}");
                    thread::sleep(POLL);
                }
            }
        });
        connected.store(true, Ordering::Release);
        drop(stop_adb);
        if let Some(watcher) = watcher {
            let _ = watcher.join();
        }
        if let Some(mic) = self.mic.take() {
            mic.close()?;
        }
        result
    }

    fn timestamp(&self) -> u64 {
        self.start.elapsed().as_micros() as u64
    }
}

enum Progress {
    Open,
    Closed(String),
    Goal,
}

struct Session {
    sync: Option<(u64, f64)>,
    tcp: TcpStream,
    writer: Arc<writer::Writer>,
    speaker: Option<speaker::Sender>,
    socket: Box<dyn Read + Send>,
    name: Option<String>,
    peer: Option<wifi::Peer>,
    decoder: FrameDecoder,
    pongs: u64,
    last_frame: Instant,
    next_ping: Option<Instant>,
    mic_demand: bool,
    mic_requested: bool,
}

enum Socket {
    Usb(TcpStream),
    Wifi(Box<pocketperiph_secure::SecureStream<TcpStream>>),
}
impl Socket {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Usb(socket) => socket,
            Self::Wifi(stream) => stream.socket(),
        }
    }
}
impl Session {
    fn usb_name(&self) -> io::Result<Option<String>> {
        let mut bytes = [0; 4112];
        let size = match self.tcp.peek(&mut bytes) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(size) => size,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(None)
            }
            Err(error) => return Err(error),
        };
        let Some((frame, _)) = Frame::decode(&bytes[..size]).map_err(io::Error::other)? else {
            return Ok(None);
        };
        if frame.channel == Channel::Control {
            if let Ok(ControlMessage::Hello {
                name,
                role: Role::Phone,
                proto_version: PROTOCOL_VERSION,
            }) = ControlMessage::decode(&frame.payload)
            {
                return Ok(Some(name));
            }
        }
        Err(io::Error::other("expected USB HELLO"))
    }
    fn new(socket: Socket, peer: Option<wifi::Peer>) -> io::Result<Self> {
        socket.tcp().set_nonblocking(false)?;
        socket.tcp().set_read_timeout(Some(POLL))?;
        socket.tcp().set_write_timeout(None)?;
        socket.tcp().set_nodelay(true)?;
        socket2::SockRef::from(socket.tcp()).set_send_buffer_size(16 * 1024)?;
        let tcp = socket.tcp().try_clone()?;
        let (socket, output): (Box<dyn Read + Send>, Box<dyn io::Write + Send>) = match socket {
            Socket::Usb(socket) => (Box::new(socket.try_clone()?), Box::new(socket)),
            Socket::Wifi(stream) => {
                let (reader, writer) = stream.try_split()?;
                (Box::new(reader), Box::new(writer))
            }
        };
        Ok(Self {
            writer: Arc::new(writer::Writer::new(output, tcp.try_clone()?)),
            tcp,
            speaker: None,
            socket,
            peer,
            name: None,
            decoder: FrameDecoder::new(),
            pongs: 0,
            sync: None,
            last_frame: Instant::now(),
            next_ping: None,
            mic_demand: false,
            mic_requested: false,
        })
    }

    fn send(&mut self, server: &Server, message: ControlMessage) -> io::Result<()> {
        self.writer.control(server.timestamp(), message)
    }

    fn ack(&mut self, server: &Server, status: HelloStatus) -> io::Result<()> {
        self.send(
            server,
            ControlMessage::HelloAck {
                status,
                proto_version: PROTOCOL_VERSION,
                role: Role::Desktop,
                name: server.name.clone(),
            },
        )
    }

    fn bye(&mut self, server: &Server, reason: ByeReason) {
        self.stop_speaker("session closing");
        if let Err(error) = self.send(server, ControlMessage::Bye { reason }) {
            log::debug!("BYE failed: {error}");
        }
    }

    fn close<'scope>(mut self, drains: &'scope thread::Scope<'scope, '_>) {
        self.stop_speaker("disconnect");
        self.writer.finish();
        drains.spawn(move || {
            let deadline = Instant::now() + Duration::from_millis(250);
            self.writer.wait_until(deadline);
            let _ = self.tcp.shutdown(Shutdown::Write);
            let mut buffer = [0; 4096];
            while Instant::now() < deadline {
                match self.socket.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(_) => (),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::Interrupted
                                | io::ErrorKind::WouldBlock
                                | io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => break,
                }
            }
        });
    }

    fn update_mic(&mut self, server: &Server) -> io::Result<()> {
        if server.measurement.is_some() && !self.mic_requested {
            self.mic_requested = true;
            self.send(
                server,
                ControlMessage::StreamControl {
                    channel: Channel::MicUp,
                    enable: true,
                },
            )?;
        }
        if let Some(mic) = &server.mic {
            let enable = mic.consumers();
            if self.mic_demand != enable {
                self.mic_demand = enable;
                if self.mic_requested == enable {
                    return Ok(());
                }
                self.mic_requested = enable;
                if !enable {
                    mic.configure(false);
                }
                self.send(
                    server,
                    ControlMessage::StreamControl {
                        channel: Channel::MicUp,
                        enable,
                    },
                )?;
            }
        }
        Ok(())
    }

    fn stop_speaker(&mut self, reason: &str) {
        if let Some(sender) = self.speaker.take() {
            drop(sender);
            self.writer.clear();
            log::info!("speaker stream off reason={reason}");
        }
    }

    fn step(&mut self, server: &Server) -> io::Result<Progress> {
        if self.next_ping.is_some() {
            self.update_mic(server)?;
            if let Some(measurement) = &server.measurement {
                if measurement.step(self, server)? {
                    return Ok(Progress::Goal);
                }
            }
        }
        if self.last_frame.elapsed() >= IDLE {
            self.bye(server, ByeReason::Unspecified);
            return Ok(Progress::Closed("timeout".into()));
        }
        if self
            .next_ping
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.send(
                server,
                ControlMessage::Ping {
                    nonce: server.timestamp(),
                },
            )?;
            self.next_ping = Some(Instant::now() + PING_PERIOD);
        }
        let mut buffer = [0; 8192];
        match self.socket.read(&mut buffer) {
            Ok(0) => return Ok(Progress::Closed("EOF".into())),
            Ok(size) => self.decoder.push(&buffer[..size]),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                return Ok(Progress::Open)
            }
            Err(error) => return Err(error),
        }
        let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
        while let Some(frame) = self.decoder.next_frame().map_err(invalid)? {
            if self.peer.is_some()
                && self.name.is_none()
                && !(frame.channel == Channel::Control
                    && matches!(
                        ControlMessage::decode(&frame.payload),
                        Ok(ControlMessage::Hello { .. })
                    ))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "expected Wi-Fi HELLO",
                ));
            }
            self.last_frame = Instant::now();
            if frame.channel != Channel::Control {
                if frame.channel == Channel::MicUp && self.mic_requested {
                    if let Some(measurement) = &server.measurement {
                        measurement.mic(&frame)?;
                    }
                    if let Some(mic) = &server.mic {
                        mic.packet(frame.seq, frame.timestamp_us, frame.payload);
                    }
                }
                continue;
            }
            match ControlMessage::decode(&frame.payload).map_err(invalid)? {
                ControlMessage::Hello {
                    proto_version,
                    role,
                    name,
                } if self.next_ping.is_none() => {
                    if proto_version != PROTOCOL_VERSION {
                        self.ack(server, HelloStatus::VersionMismatch)?;
                        return Ok(Progress::Closed("version mismatch".into()));
                    }
                    if role != Role::Phone {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "expected phone role",
                        ));
                    }
                    if let Some(peer) = &self.peer {
                        peer.hello(&name)?;
                    }
                    self.name = Some(name.clone());
                    self.ack(server, HelloStatus::Ok)?;
                    self.next_ping = Some(Instant::now() + PING_PERIOD);
                    self.update_mic(server)?;
                    log::info!("phone connected name={name}");
                    if server.exit_after_pongs == Some(0) {
                        return Ok(Progress::Goal);
                    }
                }
                ControlMessage::StreamControl {
                    channel: Channel::SpeakerDown,
                    enable,
                } if self.next_ping.is_some() => {
                    if !enable {
                        self.stop_speaker("disabled");
                    } else if let (None, Some(source)) = (&self.speaker, &server.speaker) {
                        let encoder = match speaker::encoder() {
                            Ok(encoder) => encoder,
                            Err(error) => {
                                log::warn!("speaker error=encoder: {error}");
                                continue;
                            }
                        };
                        self.send(
                            server,
                            ControlMessage::StreamConfig {
                                channel: Channel::SpeakerDown,
                                codec: pocketperiph_proto::Codec::Opus,
                                sample_rate: audio::SAMPLE_RATE,
                                channels: 1,
                                frame_us: 10000,
                            },
                        )?;
                        self.writer.enable_probes(server.start);
                        self.speaker = Some(speaker::Sender::start(
                            source.clone(),
                            self.writer.clone(),
                            server.start,
                            encoder,
                            server
                                .measurement
                                .as_ref()
                                .map(|measurement| measurement.tap.clone()),
                        ));
                        log::info!("speaker stream on");
                    }
                }
                ControlMessage::StreamConfig {
                    channel: Channel::MicUp,
                    codec,
                    sample_rate,
                    channels,
                    frame_us,
                } if self.next_ping.is_some() => {
                    let valid = codec == pocketperiph_proto::Codec::Opus
                        && sample_rate == audio::SAMPLE_RATE
                        && channels == 1
                        && frame_us == 10000;
                    if let Some(mic) = &server.mic {
                        mic.configure(valid && self.mic_requested);
                    }
                    if !valid {
                        if server.measurement.is_some() {
                            return Err(io::Error::other("unsupported mic config"));
                        }
                        self.mic_requested = false;
                        log::info!("mic error=unsupported config codec={codec:?} sample_rate={sample_rate} channels={channels} frame_us={frame_us}");
                        self.send(
                            server,
                            ControlMessage::StreamControl {
                                channel: Channel::MicUp,
                                enable: false,
                            },
                        )?;
                    } else if self.mic_requested {
                        if let Some(measurement) = &server.measurement {
                            measurement.configured();
                        }
                        log::info!("mic stream config ok");
                    }
                }
                ControlMessage::AecStats {
                    mode,
                    erle_centi_db,
                    delay_ms,
                } => {
                    if let Some(measurement) = &server.measurement {
                        measurement.stats(mode.to_u8(), erle_centi_db, delay_ms);
                    }
                }
                ControlMessage::Ping { nonce } if self.next_ping.is_some() => self.send(
                    server,
                    ControlMessage::Pong {
                        nonce,
                        echo_timestamp_us: frame.timestamp_us,
                    },
                )?,
                ControlMessage::Pong { nonce, .. } if nonce & SPEAKER_PROBE_BIT != 0 => {
                    self.writer.confirm_probe(nonce);
                }
                ControlMessage::Pong {
                    echo_timestamp_us, ..
                } if self.next_ping.is_some() => {
                    let rtt = server.timestamp().saturating_sub(echo_timestamp_us);
                    if self.sync.is_none_or(|(best, _)| rtt < best) {
                        self.sync = Some((
                            rtt,
                            frame.timestamp_us as f64 - echo_timestamp_us as f64 - rtt as f64 / 2.,
                        ));
                    }
                    log::info!(
                        "pong rtt_ms={:.3}",
                        server.timestamp().saturating_sub(echo_timestamp_us) as f64 / 1000.0
                    );
                    self.pongs += 1;
                    if server.exit_after_pongs == Some(self.pongs) {
                        return Ok(Progress::Goal);
                    }
                }
                ControlMessage::Bye { reason } => {
                    return Ok(Progress::Closed(format!("{reason:?}")))
                }
                _ => (),
            }
        }
        Ok(Progress::Open)
    }
}
