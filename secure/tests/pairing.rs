use pocketperiph_proto::{Channel, ControlMessage, Frame, HelloStatus, Role, PROTOCOL_VERSION};
use pocketperiph_secure::*;
use rand_core::{OsRng, RngCore};
use std::{
    io::{self, Cursor, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};

fn sockets() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let phone = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let desktop = listener.accept().unwrap().0;
    for socket in [&phone, &desktop] {
        socket.set_nodelay(true).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
    }
    (phone, desktop)
}
fn frame(msg: ControlMessage) -> Vec<u8> {
    Frame {
        channel: Channel::Control,
        seq: 0,
        timestamp_us: 0,
        payload: msg.encode().unwrap(),
    }
    .encode()
    .unwrap()
}
fn hello() -> Vec<u8> {
    frame(ControlMessage::Hello {
        proto_version: PROTOCOL_VERSION,
        role: Role::Phone,
        name: "phone".into(),
    })
}
fn ack(status: HelloStatus) -> Vec<u8> {
    frame(ControlMessage::HelloAck {
        proto_version: PROTOCOL_VERSION,
        role: Role::Desktop,
        status,
        name: "desktop".into(),
    })
}

#[test]
fn split_reader_and_writer_round_trip() {
    let (left, mut right) = sockets();
    let desktop = Identity::generate().unwrap();
    let phone = Identity::generate().unwrap();
    thread::scope(|scope| {
        scope.spawn(|| {
            preface(&mut right).unwrap();
            let (stream, _) =
                accept_reconnect(right, &desktop, |key| key == &phone.public_key()).unwrap();
            let (mut reader, mut writer) = stream.try_split().unwrap();
            let (ready, replies) = std::sync::mpsc::channel();
            scope.spawn(move || {
                for nonce in 0..64 {
                    let packet = frame(ControlMessage::Ping { nonce });
                    let mut bytes = vec![0; packet.len()];
                    reader.read_exact(&mut bytes).unwrap();
                    assert_eq!(bytes, packet);
                    ready.send(nonce).unwrap();
                }
            });
            for nonce in replies {
                writer
                    .write_all(&frame(ControlMessage::Pong {
                        nonce,
                        echo_timestamp_us: nonce,
                    }))
                    .unwrap();
            }
        });
        let mut stream = reconnect(left, &phone, &desktop.public_key()).unwrap();
        for nonce in 0..64 {
            stream
                .write_all(&frame(ControlMessage::Ping { nonce }))
                .unwrap();
            let reply = frame(ControlMessage::Pong {
                nonce,
                echo_timestamp_us: nonce,
            });
            let mut bytes = vec![0; reply.len()];
            stream.read_exact(&mut bytes).unwrap();
            assert_eq!(bytes, reply);
        }
    });
}

#[test]
fn confirmed_pair_and_multi_record_stream() {
    let phone = Identity::generate().unwrap();
    let desktop = Identity::generate().unwrap();
    let mut code = PairingCode::generate().unwrap();
    let digits = code.digits().to_owned();
    let (left, mut right) = sockets();
    let large = Frame {
        channel: Channel::MicUp,
        seq: 0,
        timestamp_us: 1,
        payload: vec![42; 4096],
    }
    .encode()
    .unwrap()
    .repeat(23);
    thread::scope(|scope| {
        scope.spawn(|| {
            assert!(matches!(preface(&mut right), Ok(Mode::Pair)));
            let (mut stream, peer) = accept_pair(right, &desktop, &mut code).unwrap();
            assert_eq!(peer, phone.public_key());
            let mut data = vec![0; hello().len()];
            stream.read_exact(&mut data).unwrap();
            assert_eq!(data, hello());
            let mut reply = ack(HelloStatus::Ok);
            reply.extend(hello());
            stream.write_all(&reply).unwrap();
            let mut data = vec![0; large.len()];
            stream.read_exact(&mut data).unwrap();
            assert_eq!(data, large);
            let (mut socket, mut cipher) = stream.into_parts();
            let mut bad = cipher.encrypt(&hello()).unwrap();
            bad[0] ^= 1;
            write_record(&mut socket, &bad).unwrap();
        });
        let mut session = pair(left, &phone, &digits).unwrap();
        session.send_hello(&hello()).unwrap();
        let (mut stream, key, name) = session.confirm().unwrap();
        assert_eq!((key, name), (desktop.public_key(), "desktop".into()));
        let mut trailing = vec![0; hello().len()];
        stream.read_exact(&mut trailing).unwrap();
        assert_eq!(trailing, hello());
        stream.write_all(&large).unwrap();
        assert!(stream.read(&mut [0; 1]).is_err());
    });
    assert!(code.attempt().is_err());
}
#[test]
fn wrong_code_fails_at_message_three_and_confirmation() {
    let phone = Identity::generate().unwrap();
    let desktop = Identity::generate().unwrap();
    let mut code = PairingCode::generate().unwrap();
    for index in 0..5 {
        let mut wrong = code.digits().as_bytes().to_vec();
        wrong[index] = if wrong[index] == b'0' { b'1' } else { b'0' };
        let (left, mut right) = sockets();
        thread::scope(|scope| {
            scope.spawn(|| {
                preface(&mut right).unwrap();
                let error = accept_pair(right, &desktop, &mut code).err().unwrap();
                assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            });
            let provisional = pair(left, &phone, std::str::from_utf8(&wrong).unwrap()).unwrap();
            assert_eq!(
                provisional.confirm().err().unwrap().to_string(),
                "authentication failed (wrong or expired code)"
            );
        });
    }
    assert!(code.attempt().is_err());
}
#[test]
fn non_ok_or_unexpected_first_record_cannot_confirm() {
    for first in [ack(HelloStatus::Busy), hello()] {
        let phone = Identity::generate().unwrap();
        let desktop = Identity::generate().unwrap();
        let mut code = PairingCode::generate().unwrap();
        let digits = code.digits().to_owned();
        let (left, mut right) = sockets();
        thread::scope(|scope| {
            scope.spawn(|| {
                preface(&mut right).unwrap();
                accept_pair(right, &desktop, &mut code)
                    .unwrap()
                    .0
                    .write_all(&first)
                    .unwrap();
            });
            assert!(pair(left, &phone, &digits).unwrap().confirm().is_err());
        });
    }
}
#[test]
fn unknown_ik_has_no_reply() {
    let (left, mut right) = sockets();
    let desktop = Identity::generate().unwrap();
    thread::scope(|scope| {
        scope.spawn(|| {
            preface(&mut right).unwrap();
            assert!(accept_reconnect(right, &desktop, |_| false).is_err());
        });
        assert_eq!(
            reconnect(left, &Identity::generate().unwrap(), &desktop.public_key())
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
    });
}
#[test]
fn malformed_framing() {
    for size in 0..256 {
        let mut buf = vec![0; size];
        OsRng.fill_bytes(&mut buf);
        let _ = preface(&mut buf.as_slice());
        let _ = read_record(&mut buf.as_slice());
        assert!(
            accept_reconnect(Cursor::new(buf), &Identity::from_secret([7; 32]), |_| true).is_err()
        );
    }
    assert!(preface(&mut b"PPW1\x03".as_slice()).is_err());
    assert!(read_record(&mut [0, 0].as_slice()).is_err());
}
