//! PipeWire virtual microphone (task 007). Linux only.

use super::{Frame, MicSink};
use std::io;

/// A PipeWire node with `media.class = Audio/Source/Virtual`, 48 kHz mono F32,
/// named `pocketperiph_mic` with description "PocketPeriph Microphone".
pub struct PipeWireSource {
    // implementation detail
}

impl PipeWireSource {
    /// Connect to the user's PipeWire daemon and create the source node.
    /// `description` is what call apps show in their device list.
    pub fn new(description: &str) -> io::Result<Self> {
        let _ = description;
        Err(io::Error::other("not implemented"))
    }
}

impl MicSink for PipeWireSource {
    fn name(&self) -> String {
        "pipewire:PocketPeriph Microphone".into()
    }
    fn write_frame(&mut self, frame: &Frame) -> io::Result<()> {
        let _ = frame;
        Err(io::Error::other("not implemented"))
    }
}
