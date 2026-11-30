use crate::audio::{Frame, MicSink, FRAME_SAMPLES, SAMPLE_RATE};
use opus::{Channels, Decoder};
use std::{
    collections::HashMap,
    io,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const CAP: u32 = 12;
const TICK: Duration = Duration::from_millis(10);
const EXCESS_HOLD_TICKS: u32 = 200;
const DRAIN_INTERVAL_TICKS: u32 = 10;

/// Sliding p95 of transit delay above the fastest of the last 100 packets.
/// An in-order spike also takes effect immediately; stragglers contribute to p95 only.
/// Sequence deltas supply sender time; the two clocks need no common origin.
struct Timing {
    previous: Option<(u32, Instant)>,
    transit: i64,
    samples: Vec<i64>,
    slot: usize,
    target: u32,
    stable_since: Option<Instant>,
    last_seen: [Option<Instant>; CAP as usize + 1],
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            previous: None,
            transit: 0,
            samples: Vec::with_capacity(100),
            slot: 0,
            target: 4,
            stable_since: None,
            last_seen: [None; CAP as usize + 1],
        }
    }
}

impl Timing {
    fn estimate(&mut self, seq: u32, now: Instant, late: bool) -> u32 {
        let mut ordered = true;
        let mut transit = self.transit;
        if let Some((last, arrival)) = self.previous {
            let delta = seq.wrapping_sub(last) as i32;
            ordered = delta > 0;
            transit += now.saturating_duration_since(arrival).as_micros() as i64
                - i64::from(delta) * 10_000;
        }
        if ordered {
            self.previous = Some((seq, now));
            self.transit = transit;
        }
        if self.samples.len() < 100 {
            self.samples.push(transit);
        } else {
            self.samples[self.slot] = transit;
            self.slot = (self.slot + 1) % 100;
        }
        let mut scratch = [0; 100];
        let window = &mut scratch[..self.samples.len()];
        window.copy_from_slice(&self.samples);
        let fastest = *window.iter().min().unwrap();
        let rank = (window.len() * 95).div_ceil(100) - 1;
        let p95 = *window.select_nth_unstable(rank).1;
        let sample = if ordered && !late {
            p95.max(transit)
        } else {
            p95
        };
        let delay = (sample - fastest) as u64;
        let frames = (delay.div_ceil(10_000) + 1).clamp(2, CAP.into()) as u32;
        self.last_seen[frames as usize] = Some(now);
        frames
    }
}

#[derive(Default)]
struct Jitter {
    stamps: [Option<(u32, u64)>; 16],
    last_played: Option<(Instant, u64)>,
    timing: Timing,
    packets: HashMap<u32, Vec<u8>>,
    next: u32,
    playing: bool,
    refill_ticks: u32,
    excess_ticks: u32,
    missing: u32,
    recv: u64,
    late: u64,
    resync: u64,
    lost: u64,
    fec: u64,
    plc: u64,
    stretch: u64,
    shrink: u64,
    trim: u64,
}

#[derive(Debug, PartialEq)]
enum Source<'a> {
    Packet(Vec<u8>),
    Fec(&'a [u8]),
    Plc,
    Silence,
}

impl Jitter {
    fn push_at(&mut self, seq: u32, packet: Vec<u8>, now: Instant) {
        self.recv += 1;
        let mut ahead = seq.wrapping_sub(self.next) as i32;
        if ahead < 0 && (ahead.unsigned_abs() > 50 || self.missing > 20) {
            self.resync += 1;
            self.trim += self.packets.len() as u64;
            self.packets.clear();
            self.next = seq;
            self.timing = Timing::default();
            self.playing = false;
            self.refill_ticks = 0;
            self.excess_ticks = 0;
            self.missing = 0;
            ahead = 0;
        }
        let frames = self.timing.estimate(seq, now, ahead < 0);
        let old = self.timing.target;
        if self.timing.last_seen[old as usize - 1..]
            .iter()
            .flatten()
            .any(|seen| now.saturating_duration_since(*seen) < Duration::from_secs(10))
        {
            self.timing.stable_since = None;
        } else if self.playing
            && ahead >= 0
            && now.saturating_duration_since(*self.timing.stable_since.get_or_insert(now))
                >= Duration::from_secs(2)
        {
            self.timing.target -= 1;
            self.timing.stable_since = Some(now);
        }
        if frames > old {
            self.timing.target = frames;
            if self.playing {
                self.refill_ticks = frames;
            }
        }
        if ahead < 0 {
            self.late += 1;
            return;
        }
        let target = self.timing.target;
        if self.playing && ahead == 0 && self.packets.is_empty() && self.missing == 0 {
            self.refill_ticks = self.refill_ticks.max(1);
        }
        if self.missing > 0 && self.packets.is_empty() {
            if self.missing > 20 {
                self.playing = false;
                self.refill_ticks = 0;
            } else if self.playing {
                self.refill_ticks = target;
            }
            self.missing = 0;
        }
        if ahead as u32 >= CAP {
            self.excess_ticks = 0;
            self.next = seq.wrapping_sub(target - 1);
            let before = self.packets.len();
            self.packets
                .retain(|seq, _| seq.wrapping_sub(self.next) < target);
            self.trim += (before - self.packets.len()) as u64;
            self.refill_ticks = 0;
        }
        if self.packets.insert(seq, packet).is_some() {
            self.trim += 1;
        }
        self.playing |= ahead as u32 >= target - 1;
    }

    fn tick(&mut self) -> Source<'_> {
        let at_head = self.packets.contains_key(&self.next);
        let depth = self.packets.len();
        if self.playing
            && self.refill_ticks == 0
            && self.missing == 0
            && at_head
            && depth > self.timing.target as usize + 1
        {
            self.excess_ticks = (self.excess_ticks + 1).min(EXCESS_HOLD_TICKS);
            if self.excess_ticks == EXCESS_HOLD_TICKS
                && self.packets.contains_key(&self.next.wrapping_add(1))
            {
                self.packets.remove(&self.next);
                self.next = self.next.wrapping_add(1);
                self.shrink += 1;
                self.excess_ticks -= DRAIN_INTERVAL_TICKS;
            }
        } else {
            self.excess_ticks = 0;
        }
        if !self.playing {
            return Source::Silence;
        }
        let seq = self.next;
        if self.refill_ticks > 0 {
            let depth = self
                .packets
                .keys()
                .map(|key| key.wrapping_sub(seq) + 1)
                .max();
            if depth.is_some_and(|frames| frames < self.timing.target.min(CAP - 1)) {
                self.refill_ticks -= 1;
                self.stretch += 1;
                return Source::Plc;
            }
            if depth.is_none_or(|frames| frames >= self.timing.target) {
                self.refill_ticks = 0;
            }
        }
        self.next = seq.wrapping_add(1);
        if let Some(packet) = self.packets.remove(&seq) {
            self.missing = 0;
            return Source::Packet(packet);
        }
        self.lost += 1;
        if self.missing == 0 && self.packets.is_empty() {
            self.timing.target = (self.timing.target + 1).min(CAP);
            self.timing.stable_since = None;
        }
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
                jitter.excess_ticks = 0;
                let before = jitter.packets.len();
                jitter
                    .packets
                    .retain(|seq, _| u64::from(seq.wrapping_sub(jitter.next)) >= skipped);
                jitter.next = jitter.next.wrapping_add(skipped as u32);
                jitter.trim += (before - jitter.packets.len()) as u64;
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
            let original = matches!(source, Source::Packet(_));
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
            if original {
                let seq = jitter.next.wrapping_sub(1);
                jitter.last_played = jitter.stamps[(seq % 16) as usize]
                    .filter(|(key, _)| *key == seq)
                    .map(|(_, stamp)| (Instant::now(), stamp));
            }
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

type Packet = (u64, u32, u64, Vec<u8>, Instant);

#[derive(Clone, Copy)]
pub(crate) struct Sample {
    pub depth_ms: usize,
    pub offset_us: u64,
    pub played: Option<(Instant, u64)>,
}

pub(crate) struct Mic {
    pub sample: Arc<Mutex<Option<Sample>>>,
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
        let sample = Arc::new(Mutex::new(None));
        let report = Arc::clone(&sample);
        let worker = thread::spawn(move || {
            let result = play(&mut *sink, seconds, receiver, &generation, &demand, &report);
            let close = sink.close();
            result.and(close)
        });
        Self {
            sample,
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

    pub fn packet(&self, seq: u32, stamp: u64, bytes: Vec<u8>) {
        let epoch = self.epoch.load(Ordering::Relaxed);
        if epoch & 1 != 0 {
            let _ = self
                .packets
                .try_send((epoch, seq, stamp, bytes, Instant::now()));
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
    report: &Mutex<Option<Sample>>,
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
            *report.lock().unwrap() = None;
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
        for (generation, seq, stamp, bytes, arrival) in batch.drain(..) {
            if generation == current
                && matches!(
                    opus::packet::get_nb_samples(&bytes, SAMPLE_RATE),
                    Ok(FRAME_SAMPLES)
                )
            {
                jitter.push_at(seq, bytes, arrival);
                jitter.stamps[(seq % 16) as usize] = Some((seq, stamp));
            }
        }
        if now >= poll {
            consumers.store(sink.has_consumers(), Ordering::Relaxed);
            poll = now + Duration::from_secs(1);
        }
        let offset_us = now.saturating_duration_since(clock.next).as_micros() as u64;
        if clock.write_due(now, &mut jitter, decoder.as_mut(), sink) {
            return Ok(());
        }
        if decoder.is_some() && now >= stats {
            *report.lock().unwrap() = Some(Sample {
                depth_ms: jitter.packets.len() * 10,
                offset_us,
                played: jitter.last_played.take(),
            });
            log::info!(
                "mic stats recv={} lost={} late={} fec={} plc={} stretch={} shrink={} trim={} buffer_ms={} target_ms={} resync={} playout_offset_us={offset_us}",
                jitter.recv,
                jitter.lost,
                jitter.late,
                jitter.fec,
                jitter.plc,
                jitter.stretch,
                jitter.shrink,
                jitter.trim,
                jitter.packets.len() * 10,
                jitter.timing.target * 10,
                jitter.resync
            );
            stats = now + Duration::from_secs(5);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Jitter {
        fn push(&mut self, seq: u32, packet: Vec<u8>) {
            let now = self
                .timing
                .previous
                .map_or_else(Instant::now, |(last, arrival)| {
                    arrival + TICK * (seq.wrapping_sub(last) as i32).max(0) as u32
                });
            self.push_at(seq, packet, now);
        }
    }

    fn buffered(order: &[u32]) -> Jitter {
        let mut jitter = Jitter::default();
        for &seq in order {
            jitter.push(seq, vec![seq as u8]);
        }
        jitter
    }

    #[derive(Default)]
    struct Trace {
        increases: usize,
        max_target: u32,
        max_age: u32,
        concealed: u64,
        warm_concealed: u64,
        warm_shrink: u64,
        restart_age: Option<u32>,
    }

    fn simulate(
        count: u32,
        mut delay_us: impl FnMut(u32) -> u64,
        restart: bool,
    ) -> (Jitter, Trace) {
        let start = Instant::now();
        let mut arrivals: Vec<_> = (0..count)
            .map(|id| (u64::from(id) * 10_000 + delay_us(id), id))
            .collect();
        arrivals.sort_unstable();
        let mut arrivals = arrivals.into_iter().peekable();
        let mut jitter = Jitter::default();
        let mut trace = Trace::default();
        let (mut played, mut active_ticks) = (0, 0);
        let mut last_played = None;
        for tick in 0..count + 100 {
            let old_shrink = jitter.shrink;
            while let Some((arrival, id)) =
                arrivals.next_if(|(arrival, _)| *arrival <= u64::from(tick) * 10_000)
            {
                let seq = if restart && id >= 3000 {
                    id.wrapping_sub(10_000)
                } else {
                    id
                };
                let old = jitter.timing.target;
                jitter.push_at(
                    seq,
                    id.to_le_bytes().to_vec(),
                    start + Duration::from_micros(arrival),
                );
                trace.increases += usize::from(jitter.timing.target > old);
                trace.max_target = trace.max_target.max(jitter.timing.target);
                assert_eq!(
                    jitter.recv,
                    played
                        + jitter.late
                        + jitter.trim
                        + jitter.shrink
                        + jitter.packets.len() as u64
                );
            }
            let old = jitter.timing.target;
            let active = jitter.playing;
            match jitter.tick() {
                Source::Packet(bytes) => {
                    played += 1;
                    let id = u32::from_le_bytes(bytes.try_into().unwrap());
                    assert!(last_played.is_none_or(|previous| previous < id));
                    last_played = Some(id);
                    trace.max_age = trace.max_age.max(tick - id);
                    if restart && id >= 3000 {
                        trace.restart_age.get_or_insert(tick - 3000);
                    }
                }
                Source::Silence => {
                    assert!(!active);
                    assert!(last_played.is_none() || (restart && (3000..3015).contains(&tick)));
                }
                _ => {
                    trace.concealed += 1;
                    trace.warm_concealed += u64::from(tick >= 1000);
                }
            }
            active_ticks += u64::from(active);
            trace.increases += usize::from(jitter.timing.target > old);
            trace.max_target = trace.max_target.max(jitter.timing.target);
            if tick >= 1000 {
                trace.warm_shrink += jitter.shrink - old_shrink;
            }
            if arrivals.peek().is_none() && jitter.packets.is_empty() {
                break;
            }
        }
        assert_eq!(jitter.recv, u64::from(count));
        assert_eq!(
            played + jitter.late + jitter.trim + jitter.shrink,
            jitter.recv
        );
        assert_eq!(trace.concealed, jitter.plc + jitter.fec + jitter.stretch);
        assert_eq!(active_ticks, played + trace.concealed);
        (jitter, trace)
    }

    #[test]
    fn isolated_straggler_never_rewinds() {
        let (jitter, trace) =
            simulate(6100, |id| if id % 1000 == 500 { 200_000 } else { 0 }, false);
        assert_eq!((jitter.resync, jitter.late, jitter.trim), (0, 6, 0));
        assert!(trace.increases <= 1 && trace.max_age < 20);
    }

    #[test]
    fn independently_reordered_exponential_delays() {
        let mut state = 1_u32;
        let (jitter, trace) = simulate(
            36000,
            |_| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let uniform = (f64::from(state) + 1.) / (f64::from(u32::MAX) + 1.);
                (-uniform.ln() * 100_000. / 20_f64.ln()).ceil() as u64
            },
            false,
        );
        assert!(
            jitter.resync <= 2 && trace.max_age <= 13,
            "resync={} age={}",
            jitter.resync,
            trace.max_age
        );
        assert!(
            trace.concealed * 100 < jitter.recv * 3,
            "concealed={} plc={} fec={} stretch={} trim={}",
            trace.concealed,
            jitter.plc,
            jitter.fec,
            jitter.stretch,
            jitter.trim
        );
    }

    #[test]
    fn periodic_radio_sleep_keeps_headroom() {
        let (_, trace) = simulate(
            6100,
            |id| u64::from(10_u32.saturating_sub(id % 300)) * 10_000,
            false,
        );
        assert_eq!((trace.warm_shrink, trace.warm_concealed), (0, 0));
    }

    #[test]
    fn steady_minute_has_no_concealment() {
        let (_, trace) = simulate(6100, |_| 0, false);
        assert!(trace.max_target <= 4);
        assert_eq!(trace.concealed, 0);
    }

    fn clock_trace(ppm: i32, stall_ticks: u32, end: u32) -> (Jitter, Vec<(u32, i64)>) {
        let start = Instant::now();
        let mut clock = Playout {
            next: start,
            retry_at: None,
            remaining: None,
        };
        let mut jitter = Jitter::default();
        let mut seq = 0;
        let mut played = 0;
        let mut concealed = 0;
        let mut excess = Vec::new();
        let mut warm_trim = 0;
        let arrival = |seq: u32| u64::from(seq) * 10_000_000_000 / (1_000_000 + ppm) as u64;
        for tick in 0..end {
            if (500..500 + stall_ticks).contains(&tick) {
                continue;
            }
            let now = start + TICK * tick;
            clock.skip_stall(now, &mut jitter);
            while arrival(seq) <= u64::from(tick) * 10_000 {
                jitter.push_at(
                    seq,
                    seq.to_le_bytes().to_vec(),
                    start + Duration::from_micros(arrival(seq)),
                );
                seq += 1;
            }
            while clock.next <= now {
                let target_us = i64::from(jitter.timing.target) * 10_000;
                match jitter.tick() {
                    Source::Packet(bytes) => {
                        let id = u32::from_le_bytes(bytes.try_into().unwrap());
                        let age = clock.next.duration_since(start).as_micros() as i64
                            - arrival(id) as i64;
                        excess.push((tick, age - target_us));
                        played += 1;
                    }
                    Source::Fec(_) | Source::Plc => concealed += 1,
                    Source::Silence => assert!(!jitter.playing),
                }
                clock.next += TICK;
            }
            assert_eq!(
                jitter.recv,
                played + jitter.late + jitter.trim + jitter.shrink + jitter.packets.len() as u64
            );
            assert_eq!(concealed, jitter.fec + jitter.plc + jitter.stretch);
            if tick == 599 + stall_ticks {
                warm_trim = jitter.trim;
            } else if tick >= 600 + stall_ticks {
                assert_eq!(jitter.trim, warm_trim);
            }
        }
        (jitter, excess)
    }

    #[test]
    fn excess_depth_drops_only_the_oldest_safe_frame_on_schedule() {
        let mut jitter = buffered(&(0..9).collect::<Vec<_>>());
        for tick in 1..=220 {
            let head = jitter.next;
            let expected_drop = tick >= 200 && tick % 10 == 0;
            let before = jitter.shrink;
            assert_eq!(
                jitter.tick(),
                Source::Packet(vec![head.wrapping_add(u32::from(expected_drop)) as u8])
            );
            assert_eq!(jitter.shrink - before, u64::from(expected_drop));
            jitter.push(tick + 8, vec![(tick + 8) as u8]);
        }

        jitter.excess_ticks = EXCESS_HOLD_TICKS - 1;
        jitter.packets.remove(&jitter.next.wrapping_add(1));
        let head = jitter.next;
        assert_eq!(jitter.tick(), Source::Packet(vec![head as u8]));
        assert!(matches!(jitter.tick(), Source::Fec(_)));
        assert_eq!(jitter.excess_ticks, 0);
        assert_eq!(jitter.shrink, 3);
    }

    #[test]
    fn steady_stream_drains_after_desktop_stall() {
        for stall in 21..=80 {
            let (_, excess) = clock_trace(0, stall, 1000 + stall);
            let mut final_second: Vec<_> = excess
                .into_iter()
                .filter_map(|(tick, delta)| (tick >= 900 + stall).then_some(delta))
                .collect();
            assert_eq!(final_second.len(), 100);
            assert!(
                *final_second.select_nth_unstable(50).1 <= 10_000,
                "stall {stall}"
            );
        }
    }

    #[test]
    fn ten_minutes_of_phone_clock_drift() {
        for ppm in [-200, 200] {
            let (jitter, excess) = clock_trace(ppm, 0, 60_000);
            assert!(excess
                .iter()
                .all(|&(tick, delta)| tick < 100 || delta <= 20_000));
            assert_eq!(
                (jitter.trim, jitter.late, jitter.resync, jitter.fec),
                (0, 0, 0, 0)
            );
            if ppm < 0 {
                assert_eq!(jitter.shrink, 0);
                assert!((1..=12).contains(&(jitter.plc + jitter.stretch)));
            } else {
                assert!(jitter.shrink > 0);
                assert_eq!(jitter.plc + jitter.stretch, 0);
            }
        }
    }

    #[test]
    fn sender_restart_rebuffers_once() {
        let (jitter, trace) = simulate(6100, |_| 0, true);
        assert_eq!(jitter.resync, 1);
        assert!(trace.restart_age.is_some_and(|age| age <= 15));
    }

    #[test]
    fn steady_arrivals_play_without_concealment() {
        let start = Instant::now();
        let mut jitter = Jitter::default();
        for seq in 0..3000 {
            jitter.push_at(seq, vec![1], start + TICK * seq);
            assert!((2..=4).contains(&jitter.timing.target));
            let source = jitter.tick();
            if seq >= 3 {
                assert!(matches!(source, Source::Packet(_)));
            }
        }
        assert_eq!(jitter.lost, 0);
    }

    #[test]
    fn growing_target_holds_next_and_requests_plc() {
        let mut jitter = buffered(&[0, 1, 2, 3]);
        assert_eq!(jitter.tick(), Source::Packet(vec![0]));
        let arrival = jitter.timing.previous.unwrap().1 + Duration::from_millis(51);
        jitter.push_at(4, vec![4], arrival);
        assert_eq!(jitter.timing.target, 6);
        for seq in 5..7 {
            assert_eq!(jitter.tick(), Source::Plc);
            assert_eq!(jitter.next, 1);
            jitter.push_at(seq, vec![1], arrival + TICK * (seq - 4));
        }
        assert_eq!(jitter.tick(), Source::Packet(vec![1]));
        assert_eq!((jitter.stretch, jitter.lost), (2, 0));
    }

    /// Steady 10 ms stream with a 3 ms offset; one packet in 300 arrives `late_ms` late.
    /// Returns the buffer after 60 s, asserting no hard silence once playout started and
    /// recording whether the target ever grew mid-stream.
    fn rare_delays(late_ms: u64) -> (Jitter, bool) {
        let start = Instant::now();
        let mut jitter = Jitter::default();
        let mut seq = 0;
        let mut arrival_ms = 3;
        let mut started = false;
        let mut grew = false;
        for tick in 0..6000 {
            let old = jitter.timing.target;
            while arrival_ms <= tick * 10 {
                jitter.push_at(seq, vec![1], start + Duration::from_millis(arrival_ms));
                seq += 1;
                let delay = if seq % 300 == 299 { late_ms } else { 0 };
                arrival_ms = arrival_ms.max(u64::from(seq) * 10 + 3 + delay);
            }
            grew |= started && jitter.timing.target > old;
            let silent = jitter.tick() == Source::Silence;
            assert!(!started || !silent, "silence at tick {tick}");
            started |= !silent;
        }
        assert!(started);
        (jitter, grew)
    }

    #[test]
    fn rare_delayed_packets_do_not_cycle_playout() {
        let (jitter, _) = rare_delays(12);
        assert!(jitter.shrink + jitter.stretch <= 2);
    }

    #[test]
    fn target_growth_mid_stream_never_emits_silence() {
        // A late packet that crosses the target makes it grow while playing; the buffer
        // must deepen without ever emitting hard silence (rare_delays asserts that).
        // Several delays, because whether a late packet lands while playout is waiting
        // depends on its exact phase (35 ms is the one that exposed the old bug).
        let mut grew = false;
        for late in [25, 30, 35, 40, 50] {
            grew |= rare_delays(late).1;
        }
        assert!(
            grew,
            "target never grew mid-stream; scenario no longer exercises growth"
        );
    }

    #[test]
    fn burst_playout_adapts_and_recovers() {
        let start = Instant::now();
        let mut jitter = Jitter::default();
        let mut missed = 0;
        let mut seq = 0;
        let mut last_shrink = 0;
        for tick in 0..6000 {
            let now = start + TICK * tick;
            let old = jitter.timing.target;
            if tick >= 3000 || tick % 30 >= 9 {
                while seq <= tick {
                    jitter.push_at(seq, vec![1], now);
                    seq += 1;
                }
            }
            assert!(jitter.packets.len() <= CAP as usize);
            if (300..3000).contains(&tick) {
                assert!((10..=12).contains(&jitter.timing.target));
            }
            if jitter.timing.target < old {
                assert_eq!(jitter.timing.target, old - 1);
                assert!(tick - last_shrink >= 200);
                last_shrink = tick;
            }
            let source = jitter.tick();
            if tick >= 300 {
                assert_ne!(source, Source::Silence);
            }
            let packet = matches!(source, Source::Packet(_));
            if (300..3000).contains(&tick) && !packet {
                missed += 1;
            }
        }
        assert!(missed < 27, "{missed} missed of 2700");
        assert!(jitter.timing.target <= 4 && jitter.packets.len() <= 4);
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
        assert_eq!(jitter.late, 0);
        assert_eq!(jitter.resync, 1);
        for seq in 25..24 + jitter.timing.target {
            assert_eq!(jitter.tick(), Source::Silence);
            jitter.push(seq, vec![seq as u8]);
        }
        assert_eq!(jitter.tick(), Source::Packet(vec![24]));
    }

    #[test]
    fn slower_producer_recovers_over_sixty_seconds() {
        let start = Instant::now();
        let mut jitter = Jitter::default();
        let mut seq = 0;
        for second in 0..60 {
            let mut played = 0;
            for tick in second * 100..(second + 1) * 100 {
                if seq * 101 <= tick * 100 {
                    jitter.push_at(seq, vec![1], start + TICK * tick);
                    seq += 1;
                }
                played += u32::from(matches!(jitter.tick(), Source::Packet(_)));
            }
            assert!(played >= 94, "second {second}: played {played}");
        }
        assert_eq!(jitter.resync, 0);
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
        assert_eq!(jitter.trim, 9);
        assert_eq!(jitter.tick(), Source::Packet(vec![9]));
    }
}
