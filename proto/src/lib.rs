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
        todo!()
    }
    pub fn to_u8(self) -> u8 {
        todo!()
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
        todo!()
    }

    /// Decode one frame from the start of `buf`.
    /// Ok(None): `buf` holds less than one whole frame (need more bytes).
    /// Ok(Some((frame, consumed))): a frame and how many bytes it used.
    /// Header errors (version, length) are returned as soon as 16 bytes are present.
    pub fn decode(buf: &[u8]) -> Result<Option<(Frame, usize)>, DecodeError> {
        todo!()
    }
}

/// Streaming decoder for a TCP byte stream.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }
    /// Append bytes read from the socket.
    pub fn push(&mut self, bytes: &[u8]) {
        todo!()
    }
    /// Next complete frame, if any. After an Err the stream is unusable.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, DecodeError> {
        todo!()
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlMessage {
    Hello { proto_version: u16, role: Role, name: String },
    HelloAck { status: HelloStatus, proto_version: u16, role: Role, name: String },
    Ping { nonce: u64 },
    Pong { nonce: u64, echo_timestamp_us: u64 },
    Bye { reason: ByeReason },
    StreamConfig { channel: Channel, codec: Codec, sample_rate: u32, channels: u8, frame_us: u16 },
    /// A type byte this version does not know. Receivers ignore it.
    Unknown { msg_type: u8 },
}

impl ControlMessage {
    /// Encode as a control-channel payload. Errors if a name exceeds MAX_NAME_LEN bytes.
    /// Encoding `Unknown` yields just the type byte.
    pub fn encode(&self) -> Result<Vec<u8>, EncodeError> {
        todo!()
    }
    /// Decode a control-channel payload.
    pub fn decode(payload: &[u8]) -> Result<ControlMessage, DecodeError> {
        todo!()
    }
}
