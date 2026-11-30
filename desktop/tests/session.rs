use pocketperiph_proto::{
    ByeReason, Channel, ControlMessage, Frame, FrameDecoder, HelloStatus, Role, PROTOCOL_VERSION,
};
use pocketperiphd::Server;
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

struct Phone {
    stream: TcpStream,
    decoder: FrameDecoder,
    seq: u32,
}

impl Phone {
    fn connect(port: u16) -> Self {
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(7)))
            .unwrap();
        Self {
            stream,
            decoder: FrameDecoder::new(),
            seq: 0,
        }
    }

    fn send(&mut self, message: ControlMessage) {
        let frame = Frame {
            channel: Channel::Control,
            seq: self.seq,
            timestamp_us: 123,
            payload: message.encode().unwrap(),
        };
        self.stream.write_all(&frame.encode().unwrap()).unwrap();
        self.seq += 1;
    }

    fn read(&mut self) -> (Frame, ControlMessage) {
        let mut bytes = [0; 512];
        loop {
            if let Some(frame) = self.decoder.next_frame().unwrap() {
                assert_eq!(frame.channel, Channel::Control);
                let message = ControlMessage::decode(&frame.payload).unwrap();
                return (frame, message);
            }
            let size = self.stream.read(&mut bytes).unwrap();
            assert_ne!(size, 0, "unexpected EOF");
            self.decoder.push(&bytes[..size]);
        }
    }

    fn hello(&mut self, version: u16) {
        self.send(ControlMessage::Hello {
            proto_version: version,
            role: Role::Phone,
            name: "fake".into(),
        });
    }

    fn ack(&mut self, expected: HelloStatus) {
        let (frame, message) = self.read();
        assert_eq!(frame.seq, 0);
        assert_eq!(
            message,
            ControlMessage::HelloAck {
                status: expected,
                proto_version: PROTOCOL_VERSION,
                role: Role::Desktop,
                name: "d".repeat(63)
            }
        );
    }
}

fn start(goal: Option<u64>) -> (u16, Arc<AtomicBool>, thread::JoinHandle<u64>) {
    let server = Server::bind(0, format!("{}é", "d".repeat(63)), None, goal).unwrap();
    let port = server.port().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stop);
    let handle = thread::spawn(move || server.run(signal).unwrap());
    (port, stop, handle)
}

#[test]
fn three_pongs_on_one_connection() {
    let (port, _, handle) = start(Some(3));
    let mut phone = Phone::connect(port);
    phone.hello(PROTOCOL_VERSION);
    phone.ack(HelloStatus::Ok);
    phone.send(ControlMessage::Ping { nonce: 42 });
    let (reply, message) = phone.read();
    assert_eq!(reply.seq, 1);
    assert_eq!(
        message,
        ControlMessage::Pong {
            nonce: 42,
            echo_timestamp_us: 123
        }
    );
    for seq in 2..=4 {
        let (ping, message) = phone.read();
        assert_eq!(ping.seq, seq);
        let ControlMessage::Ping { nonce } = message else {
            panic!("expected PING")
        };
        phone.send(ControlMessage::Pong {
            nonce,
            echo_timestamp_us: ping.timestamp_us,
        });
    }
    assert_eq!(
        phone.read().1,
        ControlMessage::Bye {
            reason: ByeReason::Shutdown
        }
    );
    assert_eq!(phone.stream.read(&mut [0]).unwrap(), 0);
    assert_eq!(handle.join().unwrap(), 3);
}

#[test]
fn busy_and_graceful_shutdown() {
    let (port, stop, handle) = start(None);
    let mut phone = Phone::connect(port);
    phone.hello(PROTOCOL_VERSION);
    phone.ack(HelloStatus::Ok);
    let mut extra = Phone::connect(port);
    extra.hello(PROTOCOL_VERSION);
    extra.ack(HelloStatus::Busy);
    assert_eq!(extra.stream.read(&mut [0]).unwrap(), 0);
    stop.store(true, Ordering::Relaxed);
    assert_eq!(
        phone.read().1,
        ControlMessage::Bye {
            reason: ByeReason::Shutdown
        }
    );
    assert_eq!(handle.join().unwrap(), 0);
}

#[test]
fn protocol_errors_send_bye_and_allow_reconnect() {
    let (port, stop, handle) = start(None);
    for case in ["role", "control", "frame"] {
        let mut phone = Phone::connect(port);
        if case == "role" {
            phone.send(ControlMessage::Hello {
                proto_version: PROTOCOL_VERSION,
                role: Role::Desktop,
                name: "wrong role".into(),
            });
        } else {
            let mut bytes = Frame {
                channel: Channel::Control,
                seq: 0,
                timestamp_us: 0,
                payload: Vec::new(),
            }
            .encode()
            .unwrap();
            if case == "frame" {
                bytes[0] = 0;
            }
            phone.stream.write_all(&bytes).unwrap();
        }
        assert_eq!(
            phone.read().1,
            ControlMessage::Bye {
                reason: ByeReason::ProtocolError
            },
            "{case}"
        );
        assert_eq!(phone.stream.read(&mut [0]).unwrap(), 0, "{case}");
    }
    stop.store(true, Ordering::Relaxed);
    assert_eq!(handle.join().unwrap(), 0);
}

#[test]
fn partial_frame_does_not_prevent_idle_timeout() {
    let (port, stop, handle) = start(None);
    let mut phone = Phone::connect(port);
    phone.hello(PROTOCOL_VERSION);
    phone.ack(HelloStatus::Ok);
    let incomplete = Frame {
        channel: Channel::Control,
        seq: 1,
        timestamp_us: 8,
        payload: ControlMessage::Ping { nonce: 99 }.encode().unwrap(),
    }
    .encode()
    .unwrap();
    let started = std::time::Instant::now();
    phone
        .stream
        .write_all(&incomplete[..incomplete.len() - 1])
        .unwrap();
    let mut received = [0; 512];
    while phone.stream.read(&mut received).unwrap() != 0 {
        assert!(
            started.elapsed() < Duration::from_secs(7),
            "idle phone still connected"
        );
    }
    assert!(started.elapsed() >= Duration::from_millis(4800));
    stop.store(true, Ordering::Relaxed);
    assert_eq!(handle.join().unwrap(), 0);
}

#[test]
fn reconnect_after_version_mismatch_and_bye() {
    let (port, stop, handle) = start(None);
    let mut phone = Phone::connect(port);
    phone.hello(PROTOCOL_VERSION + 1);
    phone.ack(HelloStatus::VersionMismatch);
    assert_eq!(phone.stream.read(&mut [0]).unwrap(), 0);
    let mut phone = Phone::connect(port);
    phone.hello(PROTOCOL_VERSION);
    phone.ack(HelloStatus::Ok);
    phone.send(ControlMessage::Bye {
        reason: ByeReason::UserStopped,
    });
    assert_eq!(phone.stream.read(&mut [0]).unwrap(), 0);
    stop.store(true, Ordering::Relaxed);
    assert_eq!(handle.join().unwrap(), 0);
}

fn mic_session(
    label: &str,
    seconds: Option<u64>,
) -> (
    Phone,
    std::path::PathBuf,
    Arc<AtomicBool>,
    thread::JoinHandle<u64>,
) {
    let path = std::env::temp_dir().join(format!("pp-{label}-{}.wav", std::process::id()));
    let server = Server::bind(0, "d".repeat(63), None, None).unwrap();
    let mut phone = Phone::connect(server.port().unwrap());
    phone.stream.set_nodelay(true).unwrap();
    phone.hello(PROTOCOL_VERSION);
    let server = server
        .with_mic_sink(&format!("wav:{}", path.display()), seconds)
        .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stop);
    let handle = thread::spawn(move || server.run(signal).unwrap());
    phone.ack(HelloStatus::Ok);
    assert_eq!(
        phone.read().1,
        ControlMessage::StreamControl {
            channel: Channel::MicUp,
            enable: true
        }
    );
    (phone, path, stop, handle)
}

fn config(rate: u32) -> ControlMessage {
    ControlMessage::StreamConfig {
        channel: Channel::MicUp,
        codec: pocketperiph_proto::Codec::Opus,
        channels: 1,
        sample_rate: rate,
        frame_us: 10000,
    }
}

#[test]
fn unsupported_mic_config_disables_capture() {
    let (mut phone, path, stop, handle) = mic_session("unsupported", None);
    phone.send(config(44100));
    assert_eq!(
        phone.read().1,
        ControlMessage::StreamControl {
            channel: Channel::MicUp,
            enable: false
        }
    );
    stop.store(true, Ordering::Relaxed);
    drop(phone);
    handle.join().unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn realtime_opus_with_loss_to_wav() {
    use std::time::Instant;
    let mut encoder =
        opus::Encoder::new(48000, opus::Channels::Mono, opus::Application::Voip).unwrap();
    encoder.set_inband_fec(true).unwrap();
    encoder.set_packet_loss_perc(2).unwrap();
    let sine: [f32; 480] =
        std::array::from_fn(|index| 0.5 * (std::f32::consts::TAU * index as f32 / 48.).sin());
    let mut loss = [false; 200];
    let mut seed = 24601u32;
    while loss.iter().filter(|&&lost| lost).count() < 4 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        loss[seed as usize % 200] = true;
    }
    let (mut phone, path, _, handle) = mic_session("sine", Some(2));
    phone.send(config(48000));
    let start = Instant::now();
    let mut first_packet = None;
    for (index, lost) in loss.into_iter().enumerate() {
        let mut packet = [0; 4096];
        let size = encoder.encode_float(&sine, &mut packet).unwrap();
        thread::sleep(
            (start + Duration::from_millis(10 * index as u64))
                .saturating_duration_since(Instant::now()),
        );
        if !lost {
            let frame = Frame {
                channel: Channel::MicUp,
                seq: index as u32,
                timestamp_us: index as u64 * 10000,
                payload: packet[..size].to_vec(),
            };
            first_packet.get_or_insert_with(Instant::now);
            phone.stream.write_all(&frame.encode().unwrap()).unwrap();
        }
    }
    loop {
        match phone.read().1 {
            ControlMessage::Ping { .. } => (),
            ControlMessage::Bye {
                reason: ByeReason::Shutdown,
            } => break,
            other => panic!("unexpected {other:?}"),
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "no BYE within 20 s"
        );
    }
    let elapsed = first_packet.unwrap().elapsed();
    assert!(
        elapsed.abs_diff(Duration::from_millis(2040)) <= Duration::from_millis(100),
        "first packet to BYE: {elapsed:?}"
    );
    drop(phone);
    handle.join().unwrap();
    let wav = std::fs::read(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let samples: Vec<_> = wav[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes(*pair) as f64)
        .collect();
    let pre_roll = samples
        .chunks(480)
        .take_while(|frame| frame.iter().all(|&sample| sample == 0.))
        .count();
    assert_eq!(samples.len() - pre_roll * 480, 96000);
    let power = |hz| {
        let coeff = 2. * (std::f64::consts::TAU * hz as f64 / 48000.).cos();
        let (mut prev, mut older) = (0., 0.);
        for sample in &samples {
            (prev, older) = (sample + coeff * prev - older, prev);
        }
        prev * prev + older * older - coeff * prev * older
    };
    assert!(power(1000) > 1e12);
    assert_eq!(
        (100..=8000)
            .step_by(50)
            .max_by(|left, right| power(*left).total_cmp(&power(*right))),
        Some(1000)
    );
}
