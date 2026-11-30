# PocketPeriph wire protocol, version 1

Owner: lead engineer. Workers must not change this file, `proto/vectors.json`, or the public API of `proto/` without approval. After M1 any change needs the project owner's sign-off.

## Transport

- One TCP byte stream per phone–desktop connection.
- USB: the desktop listens on `127.0.0.1:47800` and runs `adb -s <serial> reverse tcp:47800 tcp:47800`. The phone dials `127.0.0.1:47800`.
- Wi-Fi (M3): same frames inside an encrypted channel set up with a one-time pairing code. Defined in M3; not part of M0.
- All integers are big-endian (network order).

## Frame

Every frame is a 16-byte header followed by `length` payload bytes.

| Offset | Size | Field | Notes |
| --- | --- | --- | --- |
| 0 | 1 | `version` | Always `1`. Any other value: fatal `UnsupportedVersion`, close the connection. |
| 1 | 1 | `channel` | `0` control, `1` mic up (phone → desktop), `2` speaker down (desktop → phone). Others: the receiver skips the frame (forward compatibility). |
| 2 | 2 | `length` | Payload length in bytes, `0..=4096`. Larger: fatal `FrameTooLarge`. |
| 4 | 4 | `seq` | Per-channel, per-direction sequence number, starts at 0, wraps at 2^32. |
| 8 | 8 | `timestamp_us` | Sender's monotonic clock in microseconds. Not wall time. |
| 16 | `length` | `payload` | Channel-specific. |

Decoders are streaming: they must accept frames split across or packed into arbitrary TCP reads.

## Channel 0: control

Payload starts with a 1-byte message type. Receivers ignore unknown types. Trailing bytes after a known message's fields are ignored (lets later versions append fields). A known message that is too short is a fatal `Malformed` error.

Strings are a 1-byte length followed by that many bytes of UTF-8, at most 64 bytes. Invalid UTF-8 is `Malformed`.

| Type | Name | Fields after the type byte |
| --- | --- | --- |
| `0x01` | HELLO | `proto_version: u16`, `role: u8`, `name: str` |
| `0x02` | HELLO_ACK | `status: u8`, `proto_version: u16`, `role: u8`, `name: str` |
| `0x03` | PING | `nonce: u64` |
| `0x04` | PONG | `nonce: u64`, `echo_timestamp_us: u64` (the PING frame's `timestamp_us`) |
| `0x05` | BYE | `reason: u8` |
| `0x06` | STREAM_CONFIG | `channel: u8`, `codec: u8`, `sample_rate: u32`, `channels: u8`, `frame_us: u16` |
| `0x07` | STREAM_CONTROL | `channel: u8`, `enable: u8` (0 off, any other value on; encoders write 1) |
| `0x08` | AEC_MODE | `mode: u8` (desktop → phone) |
| `0x09` | AEC_STATS | `mode: u8`, `erle_centi_db: i16`, `delay_ms: u16` (phone → desktop, about once a second while the mic is on) |

Values:

- `role`: `1` phone, `2` desktop.
- HELLO_ACK `status`: `0` ok, `1` version mismatch, `2` busy (desktop already has a phone on this port).
- BYE `reason`: `0` unspecified, `1` shutdown, `2` user stopped, `3` protocol error.
- `codec`: `1` Opus, `2` PCM signed 16-bit little-endian (debug only).
- AEC `mode`: `0` off (raw mic), `1` WebRTC AEC3 + noise suppression + AGC (default), `2` Android platform AcousticEchoCanceler, `3` WebRTC AEC3 only (no NS/AGC; used to measure ERLE). Unknown modes: the phone keeps its current mode.
- `erle_centi_db`: echo return loss enhancement in hundredths of a dB as estimated by the active canceller; `i16::MIN` when unknown (mode 0 or 2, or not converged).

## Session

1. Phone connects and sends HELLO (`role = 1`, its device name).
2. Desktop replies HELLO_ACK. If `status != 0`, the desktop closes after sending it.
3. Either side sends PING about once a second; the peer answers PONG with the same nonce and the PING's timestamp. RTT = receiver clock now − `echo_timestamp_us`, measured by the side that sent PING.
4. If no frame of any kind arrives for 5 s, the connection is dead: close it and reconnect (phone retries every 1 s).
5. Audio channels start off. The receiver of a channel's audio turns it on or off with STREAM_CONTROL: the desktop sends `STREAM_CONTROL(channel=1, enable=1)` to ask for the phone mic. On enable, the sender starts capture, sends STREAM_CONFIG for that channel, then audio frames. On disable it stops capture and sends nothing more on that channel. A new connection starts with every channel off. Repeated enables while on are ignored (no second STREAM_CONFIG).
6. To close, send BYE, then close the socket.

## Channels 1 and 2: audio (M1+)

Each payload is exactly one encoded audio frame as announced by STREAM_CONFIG: v1 uses Opus, 48 kHz, mono, 10 ms (`frame_us = 10000`), application VOIP. `seq` gaps mean loss; receivers run packet-loss concealment. `timestamp_us` is the capture time of the frame's first sample, on the sender's clock. `seq` restarts at 0 after each STREAM_CONFIG.

Receivers keep a jitter buffer. v1 target: 40 ms, adapting later (M5).

Speaker (channel 2): the phone is the receiver, so after HELLO_ACK it sends `STREAM_CONTROL(channel=2, enable=1)` when it is ready to play. The desktop then sends STREAM_CONFIG for channel 2 and 10 ms Opus frames of what the PC plays into the virtual speaker (silence is sent as normal frames so the phone's echo canceller and clock see a continuous stream).

Echo cancellation runs on the phone. The far-end reference is exactly the PCM the phone hands to its audio output, so network jitter does not affect the canceller. The phone applies AEC_MODE immediately; the default on each connection is `1`.

## Conformance

`proto/vectors.json` holds byte-exact test vectors. Every implementation (Rust `proto/`, Kotlin in `android/`) must have a unit test that decodes every `valid` vector to the stated fields, re-encodes it to the same bytes, and gets the stated error for every `invalid` vector.
