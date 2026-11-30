use pocketperiph_proto::*;
use serde_json::{json, Value};

fn hex(text: &str) -> Vec<u8> {
    let digits: String = text.split_whitespace().collect();
    assert!(digits.len().is_multiple_of(2));
    (0..digits.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&digits[index..index + 2], 16).unwrap())
        .collect()
}

fn control_fields(message: &ControlMessage) -> Value {
    use ControlMessage::*;
    let role_number = |role: &Role| match *role {
        Role::Phone => 1,
        Role::Desktop => 2,
        Role::Unknown(other) => other,
    };
    match message {
        Hello {
            proto_version,
            role,
            name,
        } => {
            json!({"type":"hello", "proto_version":proto_version, "role":role_number(role), "name":name})
        }
        HelloAck {
            status,
            proto_version,
            role,
            name,
        } => {
            let status = match *status {
                HelloStatus::Ok => 0,
                HelloStatus::VersionMismatch => 1,
                HelloStatus::Busy => 2,
                HelloStatus::Unknown(other) => other,
            };
            json!({"type":"hello_ack", "proto_version":proto_version, "role":role_number(role), "name":name,"status":status})
        }
        Ping { nonce } => json!({"type":"ping", "nonce":format!("{nonce:016x}")}),
        Pong {
            nonce,
            echo_timestamp_us,
        } => {
            json!({"type":"pong", "nonce":format!("{nonce:016x}"), "echo_timestamp_us":echo_timestamp_us})
        }
        Bye { reason } => {
            let reason = match *reason {
                ByeReason::Unspecified => 0,
                ByeReason::Shutdown => 1,
                ByeReason::UserStopped => 2,
                ByeReason::ProtocolError => 3,
                ByeReason::Unknown(other) => other,
            };
            json!({"type":"bye", "reason":reason})
        }
        StreamConfig {
            channel,
            codec,
            sample_rate,
            channels,
            frame_us,
        } => {
            let codec = match *codec {
                Codec::Opus => 1,
                Codec::PcmS16Le => 2,
                Codec::Unknown(other) => other,
            };
            json!({"type":"stream_config", "channel":channel.to_u8(), "codec":codec, "sample_rate":sample_rate,"channels":channels,"frame_us":frame_us})
        }
        StreamControl { channel, enable } => {
            json!({"type":"stream_control", "channel":channel.to_u8(), "enable":enable})
        }
        AecMode { mode } => json!({"type":"aec_mode", "mode":mode.to_u8()}),
        AecStats {
            mode,
            erle_centi_db,
            delay_ms,
        } => {
            json!({"type":"aec_stats", "mode":mode.to_u8(), "erle_centi_db":erle_centi_db, "delay_ms":delay_ms})
        }
        Unknown { msg_type } => json!({"type":"unknown", "msg_type":msg_type}),
    }
}

#[test]
fn protocol_vectors() {
    let vectors: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/vectors.json"
    )))
    .unwrap();
    for vector in vectors["valid"].as_array().unwrap() {
        let name = &vector["name"];
        let mut bytes = hex(vector["hex"].as_str().unwrap());
        bytes.extend(hex(vector["hex_rest"].as_str().unwrap_or("")));
        let (mut frame, consumed) = Frame::decode(&bytes).unwrap().unwrap();
        assert_eq!(consumed, bytes.len(), "{name}");
        assert_eq!(
            json!({"channel":frame.channel.to_u8(), "seq":frame.seq,"timestamp_us":frame.timestamp_us}),
            vector["frame"],
            "{name}"
        );
        if let Some(expected) = vector.get("control") {
            let message = ControlMessage::decode(&frame.payload).unwrap();
            assert_eq!(control_fields(&message), *expected, "{name}");
            if matches!(message, ControlMessage::Unknown { .. }) {
                continue;
            }
            frame.payload = message.encode().unwrap();
        } else {
            assert_eq!(
                frame.payload,
                hex(vector["payload_hex"].as_str().unwrap()),
                "{name}"
            );
        }
        assert_eq!(frame.encode().unwrap(), bytes, "{name}");
    }
    for vector in vectors["invalid"].as_array().unwrap() {
        let bytes = hex(vector["hex"].as_str().unwrap());
        let decoded = Frame::decode(&bytes);
        let matches = match vector["error"].as_str().unwrap() {
            "UnsupportedVersion" => matches!(decoded, Err(DecodeError::UnsupportedVersion(_))),
            "FrameTooLarge" => matches!(decoded, Err(DecodeError::FrameTooLarge(_))),
            "Malformed" => {
                let (frame, consumed) = decoded.unwrap().unwrap();
                assert_eq!(consumed, bytes.len());
                ControlMessage::decode(&frame.payload) == Err(DecodeError::Malformed)
            }
            other => panic!("unrecognized vector error: {other}"),
        };
        assert!(matches, "{}", vector["name"]);
    }
}
