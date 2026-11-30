use pocketperiph_proto::{Channel, ControlMessage, Frame};
use std::{
    collections::VecDeque,
    io::{self, Write},
    net::{Shutdown, TcpStream},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

const MAX_AGE: Duration = Duration::from_millis(60);
const PROBE_PERIOD: Duration = Duration::from_millis(70);
const STALL: Duration = Duration::from_millis(400);

struct Probes {
    epoch: Instant,
    due: Instant,
    pending: VecDeque<(u64, Instant)>,
}

impl Probes {
    fn issue(&mut self, now: Instant) -> (u64, ControlMessage) {
        self.due = now + PROBE_PERIOD;
        let timestamp = now.duration_since(self.epoch).as_micros() as u64;
        let nonce = timestamp | super::SPEAKER_PROBE_BIT;
        while self
            .pending
            .get(1)
            .is_some_and(|(_, sent)| now.duration_since(*sent) > STALL)
        {
            self.pending.pop_front();
        }
        self.pending.push_back((nonce, now));
        (timestamp, ControlMessage::Ping { nonce })
    }
}

#[derive(Default)]
struct Queues {
    control: VecDeque<Vec<u8>>,
    audio: VecDeque<AudioPacket>,
    probes: Option<Probes>,
    control_seq: u32,
    finishing: bool,
    done: bool,
    stats: Stats,
}
struct AudioPacket {
    read: Instant,
    tick: Instant,
    bytes: Vec<u8>,
    silence: bool,
    reference: Option<crate::measure::Reference>,
}
impl Queues {
    fn enqueue_control(&mut self, timestamp_us: u64, message: ControlMessage) -> io::Result<()> {
        let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"));
        let bytes = Frame {
            channel: Channel::Control,
            seq: self.control_seq,
            timestamp_us,
            payload: message.encode().map_err(invalid)?,
        }
        .encode()
        .map_err(invalid)?;
        self.control_seq = self.control_seq.wrapping_add(1);
        self.control.push_back(bytes);
        Ok(())
    }
}
#[derive(Copy, Clone, Default)]
pub(crate) struct Stats {
    pub writer_us: Option<u64>,
    pub sent: u64,
    pub silence: u64,
    pub dropped: u64,
}
#[derive(Default)]
struct Shared {
    queues: Mutex<Queues>,
    wake: Condvar,
}
pub(crate) struct Writer(Arc<Shared>);
impl Writer {
    pub(crate) fn new(mut output: impl Write + Send + 'static, tcp: TcpStream) -> Self {
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        thread::spawn(move || {
            let mut queues = worker.queues.lock().unwrap();
            loop {
                let now = Instant::now();
                let finishing = queues.finishing;
                if let Some(probes) = queues
                    .probes
                    .as_mut()
                    .filter(|probes| !finishing && now >= probes.due)
                {
                    let (timestamp, ping) = probes.issue(now);
                    queues
                        .enqueue_control(timestamp, ping)
                        .expect("fixed-size PING");
                }
                let (bytes, audio) = if let Some(bytes) = queues.control.pop_front() {
                    (bytes, None)
                } else if queues.finishing {
                    break;
                } else if let Some(AudioPacket {
                    read,
                    tick,
                    bytes,
                    silence,
                    reference,
                }) = queues.audio.pop_front()
                {
                    if tick.elapsed() > MAX_AGE
                        || queues
                            .probes
                            .as_ref()
                            .and_then(|probes| probes.pending.front())
                            .is_some_and(|(_, sent)| now.duration_since(*sent) > STALL)
                    {
                        queues.stats.dropped += 1;
                        continue;
                    }
                    (bytes, Some((silence, reference, read)))
                } else {
                    queues = if let Some(probes) = &queues.probes {
                        let wait = probes.due.saturating_duration_since(Instant::now());
                        worker.wake.wait_timeout(queues, wait).unwrap().0
                    } else {
                        worker.wake.wait(queues).unwrap()
                    };
                    continue;
                };
                drop(queues);
                let sent = Instant::now();
                let result = output.write_all(&bytes);
                if result.is_ok() {
                    if let Some((_, Some(reference), _)) = &audio {
                        reference.sent(sent);
                    }
                }
                let written = Instant::now();
                queues = worker.queues.lock().unwrap();
                if let Err(error) = result {
                    log::debug!("session write failed: {error}");
                    let _ = tcp.shutdown(Shutdown::Both);
                    break;
                }
                if let Some((silence, _, read)) = audio {
                    queues.stats.writer_us = Some((written - read).as_micros() as u64);
                    queues.stats.sent += 1;
                    queues.stats.silence += u64::from(silence);
                }
            }
            queues.done = true;
            worker.wake.notify_all();
        });
        Self(shared)
    }
    pub(crate) fn control(&self, timestamp: u64, message: ControlMessage) -> io::Result<()> {
        let mut queues = self.0.queues.lock().unwrap();
        if queues.done || queues.finishing {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        queues.enqueue_control(timestamp, message)?;
        self.0.wake.notify_one();
        Ok(())
    }
    pub(crate) fn audio(
        &self,
        tick: Instant,
        read: Instant,
        bytes: Vec<u8>,
        silence: bool,
        reference: Option<crate::measure::Reference>,
    ) {
        let mut queues = self.0.queues.lock().unwrap();
        if queues.audio.len() == 6 {
            queues.audio.pop_front();
            queues.stats.dropped += 1;
        }
        queues.audio.push_back(AudioPacket {
            read,
            tick,
            bytes,
            silence,
            reference,
        });
        self.0.wake.notify_one();
    }
    pub(crate) fn enable_probes(&self, epoch: Instant) {
        self.0.queues.lock().unwrap().probes = Some(Probes {
            epoch,
            due: Instant::now() + PROBE_PERIOD,
            pending: VecDeque::new(),
        });
        self.0.wake.notify_one();
    }
    pub(crate) fn confirm_probe(&self, nonce: u64) {
        let mut queues = self.0.queues.lock().unwrap();
        if let Some(probes) = &mut queues.probes {
            if let Some(index) = probes.pending.iter().position(|(sent, _)| *sent == nonce) {
                probes.pending.drain(..=index);
            }
        }
    }
    pub(crate) fn clear(&self) {
        let mut queues = self.0.queues.lock().unwrap();
        queues.stats.dropped += queues.audio.len() as u64;
        queues.audio.clear();
        queues.probes = None;
    }
    pub(crate) fn stats(&self) -> Stats {
        self.0.queues.lock().unwrap().stats
    }
    pub(crate) fn finish(&self) {
        self.0.queues.lock().unwrap().finishing = true;
        self.0.wake.notify_one();
    }
    pub(crate) fn wait_until(&self, deadline: Instant) {
        drop(
            self.0
                .wake
                .wait_timeout_while(
                    self.0.queues.lock().unwrap(),
                    deadline.saturating_duration_since(Instant::now()),
                    |queues| !queues.done,
                )
                .unwrap(),
        );
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        self.finish();
    }
}
