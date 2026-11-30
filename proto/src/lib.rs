//! PocketPeriph wire protocol v1. Spec: docs/PROTOCOL.md. Vectors: proto/vectors.json.
//!
//! The public API below is owned by the lead. Implement the bodies; do not rename,
//! remove or change the signature of any public item without approval.

pub const FRAME_VERSION: u8 = 1;
pub const PROTOCOL_VERSION: u16 = 1;
pub const HEADER_LEN: usize = 16;
pub const MAX_PAYLOAD: usize = 4096;
pub const MAX_NAME_LEN: usize = 64;
pub const DEFAULT_USB_PORT: u16 = 47800;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Control,
    MicUp,
    SpeakerDown,
    Unknown(u8),
}

impl Channel {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Control,
            1 => Self::MicUp,
            2 => Self::SpeakerDown,
            other => Self::Unknown(other),
        }
    }
    pub fn to_u8(self) -> u8 {
        match self {
            Self::Control => 0,
            Self::MicUp => 1,
            Self::SpeakerDown => 2,
            Self::Unknown(other) => other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub channel: Channel,
    pub seq: u32,
    pub timestamp_us: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    UnsupportedVersion(u8),
    FrameTooLarge(usize),
    Malformed,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for DecodeError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeError {
    PayloadTooLarge(usize),
    NameTooLong(usize),
}

impl Frame {
    /// Encode header + payload. Errors if payload > MAX_PAYLOAD.
    pub fn encode(&self) -> Result<Vec<u8>, EncodeError> {
        let length = self.payload.len();
        if length > MAX_PAYLOAD {
            return Err(EncodeError::PayloadTooLarge(length));
        }
        let mut bytes = Vec::with_capacity(HEADER_LEN + length);
        bytes.extend([FRAME_VERSION, self.channel.to_u8()]);
        bytes.extend((length as u16).to_be_bytes());
        bytes.extend(self.seq.to_be_bytes());
        bytes.extend(self.timestamp_us.to_be_bytes());
        bytes.extend_from_slice(&self.payload);
        Ok(bytes)
    }

    /// Decode one frame from the start of `buf`.
    /// Ok(None): `buf` holds less than one whole frame (need more bytes).
    /// Ok(Some((frame, consumed))): a frame and how many bytes it used.
    /// Header errors (version, length) are returned as soon as 16 bytes are present.
    pub fn decode(buf: &[u8]) -> Result<Option<(Frame, usize)>, DecodeError> {
        if buf.len() < HEADER_LEN {
            return Ok(None);
        }
        if buf[0] != FRAME_VERSION {
            return Err(DecodeError::UnsupportedVersion(buf[0]));
        }
        let length = usize::from(u16::from_be_bytes([buf[2], buf[3]]));
        if length > MAX_PAYLOAD {
            return Err(DecodeError::FrameTooLarge(length));
        }
        let consumed = HEADER_LEN + length;
        let Some(payload) = buf.get(HEADER_LEN..consumed) else {
            return Ok(None);
        };
        Ok(Some((
            Self {
                channel: Channel::from_u8(buf[1]),
                seq: u32::from_be_bytes(buf[4..8].try_into().unwrap()),
                timestamp_us: u64::from_be_bytes(buf[8..16].try_into().unwrap()),
                payload: payload.to_vec(),
            },
            consumed,
        )))
    }
}

/// Streaming decoder for a TCP byte stream.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
    start: usize,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }
    /// Append bytes read from the socket.
    pub fn push(&mut self, bytes: &[u8]) {
        if self.start > 0 && self.start >= self.buf.len() - self.start {
            self.buf.drain(..self.start);
            self.start = 0;
        }
        self.buf.extend_from_slice(bytes);
    }
    /// Next complete frame, if any. After an Err the stream is unusable.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, DecodeError> {
        let Some((frame, consumed)) = Frame::decode(&self.buf[self.start..])? else {
            return Ok(None);
        };
        self.start += consumed;
        if self.start == self.buf.len() {
            self.buf.clear();
            self.start = 0;
        }
        Ok(Some(frame))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Phone,
    Desktop,
    Unknown(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelloStatus {
    Ok,
    VersionMismatch,
    Busy,
    Unknown(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByeReason {
    Unspecified,
    Shutdown,
    UserStopped,
    ProtocolError,
    Unknown(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Opus,
    PcmS16Le,
    Unknown(u8),
}

macro_rules! wire_values {
    ($kind:ident, $($variant:ident = $value:literal),+) => {
        impl $kind {
            pub fn from_u8(byte: u8) -> Self {
                match byte { $($value => Self::$variant,)+ other => Self::Unknown(other) }
            }
            pub fn to_u8(self) -> u8 {
                match self { $(Self::$variant => $value,)+ Self::Unknown(other) => other }
            }
        }
    };
}

wire_values!(Role, Phone = 1, Desktop = 2);
wire_values!(HelloStatus, Ok = 0, VersionMismatch = 1, Busy = 2);
wire_values!(
    ByeReason,
    Unspecified = 0,
    Shutdown = 1,
    UserStopped = 2,
    ProtocolError = 3
);
wire_values!(Codec, Opus = 1, PcmS16Le = 2);
wire_values!(
    AecModeKind,
    Off = 0,
    WebRtc = 1,
    Platform = 2,
    WebRtcAecOnly = 3
);

fn encode_name(bytes: &mut Vec<u8>, name: &str) -> Result<(), EncodeError> {
    if name.len() > MAX_NAME_LEN {
        return Err(EncodeError::NameTooLong(name.len()));
    }
    bytes.push(name.len() as u8);
    bytes.extend_from_slice(name.as_bytes());
    Ok(())
}

fn take<const SIZE: usize>(input: &mut &[u8]) -> Result<[u8; SIZE], DecodeError> {
    let (field, rest) = input
        .split_first_chunk::<SIZE>()
        .ok_or(DecodeError::Malformed)?;
    *input = rest;
    Ok(*field)
}

fn byte(input: &mut &[u8]) -> Result<u8, DecodeError> {
    Ok(take::<1>(input)?[0])
}

fn decode_name(mut input: &[u8]) -> Result<String, DecodeError> {
    let length = usize::from(byte(&mut input)?);
    if length > MAX_NAME_LEN {
        return Err(DecodeError::Malformed);
    }
    let name = input.get(..length).ok_or(DecodeError::Malformed)?;
    Ok(std::str::from_utf8(name)
        .map_err(|_| DecodeError::Malformed)?
        .to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AecModeKind {
    Off,
    WebRtc,
    Platform,
    WebRtcAecOnly,
    Unknown(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlMessage {
    Hello {
        proto_version: u16,
        role: Role,
        name: String,
    },
    HelloAck {
        status: HelloStatus,
        proto_version: u16,
        role: Role,
        name: String,
    },
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
        echo_timestamp_us: u64,
    },
    Bye {
        reason: ByeReason,
    },
    StreamConfig {
        channel: Channel,
        codec: Codec,
        sample_rate: u32,
        channels: u8,
        frame_us: u16,
    },
    StreamControl {
        channel: Channel,
        enable: bool,
    },
    AecMode {
        mode: AecModeKind,
    },
    AecStats {
        mode: AecModeKind,
        /// Hundredths of a dB; `i16::MIN` when unknown.
        erle_centi_db: i16,
        delay_ms: u16,
    },
    /// A type byte this version does not know. Receivers ignore it.
    Unknown {
        msg_type: u8,
    },
}

impl ControlMessage {
    /// Encode as a control-channel payload. Errors if a name exceeds MAX_NAME_LEN bytes.
    /// Encoding `Unknown` yields just the type byte.
    pub fn encode(&self) -> Result<Vec<u8>, EncodeError> {
        let mut bytes = Vec::new();
        match self {
            Self::Hello {
                proto_version,
                role,
                name,
            } => {
                bytes.push(1);
                bytes.extend(proto_version.to_be_bytes());
                bytes.push(role.to_u8());
                encode_name(&mut bytes, name)?;
            }
            Self::HelloAck {
                status,
                proto_version,
                role,
                name,
            } => {
                bytes.extend([2, status.to_u8()]);
                bytes.extend(proto_version.to_be_bytes());
                bytes.push(role.to_u8());
                encode_name(&mut bytes, name)?;
            }
            Self::Ping { nonce } => {
                bytes.push(3);
                bytes.extend(nonce.to_be_bytes());
            }
            Self::Pong {
                nonce,
                echo_timestamp_us,
            } => {
                bytes.push(4);
                bytes.extend(nonce.to_be_bytes());
                bytes.extend(echo_timestamp_us.to_be_bytes());
            }
            Self::Bye { reason } => bytes.extend([5, reason.to_u8()]),
            Self::StreamConfig {
                channel,
                codec,
                sample_rate,
                channels,
                frame_us,
            } => {
                bytes.extend([6, channel.to_u8(), codec.to_u8()]);
                bytes.extend(sample_rate.to_be_bytes());
                bytes.push(*channels);
                bytes.extend(frame_us.to_be_bytes());
            }
            Self::StreamControl { channel, enable } => {
                bytes.extend([7, channel.to_u8(), u8::from(*enable)]);
            }
            Self::AecMode { mode } => bytes.extend([8, mode.to_u8()]),
            Self::AecStats {
                mode,
                erle_centi_db,
                delay_ms,
            } => {
                bytes.extend([9, mode.to_u8()]);
                bytes.extend(erle_centi_db.to_be_bytes());
                bytes.extend(delay_ms.to_be_bytes());
            }
            Self::Unknown { msg_type } => bytes.push(*msg_type),
        }
        Ok(bytes)
    }
    /// Decode a control-channel payload.
    pub fn decode(payload: &[u8]) -> Result<ControlMessage, DecodeError> {
        let mut input = payload;
        Ok(match byte(&mut input)? {
            1 => Self::Hello {
                proto_version: u16::from_be_bytes(take(&mut input)?),
                role: Role::from_u8(byte(&mut input)?),
                name: decode_name(input)?,
            },
            2 => Self::HelloAck {
                status: HelloStatus::from_u8(byte(&mut input)?),
                proto_version: u16::from_be_bytes(take(&mut input)?),
                role: Role::from_u8(byte(&mut input)?),
                name: decode_name(input)?,
            },
            3 => Self::Ping {
                nonce: u64::from_be_bytes(take(&mut input)?),
            },
            4 => Self::Pong {
                nonce: u64::from_be_bytes(take(&mut input)?),
                echo_timestamp_us: u64::from_be_bytes(take(&mut input)?),
            },
            5 => Self::Bye {
                reason: ByeReason::from_u8(byte(&mut input)?),
            },
            6 => Self::StreamConfig {
                channel: Channel::from_u8(byte(&mut input)?),
                codec: Codec::from_u8(byte(&mut input)?),
                sample_rate: u32::from_be_bytes(take(&mut input)?),
                channels: byte(&mut input)?,
                frame_us: u16::from_be_bytes(take(&mut input)?),
            },
            7 => Self::StreamControl {
                channel: Channel::from_u8(byte(&mut input)?),
                enable: byte(&mut input)? != 0,
            },
            8 => Self::AecMode {
                mode: AecModeKind::from_u8(byte(&mut input)?),
            },
            9 => Self::AecStats {
                mode: AecModeKind::from_u8(byte(&mut input)?),
                erle_centi_db: i16::from_be_bytes(take(&mut input)?),
                delay_ms: u16::from_be_bytes(take(&mut input)?),
            },
            msg_type => Self::Unknown { msg_type },
        })
    }
}

#[cfg(test)]
mod tests;
