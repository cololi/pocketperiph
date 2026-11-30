use crate::audio::{Frame, MicSink, FRAME_SAMPLES, SAMPLE_RATE};
use opus::{Channels, Decoder};
use std::{
    collections::HashMap,
    io,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const TARGET: u32 = 4;
const CAP: u32 = 12;
const TICK: Duration = Duration::from_millis(10);

#[derive(Default)]
struct Jitter {
    packets: HashMap<u32, Vec<u8>>,
    next: u32,
    playing: bool,
    missing: u32,
    recv: u64,
    late: u64,
    resync: u64,
    lost: u64,
    fec: u64,
    plc: u64,
}

#[derive(Debug, PartialEq)]
enum Source<'a> {
    Packet(Vec<u8>),
    Fec(&'a [u8]),
    Plc,
    Silence,
}

impl Jitter {
    fn push(&mut self, seq: u32, packet: Vec<u8>) {
        self.recv += 1;
        let mut ahead = seq.wrapping_sub(self.next) as i32;
        if ahead < 0 {
            self.late += 1;
            if self.missing == 0 && ahead.unsigned_abs() <= TARGET {
                return;
            }
            self.resync += 1;
            self.next = seq;
            self.packets.clear();
            self.missing = 0;
            self.playing = false;
            ahead = 0;
        }
        if ahead as u32 >= CAP {
            self.next = seq.wrapping_sub(TARGET - 1);
            self.packets
                .retain(|seq, _| seq.wrapping_sub(self.next) < TARGET);
        }
        self.packets.insert(seq, packet);
        self.playing |= ahead as u32 >= TARGET - 1;
    }

    fn tick(&mut self) -> Source<'_> {
        if !self.playing {
            return Source::Silence;
        }
        let seq = self.next;
        self.next = seq.wrapping_add(1);
        if let Some(packet) = self.packets.remove(&seq) {
            self.missing = 0;
            return Source::Packet(packet);
        }
        self.lost += 1;
        self.missing = self.missing.saturating_add(1);
        if let Some(packet) = self.packets.get(&self.next) {
            self.fec += 1;
            Source::Fec(packet)
        } else if self.missing <= 20 {
            self.plc += 1;
            Source::Plc
        } else {
            Source::Silence
        }
    }
}

struct Playout {
    next: Instant,
    retry_at: Option<Instant>,
    remaining: Option<u64>,
}

impl Playout {
    fn skip_stall(&mut self, now: Instant, jitter: &mut Jitter) {
        let lag = now.saturating_duration_since(self.next);
        if lag > Duration::from_millis(200) {
            let skipped = (lag.as_millis() / TICK.as_millis()) as u64;
            if jitter.playing {
                let before = jitter.packets.len();
                jitter
                    .packets
                    .retain(|seq, _| u64::from(seq.wrapping_sub(jitter.next)) >= skipped);
                jitter.next = jitter.next.wrapping_add(skipped as u32);
                jitter.lost += skipped - (before - jitter.packets.len()) as u64;
                jitter.missing = jitter
                    .missing
                    .saturating_add(skipped.min(u64::from(u32::MAX)) as u32);
            }
            self.next = now;
        }
    }

    fn write_due(
        &mut self,
        now: Instant,
        jitter: &mut Jitter,
        mut decoder: Option<&mut Decoder>,
        sink: &mut dyn MicSink,
    ) -> bool {
        while now >= self.next {
            self.next += TICK;
            let source = jitter.tick();
            let counts = decoder.is_some() && source != Source::Silence;
            let frame = decoder
                .as_deref_mut()
                .map_or([0.; FRAME_SAMPLES], |decoder| decode(decoder, source));
            if self.retry_at.is_some_and(|retry| now < retry) {
                continue;
            }
            if let Err(error) = sink.write_frame(&frame) {
                log::error!("mic error=sink: {error}");
                self.retry_at = Some(now + Duration::from_secs(1));
                continue;
            }
            self.retry_at = None;
            if counts {
                if let Some(left) = &mut self.remaining {
                    *left -= 1;
                    if *left == 0 {
                        return true;
                    }
                }
            }
        }
        false
    }
}

fn decode(decoder: &mut Decoder, source: Source<'_>) -> Frame {
    let mut frame = [0.; FRAME_SAMPLES];
    let (bytes, fec) = match &source {
        Source::Packet(bytes) => (bytes.as_slice(), false),
        Source::Fec(bytes) => (*bytes, true),
        Source::Plc => (&[][..], false),
        Source::Silence => return frame,
    };
    if !matches!(
        decoder.decode_float(bytes, &mut frame, fec),
        Ok(FRAME_SAMPLES)
    ) {
        frame.fill(0.);
        let _ = decoder.decode_float(&[], &mut frame, false);
    }
    frame
}

type Packet = (u64, u32, Vec<u8>);

pub(crate) struct Mic {
    epoch: Arc<AtomicU64>,
    consumers: Arc<AtomicBool>,
    packets: SyncSender<Packet>,
    worker: thread::JoinHandle<io::Result<()>>,
}

impl Mic {
    pub fn new(mut sink: Box<dyn MicSink>, seconds: Option<u64>) -> Self {
        let epoch = Arc::new(AtomicU64::new(0));
        let consumers = Arc::new(AtomicBool::new(sink.has_consumers()));
        let (packets, receiver) = mpsc::sync_channel(QUEUE_SIZE);
        let generation = Arc::clone(&epoch);
        let demand = Arc::clone(&consumers);
        let worker = thread::spawn(move || {
            let result = play(&mut *sink, seconds, receiver, &generation, &demand);
            let close = sink.close();
            result.and(close)
        });
        Self {
            epoch,
            consumers,
            packets,
            worker,
        }
    }

    pub fn configure(&self, active: bool) {
        let previous = self.epoch.load(Ordering::Relaxed);
        self.epoch.store(
            (previous & !1).wrapping_add(2) | u64::from(active),
            Ordering::Release,
        );
    }

    pub fn packet(&self, seq: u32, bytes: Vec<u8>) {
        let epoch = self.epoch.load(Ordering::Relaxed);
        if epoch & 1 != 0 {
            let _ = self.packets.try_send((epoch, seq, bytes));
        }
    }
    pub fn consumers(&self) -> bool {
        self.consumers.load(Ordering::Relaxed)
    }
    pub fn finished(&self) -> bool {
        self.worker.is_finished()
    }
    pub fn close(self) -> io::Result<()> {
        drop(self.packets);
        self.worker
            .join()
            .map_err(|_| io::Error::other("mic worker panicked"))?
    }
}

const QUEUE_SIZE: usize = 128;

fn play(
    sink: &mut dyn MicSink,
    seconds: Option<u64>,
    packets: Receiver<Packet>,
    epoch: &AtomicU64,
    consumers: &AtomicBool,
) -> io::Result<()> {
    let next = Instant::now() + TICK;
    let mut poll = next;
    let mut stats = next;
    let mut current = 0;
    let mut jitter = Jitter::default();
    let mut decoder = None;
    let mut clock = Playout {
        next,
        retry_at: None,
        remaining: seconds.map(|seconds| seconds.saturating_mul(100)),
    };
    let mut batch = Vec::with_capacity(QUEUE_SIZE);
    loop {
        thread::sleep(clock.next.saturating_duration_since(Instant::now()));
        for _ in 0..QUEUE_SIZE {
            match packets.try_recv() {
                Ok(packet) => batch.push(packet),
                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        let now = Instant::now();
        clock.skip_stall(now, &mut jitter);
        let generation = epoch.load(Ordering::Acquire);
        if generation != current {
            current = generation;
            jitter = Jitter::default();
            decoder = if current & 1 != 0 {
                Some(Decoder::new(SAMPLE_RATE, Channels::Mono).map_err(io::Error::other)?)
            } else {
                None
            };
            stats = Instant::now() + Duration::from_secs(5);
            if decoder.is_some() && clock.remaining == Some(0) {
                return Ok(());
            }
        }
        for (generation, seq, bytes) in batch.drain(..) {
            if generation == current
                && matches!(
                    opus::packet::get_nb_samples(&bytes, SAMPLE_RATE),
                    Ok(FRAME_SAMPLES)
                )
            {
                jitter.push(seq, bytes);
            }
        }
        if now >= poll {
            consumers.store(sink.has_consumers(), Ordering::Relaxed);
            poll = now + Duration::from_secs(1);
        }
        if clock.write_due(now, &mut jitter, decoder.as_mut(), sink) {
            return Ok(());
        }
        if decoder.is_some() && now >= stats {
            log::info!(
                "mic stats recv={} lost={} late={} fec={} plc={} buffer_ms={} resync={}",
                jitter.recv,
                jitter.lost,
                jitter.late,
                jitter.fec,
                jitter.plc,
                jitter.packets.len() * 10,
                jitter.resync
            );
            stats = now + Duration::from_secs(5);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffered(order: &[u32]) -> Jitter {
        let mut jitter = Jitter::default();
        for &seq in order {
            jitter.push(seq, vec![seq as u8]);
        }
        jitter
    }

    #[test]
    fn in_order_and_reordered() {
        for order in [[0, 1, 2], [2, 0, 1]] {
            let mut jitter = buffered(&order);
            assert_eq!(jitter.tick(), Source::Silence);
            jitter.push(3, vec![3]);
            for seq in 0..4 {
                assert_eq!(jitter.tick(), Source::Packet(vec![seq]));
            }
            jitter.push(1, vec![1]);
            assert_eq!(jitter.late, 1);
            assert!(jitter.packets.is_empty());
        }
    }

    #[test]
    fn missing_uses_following_packet_or_plc_then_silence() {
        let mut jitter = buffered(&[0, 2, 3]);
        assert_eq!(jitter.tick(), Source::Packet(vec![0]));
        assert_eq!(jitter.tick(), Source::Fec(&[2]));
        assert_eq!(jitter.tick(), Source::Packet(vec![2]));
        assert_eq!(jitter.tick(), Source::Packet(vec![3]));
        for _ in 0..20 {
            assert_eq!(jitter.tick(), Source::Plc);
        }
        assert_eq!(jitter.tick(), Source::Silence);
        jitter.push(24, vec![24]);
        assert_eq!(jitter.late, 1);
        assert_eq!(jitter.resync, 1);
        for seq in 25..28 {
            assert_eq!(jitter.tick(), Source::Silence);
            jitter.push(seq, vec![seq as u8]);
        }
        assert_eq!(jitter.tick(), Source::Packet(vec![24]));
    }

    #[test]
    fn slower_producer_recovers_over_sixty_seconds() {
        let mut jitter = Jitter::default();
        let mut seq = 0;
        for second in 0..60 {
            let mut played = 0;
            for tick in second * 100..(second + 1) * 100 {
                if seq * 101 <= tick * 100 {
                    jitter.push(seq, vec![1]);
                    seq += 1;
                }
                played += u32::from(matches!(jitter.tick(), Source::Packet(_)));
            }
            assert!(played >= 94, "second {second}: played {played}");
        }
        assert!(
            (1..=20).contains(&jitter.resync),
            "{} resyncs",
            jitter.resync
        );
    }

    #[derive(Default)]
    struct Counter {
        attempts: usize,
        fail: bool,
    }
    impl MicSink for Counter {
        fn name(&self) -> String {
            "counter".into()
        }
        fn write_frame(&mut self, _: &Frame) -> io::Result<()> {
            self.attempts += 1;
            if self.fail {
                Err(io::Error::other("test write error"))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn idle_clock_catches_up_without_accumulating_latency() {
        let start = Instant::now();
        let mut clock = Playout {
            next: start + TICK,
            retry_at: None,
            remaining: None,
        };
        let mut jitter = Jitter::default();
        let mut sink = Counter::default();
        for millis in (16..=2000).step_by(16) {
            if (960..1000).contains(&millis) {
                continue;
            }
            let now = start + Duration::from_millis(millis);
            clock.skip_stall(now, &mut jitter);
            clock.write_due(now, &mut jitter, None, &mut sink);
            assert_eq!(sink.attempts, millis as usize / 10);
        }
        assert_eq!(sink.attempts, 200);
        jitter = buffered(&[0, 1, 2, 3]);
        let now = start + Duration::from_millis(2300);
        clock.skip_stall(now, &mut jitter);
        clock.write_due(now, &mut jitter, None, &mut sink);
        assert_eq!((jitter.next, sink.attempts), (30, 201));
    }

    #[test]
    fn failed_writes_retry_without_counting_silence_or_failures() {
        let start = Instant::now();
        let mut clock = Playout {
            next: start,
            retry_at: None,
            remaining: Some(2),
        };
        let mut jitter = buffered(&[0, 1, 2, 3]);
        let mut decoder = Decoder::new(SAMPLE_RATE, Channels::Mono).unwrap();
        let mut sink = Counter {
            fail: true,
            ..Default::default()
        };
        for tick in 0..=201 {
            sink.fail = tick < 200;
            assert!(!clock.write_due(
                start + TICK * tick,
                &mut jitter,
                Some(&mut decoder),
                &mut sink
            ));
        }
        assert_eq!(sink.attempts, 4);
        assert_eq!(clock.remaining, Some(2));
        jitter = buffered(&[0, 1, 2, 3]);
        assert!(clock.write_due(
            start + TICK * 203,
            &mut jitter,
            Some(&mut decoder),
            &mut sink
        ));
    }

    #[test]
    fn wraps_sequence_numbers() {
        let start = u32::MAX - 1;
        let mut jitter = Jitter {
            next: start,
            ..Default::default()
        };
        for seq in [0, start, 1, u32::MAX] {
            jitter.push(seq, vec![seq as u8]);
        }
        for seq in [start, u32::MAX, 0, 1] {
            assert_eq!(jitter.tick(), Source::Packet(vec![seq as u8]));
        }
        jitter.push(u32::MAX, vec![0]);
        assert_eq!(jitter.late, 1);
    }

    #[test]
    fn overflow_trims_to_target() {
        let mut jitter = buffered(&(0..12).collect::<Vec<_>>());
        assert_eq!(jitter.packets.len(), 12);
        jitter.push(12, vec![12]);
        assert_eq!(jitter.packets.len(), 4);
        assert_eq!(jitter.tick(), Source::Packet(vec![9]));
    }
}
