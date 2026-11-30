use super::*;

fn frame(seq: u32) -> Frame {
    Frame {
        channel: Channel::Unknown(77),
        seq,
        timestamp_us: u64::MAX,
        payload: vec![1, 2, 3],
    }
}

#[test]
fn partial_header() {
    assert_eq!(Frame::decode(&[255; HEADER_LEN - 1]), Ok(None));
}

#[test]
fn bytewise_delivery() {
    let expected = frame(u32::MAX);
    let wire = expected.encode().unwrap();
    let mut decoder = FrameDecoder::new();
    for (index, byte) in wire.iter().enumerate() {
        decoder.push(std::slice::from_ref(byte));
        assert_eq!(
            decoder.next_frame().unwrap().as_ref(),
            (index + 1 == wire.len()).then_some(&expected)
        );
    }
    assert_eq!(decoder.next_frame(), Ok(None));
}

#[test]
fn three_frames_in_one_push() {
    let frames = [frame(0), frame(1), frame(2)];
    let wire = frames
        .iter()
        .flat_map(|frame| frame.encode().unwrap())
        .collect::<Vec<_>>();
    let mut decoder = FrameDecoder::new();
    decoder.push(&wire);
    for expected in frames {
        assert_eq!(decoder.next_frame(), Ok(Some(expected)));
    }
    assert_eq!(decoder.next_frame(), Ok(None));
}

#[test]
fn control_round_trips_truncations_and_extensions() {
    use ControlMessage::*;
    for message in [
        Hello {
            proto_version: 1234,
            role: Role::Unknown(42),
            name: "phone".into(),
        },
        HelloAck {
            status: HelloStatus::Unknown(99),
            proto_version: 4321,
            role: Role::Desktop,
            name: "桌面".into(),
        },
        Ping { nonce: u64::MAX },
        Pong {
            nonce: 1,
            echo_timestamp_us: u64::MAX,
        },
        Bye {
            reason: ByeReason::Unknown(88),
        },
        StreamConfig {
            channel: Channel::Unknown(66),
            codec: Codec::Unknown(55),
            sample_rate: u32::MAX,
            channels: 3,
            frame_us: 10000,
        },
        StreamControl {
            channel: Channel::MicUp,
            enable: true,
        },
        StreamControl {
            channel: Channel::Unknown(9),
            enable: false,
        },
        AecMode {
            mode: AecModeKind::Unknown(77),
        },
        AecStats {
            mode: AecModeKind::WebRtcAecOnly,
            erle_centi_db: i16::MIN,
            delay_ms: u16::MAX,
        },
        Unknown { msg_type: 254 },
    ] {
        let mut bytes = message.encode().unwrap();
        for length in 0..bytes.len() {
            assert_eq!(
                ControlMessage::decode(&bytes[..length]),
                Err(DecodeError::Malformed)
            );
        }
        assert_eq!(ControlMessage::decode(&bytes).unwrap(), message);
        bytes.extend([255, 254]);
        assert_eq!(ControlMessage::decode(&bytes).unwrap(), message);
    }
}

#[test]
fn name_length_counts_bytes() {
    let name = "é".repeat(32);
    for (length, result) in [(64, Ok(())), (65, Err(EncodeError::NameTooLong(65)))] {
        let name = if length == 64 {
            name.clone()
        } else {
            format!("{name}!")
        };
        for message in [
            ControlMessage::Hello {
                proto_version: 1,
                role: Role::Phone,
                name: name.clone(),
            },
            ControlMessage::HelloAck {
                status: HelloStatus::Ok,
                proto_version: 1,
                role: Role::Desktop,
                name,
            },
        ] {
            assert_eq!(
                message
                    .encode()
                    .map(|bytes| assert_eq!(ControlMessage::decode(&bytes).unwrap(), message)),
                result
            );
        }
    }
    let mut bytes = vec![1, 0, 1, 1, 65];
    bytes.resize(70, b'a');
    assert_eq!(ControlMessage::decode(&bytes), Err(DecodeError::Malformed));
}

#[test]
fn payload_length_limit() {
    let mut frame = frame(0);
    frame.payload.resize(MAX_PAYLOAD, 11);
    let bytes = frame.encode().unwrap();
    assert_eq!(Frame::decode(&bytes).unwrap().unwrap().0, frame);
    frame.payload.push(0);
    assert_eq!(
        frame.encode(),
        Err(EncodeError::PayloadTooLarge(MAX_PAYLOAD + 1))
    );
}
