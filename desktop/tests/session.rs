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
        let frame = self.frame();
        assert_eq!(frame.channel, Channel::Control);
        let message = ControlMessage::decode(&frame.payload).unwrap();
        (frame, message)
    }

    fn frame(&mut self) -> Frame {
        let mut bytes = [0; 512];
        loop {
            if let Some(frame) = self.decoder.next_frame().unwrap() {
                return frame;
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

#[test]
fn speaker_tone_clock_and_control() {
    use std::time::Instant;
    let server = Server::bind(0, "d".repeat(63), None, None)
        .unwrap()
        .with_speaker_source(Some("tone:1000"))
        .unwrap();
    let port = server.port().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    let handle = thread::spawn(move || server.run(signal).unwrap());
    let mut phone = Phone::connect(port);
    phone.hello(PROTOCOL_VERSION);
    phone.ack(HelloStatus::Ok);
    let control = |enable| ControlMessage::StreamControl {
        channel: Channel::SpeakerDown,
        enable,
    };
    phone.send(control(true));
    let config = ControlMessage::StreamConfig {
        channel: Channel::SpeakerDown,
        codec: pocketperiph_proto::Codec::Opus,
        sample_rate: 48000,
        channels: 1,
        frame_us: 10000,
    };
    assert_eq!(phone.read().1, config);
    phone.send(control(true));
    let mut decoder = opus::Decoder::new(48000, opus::Channels::Mono).unwrap();
    let mut count = 0;
    let mut epoch = None;
    let mut energy = 0.;
    let mut fundamental = 0.;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        let frame = phone.frame();
        if frame.channel == Channel::Control {
            let ControlMessage::Ping { nonce } = ControlMessage::decode(&frame.payload).unwrap()
            else {
                panic!("expected PING")
            };
            phone.send(ControlMessage::Pong {
                nonce,
                echo_timestamp_us: frame.timestamp_us,
            });
            continue;
        }
        assert_eq!(frame.channel, Channel::SpeakerDown);
        let base = *epoch.get_or_insert_with(|| {
            assert_eq!(frame.seq, 0);
            frame.timestamp_us
        });
        assert_eq!(frame.timestamp_us - base, u64::from(frame.seq) * 10000);
        let mut pcm = [0.; 480];
        assert_eq!(
            decoder
                .decode_float(&frame.payload, &mut pcm, false)
                .unwrap(),
            480
        );
        let (mut real, mut imag) = (0., 0.);
        for (index, sample) in pcm.into_iter().enumerate() {
            let (sin, cos) = (std::f64::consts::TAU * index as f64 / 48.).sin_cos();
            let sample = f64::from(sample);
            real += cos * sample;
            imag += sin * sample;
            energy += sample * sample;
        }
        fundamental += 2. * (real * real + imag * imag) / 480.;
        count += 1;
    }
    assert!((194..=206).contains(&count), "{count} frames in 2 seconds");
    assert!(fundamental > 0.95 * energy && energy > 1.);
    phone.send(control(false));
    let disabled = Instant::now();
    phone.send(ControlMessage::Ping { nonce: 17 });
    loop {
        let frame = phone.frame();
        if frame.channel == Channel::SpeakerDown {
            assert!(disabled.elapsed() < Duration::from_millis(50));
        } else if matches!(
            ControlMessage::decode(&frame.payload).unwrap(),
            ControlMessage::Pong { nonce: 17, .. }
        ) {
            break;
        }
    }
    thread::sleep(Duration::from_millis(75));
    phone.send(ControlMessage::Ping { nonce: 18 });
    while matches!(phone.read().1, ControlMessage::Ping { .. }) {}
    phone.send(control(true));
    assert_eq!(phone.read().1, config);
    let first = phone.frame();
    assert_eq!((first.channel, first.seq), (Channel::SpeakerDown, 0));
    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap();
}

#[test]
fn speaker_keeps_streaming_with_delayed_pongs() {
    use std::{sync::mpsc, time::Instant};
    for delay_ms in [150, 250] {
        let server = Server::bind(0, "d".repeat(63), None, None)
            .unwrap()
            .with_speaker_source(Some("tone:1000"))
            .unwrap();
        let mut phone = Phone::connect(server.port().unwrap());
        phone.stream.set_nodelay(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let handle = thread::spawn(move || server.run(signal).unwrap());
        phone.hello(PROTOCOL_VERSION);
        phone.ack(HelloStatus::Ok);
        phone.send(ControlMessage::StreamControl {
            channel: Channel::SpeakerDown,
            enable: true,
        });
        assert!(matches!(
            phone.read().1,
            ControlMessage::StreamConfig {
                channel: Channel::SpeakerDown,
                ..
            }
        ));
        let mut responder = Phone {
            stream: phone.stream.try_clone().unwrap(),
            decoder: FrameDecoder::new(),
            seq: phone.seq,
        };
        let (send, replies) = mpsc::channel::<(Instant, ControlMessage)>();
        let writer = thread::spawn(move || {
            for (due, pong) in replies {
                thread::sleep(due.saturating_duration_since(Instant::now()));
                responder.send(pong);
            }
        });
        let mut frames = 0;
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let frame = phone.frame();
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            if frame.channel == Channel::SpeakerDown {
                frames += 1;
            } else if let ControlMessage::Ping { nonce } =
                ControlMessage::decode(&frame.payload).unwrap()
            {
                send.send((
                    now + Duration::from_millis(delay_ms),
                    ControlMessage::Pong {
                        nonce,
                        echo_timestamp_us: frame.timestamp_us,
                    },
                ))
                .unwrap();
            }
        }
        drop(send);
        writer.join().unwrap();
        stop.store(true, Ordering::Relaxed);
        handle.join().unwrap();
        assert!(
            frames >= 294,
            "{frames}/300 frames with {delay_ms} ms PONG delay"
        );
    }
}

#[test]
fn stalled_speaker_reader_drops_audio_but_keeps_control() {
    use std::time::Instant;
    let server = Server::bind(0, "d".repeat(63), None, None)
        .unwrap()
        .with_speaker_source(Some("tone:1000"))
        .unwrap();
    let mut phone = Phone::connect(server.port().unwrap());
    phone.stream.set_nodelay(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    let handle = thread::spawn(move || server.run(signal).unwrap());
    phone.hello(PROTOCOL_VERSION);
    phone.ack(HelloStatus::Ok);
    let control = |enable| ControlMessage::StreamControl {
        channel: Channel::SpeakerDown,
        enable,
    };
    phone.send(control(true));
    assert!(matches!(
        phone.read().1,
        ControlMessage::StreamConfig { .. }
    ));
    let mut last = phone.frame().seq;
    for nonce in 0..20 {
        thread::sleep(Duration::from_millis(100));
        phone.send(ControlMessage::Ping { nonce });
    }
    phone.send(ControlMessage::Ping { nonce: 20 });
    let mut audio = 0;
    let mut gap = false;
    let mut caught_up = false;
    let resume = Instant::now();
    while !gap || !caught_up {
        assert!(
            resume.elapsed() < Duration::from_secs(2),
            "no sequence gap or PONG after resuming reads"
        );
        let packet = phone.frame();
        if packet.channel == Channel::SpeakerDown {
            if !caught_up {
                audio += 1;
                // The stall gate opens after a probe is unanswered for 400 ms, so up to
                // ~47 frames (470 ms) may already sit in socket buffers. The phone's
                // speaker jitter buffer trims any backlog above 60 ms on arrival.
                assert!(audio <= 60, "{audio} stale frames before latest PONG");
            }
            gap |= packet.seq > last + 1;
            last = packet.seq;
        } else {
            match ControlMessage::decode(&packet.payload).unwrap() {
                ControlMessage::Ping { nonce } => phone.send(ControlMessage::Pong {
                    nonce,
                    echo_timestamp_us: packet.timestamp_us,
                }),
                ControlMessage::Pong { nonce: 20, .. } => caught_up = true,
                _ => (),
            }
        }
    }
    let disabled = Instant::now();
    phone.send(control(false));
    phone.send(ControlMessage::Ping { nonce: 21 });
    loop {
        let packet = phone.frame();
        if packet.channel == Channel::SpeakerDown {
            assert!(disabled.elapsed() < Duration::from_millis(50));
        } else if matches!(
            ControlMessage::decode(&packet.payload).unwrap(),
            ControlMessage::Pong { nonce: 21, .. }
        ) {
            break;
        }
    }
    thread::sleep(Duration::from_millis(60));
    phone.send(ControlMessage::Ping { nonce: 22 });
    while !matches!(phone.read().1, ControlMessage::Pong { nonce: 22, .. }) {}
    stop.store(true, Ordering::Relaxed);
    drop(phone);
    handle.join().unwrap();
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
fn measure_aec_over_duplex_opus_session() {
    use pocketperiphd::measure::Options;
    let server = Server::bind(0, "measurement".into(), None, None).unwrap();
    let port = server.port().unwrap();
    let opts = Options {
        modes: Some(vec![0, 1, 2]),
        floor_seconds: 0.5,
        mode_seconds: 1.3,
        convergence_seconds: 0.4,
        double_talk: false,
        double_talk_seconds: 1.,
        near_end_volume: 0.5,
        volume: 8,
        serial: None,
        json: None,
    };
    let worker = thread::spawn(move || server.measure(&opts, Arc::default()));
    let mut phone = Phone::connect(port);
    phone.stream.set_nodelay(true).unwrap();
    phone.hello(PROTOCOL_VERSION);
    let mut encoder =
        opus::Encoder::new(48000, opus::Channels::Mono, opus::Application::Audio).unwrap();
    encoder.set_bitrate(opus::Bitrate::Bits(64000)).unwrap();
    let mut decoder = opus::Decoder::new(48000, opus::Channels::Mono).unwrap();
    let mut delayed = std::collections::VecDeque::from(vec![[0f32; 480]; 7]);
    let mut mode = 0;
    loop {
        let frame = phone.frame();
        if frame.channel == Channel::Control {
            match ControlMessage::decode(&frame.payload).unwrap() {
                ControlMessage::HelloAck { .. } => phone.send(ControlMessage::StreamControl {
                    channel: Channel::SpeakerDown,
                    enable: true,
                }),
                ControlMessage::StreamControl {
                    channel: Channel::MicUp,
                    enable: true,
                } => phone.send(config(48000)),
                ControlMessage::AecMode { mode: selected } => {
                    mode = if selected.to_u8() == 2 {
                        0
                    } else {
                        selected.to_u8()
                    }
                }
                ControlMessage::Ping { nonce } => phone.send(ControlMessage::Pong {
                    nonce,
                    echo_timestamp_us: frame.timestamp_us,
                }),
                ControlMessage::Bye { .. } => break,
                _ => (),
            }
        } else {
            assert_eq!(frame.channel, Channel::SpeakerDown);
            let mut pcm = [0.; 480];
            decoder
                .decode_float(&frame.payload, &mut pcm, false)
                .unwrap();
            delayed.push_back(pcm);
            let mic = delayed
                .pop_front()
                .unwrap()
                .map(|sample| sample * if mode == 1 { 0.025 } else { 0.25 });
            let packet = Frame {
                channel: Channel::MicUp,
                seq: frame.seq,
                timestamp_us: 0,
                payload: encoder.encode_vec_float(&mic, 4000).unwrap(),
            };
            phone.stream.write_all(&packet.encode().unwrap()).unwrap();
            if frame.seq.is_multiple_of(10) {
                phone.send(ControlMessage::AecStats {
                    mode: pocketperiph_proto::AecModeKind::from_u8(mode),
                    erle_centi_db: 2010,
                    delay_ms: 70,
                });
            }
        }
    }
    drop(phone);
    let result = worker.join().unwrap().unwrap();
    assert!(
        (75.0..95.0).contains(&result["loop_latency_ms"].as_f64().unwrap()),
        "{result}"
    );
    assert!(
        result["correlation_peak"].as_f64().unwrap() > 0.6,
        "{result}"
    );
    let mode = &result["modes"][1];
    assert!(
        (mode["erle_db"].as_f64().unwrap() - 20.).abs() < 1.5,
        "{result}"
    );
    assert_eq!(mode["phone_delay_ms"], 70.);
    assert!((mode["phone_erle_db"].as_f64().unwrap() - 20.1).abs() < 1e-6);
    assert_eq!(result["modes"][2]["available"], false);
    assert_eq!(result["criterion_3_pass"], false);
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
