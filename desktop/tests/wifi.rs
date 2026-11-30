use pocketperiph_proto::{Channel, ControlMessage, Frame, HelloStatus, Role};
use pocketperiph_secure::{key_id, pair, reconnect, Identity};
use pocketperiphd::{wifi::Wifi, Server};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

fn connect(port: u16) -> TcpStream {
    let socket = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    socket
}
fn frame(message: ControlMessage) -> Vec<u8> {
    Frame {
        channel: Channel::Control,
        timestamp_us: 7,
        seq: 0,
        payload: message.encode().unwrap(),
    }
    .encode()
    .unwrap()
}
fn read(stream: &mut impl Read) -> ControlMessage {
    let mut data = vec![0; 16];
    stream.read_exact(&mut data).unwrap();
    data.resize(16 + u16::from_be_bytes([data[2], data[3]]) as usize, 0);
    stream.read_exact(&mut data[16..]).unwrap();
    ControlMessage::decode(&data[16..]).unwrap()
}
fn hello(name: &str) -> Vec<u8> {
    frame(ControlMessage::Hello {
        proto_version: 1,
        role: Role::Phone,
        name: name.into(),
    })
}
#[test]
fn pairing_reconnect_and_usb_priority() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join(if cfg!(windows) {
        "PocketPeriph"
    } else if cfg!(target_os = "macos") {
        "Library/Application Support/PocketPeriph"
    } else {
        "pocketperiph"
    });
    let cli = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocketperiphd"));
        cmd.env("HOME", dir.path())
            .env("APPDATA", dir.path())
            .env("XDG_CONFIG_HOME", dir.path())
            .args(args)
            .stdout(Stdio::piped());
        cmd
    };
    let wifi = Wifi::bind_in(0, "desktop", config.clone()).unwrap();
    let port = wifi.port();
    let server = Server::bind(0, "desktop".into(), None, None)
        .unwrap()
        .with_speaker_source(Some("tone:1000"))
        .unwrap()
        .with_wifi(Some(wifi));
    let usb = server.port().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    let worker = thread::spawn(move || server.run(signal).unwrap());
    let mut child = cli(&["pair"]).spawn().unwrap();
    let mut ctl = BufReader::new(child.stdout.take().unwrap());
    let mut code = String::new();
    ctl.read_line(&mut code).unwrap();
    let phone = Identity::generate().unwrap();
    let mut provisional = pair(connect(port), &phone, code.trim()).unwrap();
    assert!(!config.join("paired.json").exists());
    provisional.send_hello(&hello("test phone")).unwrap();
    let (mut first, key, name) = provisional.confirm().unwrap();
    assert_eq!(name, "desktop");
    let mut paired = String::new();
    ctl.read_line(&mut paired).unwrap();
    assert_eq!(paired.trim(), "paired phone name=test phone");
    assert!(child.wait().unwrap().success());
    first
        .write_all(&frame(ControlMessage::StreamControl {
            channel: Channel::SpeakerDown,
            enable: true,
        }))
        .unwrap();
    assert!(matches!(
        read(&mut first),
        ControlMessage::StreamConfig {
            channel: Channel::SpeakerDown,
            ..
        }
    ));
    let mut decoder = opus::Decoder::new(48000, opus::Channels::Mono).unwrap();
    let mut energy = 0.;
    let mut tone = 0.;
    for seq in 0..5 {
        let mut bytes = vec![0; 16];
        first.read_exact(&mut bytes).unwrap();
        bytes.resize(16 + u16::from_be_bytes([bytes[2], bytes[3]]) as usize, 0);
        first.read_exact(&mut bytes[16..]).unwrap();
        let packet = Frame::decode(&bytes).unwrap().unwrap().0;
        assert_eq!((packet.channel, packet.seq), (Channel::SpeakerDown, seq));
        let mut pcm = [0.; 480];
        assert_eq!(
            decoder
                .decode_float(&packet.payload, &mut pcm, false)
                .unwrap(),
            480
        );
        let (mut re, mut im) = (0., 0.);
        for (index, sample) in pcm.into_iter().enumerate() {
            let (sin, cos) = (std::f64::consts::TAU * index as f64 / 48.).sin_cos();
            let value = f64::from(sample);
            re += value * cos;
            im += value * sin;
            energy += value * value;
        }
        tone += 2. * (re * re + im * im) / 480.;
    }
    assert!(energy > 1. && tone > 0.85 * energy);
    let listing = cli(&["paired"]).output().unwrap();
    assert!(listing.status.success());
    let id = key_id(&phone.public_key());
    assert_eq!(
        String::from_utf8(listing.stdout).unwrap().trim(),
        format!("{id}\ttest phone")
    );
    first
        .write_all(&frame(ControlMessage::Bye {
            reason: pocketperiph_proto::ByeReason::UserStopped,
        }))
        .unwrap();
    drop(first);
    assert!(reconnect(connect(port), &Identity::generate().unwrap(), &key).is_err());
    let mut second = reconnect(connect(port), &phone, &key).unwrap();
    second.write_all(&hello("test phone")).unwrap();
    assert!(matches!(
        read(&mut second),
        ControlMessage::HelloAck {
            status: HelloStatus::Ok,
            ..
        }
    ));
    second
        .write_all(&frame(ControlMessage::Ping { nonce: 77 }))
        .unwrap();
    assert_eq!(
        read(&mut second),
        ControlMessage::Pong {
            nonce: 77,
            echo_timestamp_us: 7
        }
    );
    let mut other = connect(usb);
    other.write_all(&hello("another phone")).unwrap();
    assert!(matches!(
        read(&mut other),
        ControlMessage::HelloAck {
            status: HelloStatus::Busy,
            ..
        }
    ));
    let mut preferred = connect(usb);
    preferred.write_all(&hello("test phone")).unwrap();
    assert!(matches!(
        read(&mut preferred),
        ControlMessage::HelloAck {
            status: HelloStatus::Ok,
            ..
        }
    ));
    assert!(matches!(read(&mut second), ControlMessage::Bye { .. }));
    assert!(cli(&["unpair", &id]).output().unwrap().status.success());
    assert!(reconnect(connect(port), &phone, &key).is_err());
    stop.store(true, Ordering::Relaxed);
    drop(preferred);
    worker.join().unwrap();
}
