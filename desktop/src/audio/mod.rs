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

#[cfg(all(target_os = "linux", feature = "pipewire"))]
pub mod pipewire;
