//! Audio sinks for the phone-mic stream. Interface owned by the lead: do not change
//! the trait or constants without approval. Implementations live in submodules.

use std::io;

pub const SAMPLE_RATE: u32 = 48_000;
/// One 10 ms mono frame at 48 kHz.
pub const FRAME_SAMPLES: usize = 480;
pub type Frame = [f32; FRAME_SAMPLES];

/// Where decoded phone-mic audio goes: a virtual microphone (PipeWire source on
/// Linux; VB-CABLE / BlackHole in M4) or a file for tests.
///
/// The mic pipeline pushes one frame every 10 ms on its own playout clock.
/// Implementations that are pulled by the OS (PipeWire) keep a small internal
/// ring buffer: on overflow drop the oldest audio, on underflow output silence.
/// Clock-drift resampling is M5 work.
pub trait MicSink: Send {
    /// Name for logs, e.g. `pipewire:PocketPeriph Microphone` or `wav:/tmp/x.wav`.
    fn name(&self) -> String;

    /// Push one frame of mono f32 samples in [-1.0, 1.0]. Must return within a few
    /// milliseconds; never block on the OS audio graph.
    fn write_frame(&mut self, frame: &Frame) -> io::Result<()>;

    /// Whether some application is reading from the virtual microphone right now.
    /// The session asks the phone to stop capturing when this is false.
    /// Sinks that cannot tell return true.
    fn has_consumers(&self) -> bool {
        true
    }

    /// Flush and release resources. Called once before drop.
    fn close(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Where PC audio for the phone speaker comes from: the monitor of a virtual
/// output device (PipeWire sink on Linux; VB-CABLE / BlackHole in M4) or a test
/// signal.
///
/// The speaker sender runs its own 10 ms clock and sends exactly one frame per
/// tick. Each tick it calls `read_frame`; when the source has less than a full
/// frame buffered it returns `Ok(false)` and the sender sends silence instead.
/// Implementations fed by the OS keep a ring of at most 100 ms and drop the
/// oldest audio on overflow.
pub trait SpeakerSource: Send {
    /// Name for logs, e.g. `pipewire:PocketPeriph Speaker` or `tone:1000`.
    fn name(&self) -> String;

    /// Fill `frame` with the next 10 ms of mono f32 audio at 48 kHz. Never blocks.
    /// Returns `Ok(false)` (frame untouched) when a full frame is not available.
    fn read_frame(&mut self, frame: &mut Frame) -> io::Result<bool>;

    /// Release resources. Called once before drop.
    fn close(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(all(target_os = "linux", feature = "pipewire"))]
pub mod pipewire;

#[cfg(all(target_os = "linux", feature = "pipewire"))]
pub mod pipewire_sink;

/// Sample-format, channel and rate conversion shared by the device backends.
pub mod convert;

/// OS audio devices through cpal: BlackHole on macOS, VB-CABLE and WASAPI loopback on Windows.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod device;
