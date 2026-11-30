mod adb;
pub mod audio;
mod mic;
#[path = "audio/wav.rs"]
mod wav;

use pocketperiph_proto::{
    ByeReason, Channel, ControlMessage, Frame, FrameDecoder, HelloStatus, Role, MAX_NAME_LEN,
    PROTOCOL_VERSION,
};
use std::{
    io::{self, Read, Write},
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
const IDLE: Duration = Duration::from_secs(5);

pub struct Server {
    listener: TcpListener,
    start: Instant,
    name: String,
    adb: Option<PathBuf>,
    exit_after_pongs: Option<u64>,
    mic: Option<mic::Mic>,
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
            listener,
            start: Instant::now(),
            name,
            adb,
            exit_after_pongs,
            mic: None,
        })
    }

    pub fn port(&self) -> io::Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }

    pub fn with_mic_sink(mut self, spec: &str, seconds: Option<u64>) -> io::Result<Self> {
        self.set_mic_sink(spec, seconds)?;
        Ok(self)
    }

    pub fn with_default_mic_sink(mut self, seconds: Option<u64>) -> io::Result<Self> {
        if cfg!(all(target_os = "linux", feature = "pipewire")) {
            match self.set_mic_sink("pipewire", seconds) {
                Ok(()) => return Ok(self),
                Err(error) => log::warn!(
                    "default PipeWire microphone unavailable: {error}; falling back to none"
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
        let (_stop, receiver) = mpsc::channel();
        if let Some(path) = self.adb.take() {
            thread::spawn(move || adb::watch(path, port, receiver));
        }
        let mut active: Option<Session> = None;
        let result = thread::scope(|drains| loop {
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
                        session.bye(&self, ByeReason::Shutdown);
                        session.close(drains);
                        log::info!("phone disconnected reason=pong limit");
                        return Ok(pongs);
                    }
                    Ok(Progress::Open) => active = Some(session),
                    Ok(Progress::Closed(reason)) => {
                        if let Some(mic) = &self.mic {
                            mic.configure(false);
                        }
                        log::info!("phone disconnected reason={reason}");
                        session.close(drains);
                    }
                    Err(error) => {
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
            match self.listener.accept() {
                Ok((socket, _)) => match Session::new(socket) {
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
    socket: TcpStream,
    decoder: FrameDecoder,
    control_seq: u32,
    pongs: u64,
    last_frame: Instant,
    next_ping: Option<Instant>,
    mic_demand: bool,
    mic_requested: bool,
}

impl Session {
    fn new(socket: TcpStream) -> io::Result<Self> {
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(POLL))?;
        socket.set_write_timeout(Some(PING_PERIOD))?;
        Ok(Self {
            socket,
            decoder: FrameDecoder::new(),
            control_seq: 0,
            pongs: 0,
            last_frame: Instant::now(),
            next_ping: None,
            mic_demand: false,
            mic_requested: false,
        })
    }

    fn send(&mut self, server: &Server, message: ControlMessage) -> io::Result<()> {
        let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"));
        let bytes = Frame {
            channel: Channel::Control,
            seq: self.control_seq,
            timestamp_us: server.timestamp(),
            payload: message.encode().map_err(invalid)?,
        }
        .encode()
        .map_err(invalid)?;
        self.socket.write_all(&bytes)?;
        self.control_seq = self.control_seq.wrapping_add(1);
        Ok(())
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
        if let Err(error) = self.send(server, ControlMessage::Bye { reason }) {
            log::debug!("BYE failed: {error}");
        }
    }

    fn close<'scope>(mut self, drains: &'scope thread::Scope<'scope, '_>) {
        if self.socket.shutdown(Shutdown::Write).is_err() {
            return;
        }
        let deadline = Instant::now() + Duration::from_millis(250);
        drains.spawn(move || {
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

    fn step(&mut self, server: &Server) -> io::Result<Progress> {
        if self.next_ping.is_some() {
            self.update_mic(server)?;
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
            self.last_frame = Instant::now();
            if frame.channel != Channel::Control {
                if frame.channel == Channel::MicUp && self.mic_requested {
                    if let Some(mic) = &server.mic {
                        mic.packet(frame.seq, frame.payload);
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
                    self.ack(server, HelloStatus::Ok)?;
                    self.next_ping = Some(Instant::now() + PING_PERIOD);
                    self.update_mic(server)?;
                    log::info!("phone connected name={name}");
                    if server.exit_after_pongs == Some(0) {
                        return Ok(Progress::Goal);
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
                        log::info!("mic stream config ok");
                    }
                }
                ControlMessage::Ping { nonce } if self.next_ping.is_some() => self.send(
                    server,
                    ControlMessage::Pong {
                        nonce,
                        echo_timestamp_us: frame.timestamp_us,
                    },
                )?,
                ControlMessage::Pong {
                    echo_timestamp_us, ..
                } if self.next_ping.is_some() => {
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
