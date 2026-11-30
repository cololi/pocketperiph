//! PipeWire virtual speaker (task 010). Linux only.

use super::{Frame, SpeakerSource};
use std::io;

/// A PipeWire node with `media.class = Audio/Sink`, named `pocketperiph_speaker`
/// with description "PocketPeriph Speaker", 48 kHz mono F32. What apps play into
/// it is returned by `read_frame`.
pub struct PipeWireSpeaker {}

impl PipeWireSpeaker {
    pub fn new(description: &str) -> io::Result<Self> {
        let _ = description;
        Err(io::Error::other("not implemented"))
    }
}

impl SpeakerSource for PipeWireSpeaker {
    fn name(&self) -> String {
        "pipewire:PocketPeriph Speaker".into()
    }
    fn read_frame(&mut self, frame: &mut Frame) -> io::Result<bool> {
        let _ = frame;
        Ok(false)
    }
}
