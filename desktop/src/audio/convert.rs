//! Device-independent conversion and bounded playout/capture queues.

use super::{Frame, FRAME_SAMPLES};
use rtrb::{Consumer, Producer, RingBuffer};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::{
    io, ptr,
    sync::{
        atomic::{AtomicPtr, AtomicU64, Ordering},
        Arc,
    },
};

pub trait AudioSample: Copy {
    fn from_mono(value: f32) -> Self;
    fn to_mono(self) -> f32;
}

impl AudioSample for f32 {
    fn from_mono(value: f32) -> Self {
        value
    }
    fn to_mono(self) -> f32 {
        self
    }
}

impl AudioSample for i16 {
    fn from_mono(value: f32) -> Self {
        (value * 32768.).round() as i16
    }
    fn to_mono(self) -> f32 {
        f32::from(self) / 32768.
    }
}

impl AudioSample for u16 {
    fn from_mono(value: f32) -> Self {
        (i16::from_mono(value) as u16) ^ 0x8000
    }
    fn to_mono(self) -> f32 {
        ((self ^ 0x8000) as i16).to_mono()
    }
}

pub fn upmix<T: AudioSample>(mono: f32, channels: &mut [T]) {
    channels.fill(T::from_mono(mono));
}
pub fn downmix<T: AudioSample>(channels: &[T]) -> f32 {
    match channels {
        [left, right, ..] => (left.to_mono() + right.to_mono()) * 0.5,
        [mono] => mono.to_mono(),
        [] => 0.,
    }
}

/// Stateful, mono, fixed-input conversion with a preallocated output block.
pub struct RateConverter {
    filter: Option<SincFixedIn<f32>>,
    output: Vec<f32>,
}

impl RateConverter {
    pub fn new(input: u32, output: u32, block: usize) -> io::Result<Self> {
        if input == 0 || output == 0 || block == 0 {
            return Err(io::Error::other("invalid converter dimensions"));
        }
        let filter = if input == output {
            None
        } else {
            Some(
                SincFixedIn::new(
                    f64::from(output) / f64::from(input),
                    1.,
                    SincInterpolationParameters {
                        sinc_len: 64,
                        f_cutoff: 0.94,
                        interpolation: SincInterpolationType::Linear,
                        oversampling_factor: 128,
                        window: WindowFunction::BlackmanHarris2,
                    },
                    block,
                    1,
                )
                .map_err(io::Error::other)?,
            )
        };
        let size = filter.as_ref().map_or(0, Resampler::output_frames_max);
        Ok(Self {
            filter,
            output: vec![0.; size],
        })
    }

    pub fn output_capacity(&self, block: usize) -> usize {
        self.output.len().max(block)
    }

    pub fn process<'a>(&'a mut self, input: &'a [f32]) -> io::Result<&'a [f32]> {
        let Some(filter) = &mut self.filter else {
            return Ok(input);
        };
        let (_, written) = filter
            .process_into_buffer(&[input], &mut [self.output.as_mut_slice()], None)
            .map_err(io::Error::other)?;
        Ok(&self.output[..written])
    }
}

const CAPACITY: usize = 10;
type Packet = (u64, Frame);

/// Each non-null slot exclusively owns one Box. Atomic swaps transfer ownership;
/// neither endpoint accesses a packet while it belongs to a slot. The reverse
/// SPSC ring recycles consumed boxes; replacing an unread box recycles it locally.
struct Slots {
    cells: [AtomicPtr<Packet>; CAPACITY],
    written: AtomicU64,
}
impl Drop for Slots {
    fn drop(&mut self) {
        for cell in &mut self.cells {
            let packet = *cell.get_mut();
            if !packet.is_null() {
                drop(unsafe { Box::from_raw(packet) });
            }
        }
    }
}
pub struct FrameWriter {
    slots: Arc<Slots>,
    free: Consumer<Box<Packet>>,
    spare: Option<Box<Packet>>,
    next: u64,
}
pub struct FrameReader {
    slots: Arc<Slots>,
    recycle: Producer<Box<Packet>>,
    next: u64,
}

pub fn frame_ring() -> (FrameWriter, FrameReader) {
    let slots = Arc::new(Slots {
        cells: Default::default(),
        written: AtomicU64::new(0),
    });
    let (mut recycle, free) = RingBuffer::new(CAPACITY + 2);
    for _ in 0..CAPACITY + 2 {
        recycle.push(Box::new((0, [0.; FRAME_SAMPLES]))).unwrap();
    }
    (
        FrameWriter {
            slots: slots.clone(),
            free,
            spare: None,
            next: 0,
        },
        FrameReader {
            slots,
            recycle,
            next: 0,
        },
    )
}
impl FrameWriter {
    pub fn push(&mut self, frame: &Frame) {
        let Some(mut packet) = self.spare.take().or_else(|| self.free.pop().ok()) else {
            return;
        };
        *packet = (self.next, *frame);
        let old = self.slots.cells[(self.next % CAPACITY as u64) as usize]
            .swap(Box::into_raw(packet), Ordering::AcqRel);
        if !old.is_null() {
            self.spare = Some(unsafe { Box::from_raw(old) });
        }
        self.next += 1;
        self.slots.written.store(self.next, Ordering::Release);
    }
}
impl FrameReader {
    fn pop(&mut self, frame: &mut Frame, high: u64, target: u64) -> bool {
        let end = self.slots.written.load(Ordering::Acquire);
        if end <= self.next {
            return false;
        }
        if end - self.next > high {
            self.next = end - target;
        }
        let packet = self.slots.cells[(self.next % CAPACITY as u64) as usize]
            .swap(ptr::null_mut(), Ordering::AcqRel);
        if packet.is_null() {
            return false;
        }
        let packet = unsafe { Box::from_raw(packet) };
        self.next = packet.0 + 1;
        *frame = packet.1;
        let _ = self.recycle.push(packet);
        true
    }
    pub fn capture(&mut self, frame: &mut Frame) -> bool {
        self.pop(frame, 6, 3)
    }
    pub fn playback(&mut self, frame: &mut Frame) {
        if !self.pop(frame, 4, 4) {
            frame.fill(0.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn format_and_channel_mapping() {
        let mut channels = [0u16; 16];
        upmix(-0.5, &mut channels);
        assert_eq!(channels, [16384; 16]);
        assert_eq!(downmix(&channels), -0.5);
        assert_eq!(downmix(&[-16384i16, 0, 16384, 32767]), -0.25);
        assert_eq!(downmix(&[-0.5]), -0.5);
        for sample in [i16::MIN, -1, 0, 1, i16::MAX] {
            assert_eq!(i16::from_mono(sample.to_mono()), sample);
        }
        assert_eq!(u16::from_mono(0.), 32768);
        assert_eq!(u16::from_mono(1.), u16::MAX);
        assert_eq!(i16::from_mono(-2.), i16::MIN);
    }

    #[test]
    fn stereo_tone_keeps_its_level_on_a_16_channel_device() {
        let tone: Vec<_> = (0..48)
            .map(|index| 0.5 * (TAU * index as f32 / 48.).sin())
            .collect();
        let mut interleaved = [[0.; 16]; 48];
        for (channels, &sample) in interleaved.iter_mut().zip(&tone) {
            channels[..2].fill(sample);
        }
        assert!(interleaved
            .iter()
            .map(|channels| downmix(channels))
            .eq(tone));
    }

    #[test]
    fn tone_survives_streaming_round_trip() {
        for device_rate in [44100, 96000] {
            let block = (device_rate / 100) as usize;
            let mut forward = RateConverter::new(48000, device_rate, 480).unwrap();
            let mut reverse = RateConverter::new(device_rate, 48000, block).unwrap();
            let mut intermediate = Vec::new();
            for tick in 0..110 {
                let frame: Frame = std::array::from_fn(|offset| {
                    0.5 * (TAU * ((tick * 480 + offset) % 48) as f32 / 48.).sin()
                });
                intermediate.extend_from_slice(forward.process(&frame).unwrap());
            }
            let mut output = Vec::new();
            for chunk in intermediate.chunks_exact(block) {
                output.extend_from_slice(reverse.process(chunk).unwrap());
            }
            let settled = &output[480..48480];
            let crossings = settled
                .windows(2)
                .filter(|pair| pair[0] <= 0. && pair[1] > 0.)
                .count();
            assert!(crossings.abs_diff(1000) <= 1);
            let rms = (settled.iter().map(|sample| sample * sample).sum::<f32>()
                / settled.len() as f32)
                .sqrt();
            assert!((20. * (rms / 0.5 * 2f32.sqrt()).log10()).abs() < 0.5);
            for triple in settled.windows(3) {
                let predicted = 2. * (TAU / 48.).cos() * triple[1] - triple[0];
                assert!((triple[2] - predicted).abs() < 0.001);
            }
        }
    }

    #[test]
    fn ring_latency_limits_and_underflow() {
        let (mut writer, mut reader) = frame_ring();
        let mut frame = [17.; FRAME_SAMPLES];
        assert!(!reader.capture(&mut frame));
        assert_eq!(frame, [17.; FRAME_SAMPLES]);
        reader.playback(&mut frame);
        assert_eq!(frame, [0.; FRAME_SAMPLES]);
        for tick in 1..=37 {
            writer.push(&[tick as f32; FRAME_SAMPLES]);
        }
        for expected in 35..=37 {
            assert!(reader.capture(&mut frame));
            assert_eq!(frame, [expected as f32; FRAME_SAMPLES]);
        }
        assert!(!reader.capture(&mut frame));
        for tick in 1..=6 {
            writer.push(&[tick as f32; FRAME_SAMPLES]);
        }
        assert!(reader.capture(&mut frame));
        assert_eq!(frame[0], 1.);
        for expected in 3..=6 {
            reader.playback(&mut frame);
            assert_eq!(frame, [expected as f32; FRAME_SAMPLES]);
        }
        reader.playback(&mut frame);
        assert_eq!(frame, [0.; FRAME_SAMPLES]);
    }

    #[test]
    fn overwriting_never_tears_or_reorders_frames() {
        let (mut writer, mut reader) = frame_ring();
        let producer = std::thread::spawn(move || {
            for tick in 1..=20000 {
                writer.push(&[tick as f32; FRAME_SAMPLES]);
            }
        });
        let mut last = 0.;
        let mut frame = [0.; FRAME_SAMPLES];
        loop {
            let finished = producer.is_finished();
            if reader.capture(&mut frame) {
                assert!(frame[0] > last);
                last = frame[0];
                assert_eq!(frame, [last; FRAME_SAMPLES]);
            } else if finished {
                break;
            } else {
                std::thread::yield_now();
            }
        }
        producer.join().unwrap();
        assert_eq!(last, 20000.);
    }
}
