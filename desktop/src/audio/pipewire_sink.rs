use super::{Frame, SpeakerSource, FRAME_SAMPLES};
use crossbeam_queue::ArrayQueue;
use pipewire::{self as pw, properties::properties, stream::StreamState};
use std::{
    io,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const CAPACITY: usize = 10 * FRAME_SAMPLES;
struct Ring {
    samples: ArrayQueue<f32>,
    quantum: AtomicUsize,
}
impl Ring {
    fn clear(&self) {
        for _ in 0..self.samples.len() {
            self.samples.pop();
        }
    }
}

pub struct PipeWireSpeaker {
    description: String,
    ring: Arc<Ring>,
    stop: pw::channel::Sender<()>,
    worker: Option<JoinHandle<()>>,
}

impl PipeWireSpeaker {
    pub fn new(description: &str) -> io::Result<Self> {
        if description.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "NUL in description",
            ));
        }
        let (stop, receiver) = pw::channel::channel();
        let (ready, startup) = mpsc::channel();
        let ring = Arc::new(Ring {
            samples: ArrayQueue::new(CAPACITY),
            quantum: AtomicUsize::new(0),
        });
        let worker = thread::Builder::new()
            .name("pocketperiph-pw-speaker".into())
            .spawn({
                let description = description.to_owned();
                let ring = ring.clone();
                move || {
                    if let Err(error) = run(&description, ring, receiver, ready.clone()) {
                        let _ = ready.send(Err(io::Error::other(error.to_string())));
                    }
                }
            })?;
        let speaker = Self {
            description: description.into(),
            ring,
            stop,
            worker: Some(worker),
        };
        startup
            .recv_timeout(Duration::from_secs(5))
            .map_err(io::Error::other)??;
        Ok(speaker)
    }
    pub(crate) fn clear(&self) {
        self.ring.clear();
    }
    pub(crate) fn dead(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

fn run(
    description: &str,
    ring: Arc<Ring>,
    stop: pw::channel::Receiver<()>,
    ready: mpsc::Sender<io::Result<()>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let quit = mainloop.clone();
    let _stop = stop.attach(mainloop.loop_(), move |_| quit.quit());
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let fail = {
        let quit = mainloop.clone();
        let ready = ready.clone();
        move |message: String| {
            let _ = ready.send(Err(io::Error::other(message)));
            quit.quit();
        }
    };
    let fatal = fail.clone();
    let _errors = core
        .add_listener_local()
        .error(move |id, _, _, message| fatal(format!("PipeWire proxy {id}: {message}")))
        .register();
    let stream = pw::stream::StreamRc::new(
        core.clone(),
        description,
        properties! {
            "media.class" => "Audio/Sink", "node.name" => "pocketperiph_speaker", "node.description" => description,
            "node.virtual" => "true", "audio.position" => "[ MONO ]", "node.latency" => "480/48000",
            "adapter.auto-port-config" => "{ mode = dsp position = preserve }",
        },
    )?;
    let state_ring = ring.clone();
    let _state = stream
        .add_local_listener::<()>()
        .state_changed(move |_, _, _, state| {
            state_ring.clear();
            if matches!(state, StreamState::Unconnected | StreamState::Error(_)) {
                fail(format!("speaker stream {state:?}"));
            }
        })
        .register()?;
    let registry = core.get_registry()?;
    let sink = stream.clone();
    let _ports = registry
        .add_listener_local()
        .global(move |global| {
            if global.type_ == pw::types::ObjectType::Port
                && global.props.is_some_and(|props| {
                    props.get("node.id").and_then(|id| id.parse::<u32>().ok())
                        == Some(sink.node_id())
                        && props.get("port.direction") == Some("in")
                })
            {
                let _ = ready.send(Ok(()));
            }
        })
        .register();
    let _process = stream
        .add_local_listener_with_user_data(ring)
        .process(|stream, ring| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let Some(data) = buffer.datas_mut().first_mut() else {
                return;
            };
            let offset = data.chunk().offset() as usize;
            let size = data.chunk().size() as usize;
            let Some(bytes) = data
                .data()
                .and_then(|bytes| bytes.get(offset..offset.saturating_add(size)))
            else {
                return;
            };
            let samples = bytes.as_chunks::<4>().0;
            ring.quantum.store(samples.len(), Ordering::Relaxed);
            for bytes in &samples[samples.len().saturating_sub(CAPACITY)..] {
                ring.samples.force_push(f32::from_le_bytes(*bytes));
            }
        })
        .register()?;
    super::pipewire::connect_audio(&stream, pw::spa::utils::Direction::Input)?;
    mainloop.run();
    stream.disconnect()?;
    Ok(())
}

impl SpeakerSource for PipeWireSpeaker {
    fn name(&self) -> String {
        format!("pipewire:{}", self.description)
    }
    fn read_frame(&mut self, frame: &mut Frame) -> io::Result<bool> {
        if self.dead() {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "PipeWire speaker closed",
            ));
        }
        let queue = &self.ring.samples;
        let target = 3 * FRAME_SAMPLES + self.ring.quantum.load(Ordering::Relaxed);
        let discard = queue.len().saturating_sub(target).div_ceil(FRAME_SAMPLES);
        for _ in 0..discard * FRAME_SAMPLES {
            queue.pop();
        }
        if queue.len() < FRAME_SAMPLES {
            return Ok(false);
        }
        let mut captured = [0.; FRAME_SAMPLES];
        for dest in &mut captured {
            let Some(sample) = queue.pop() else {
                return Ok(false);
            };
            *dest = sample;
        }
        *frame = captured;
        Ok(true)
    }
    fn close(&mut self) -> io::Result<()> {
        if let Some(worker) = self.worker.take() {
            let _ = self.stop.send(());
            worker
                .join()
                .map_err(|_| io::Error::other("PipeWire speaker worker panicked"))?;
        }
        Ok(())
    }
}

impl Drop for PipeWireSpeaker {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "needs a disposable PipeWire server"]
    fn clear_removes_buffered_marker() {
        let mut speaker = PipeWireSpeaker::new("Flush test").unwrap();
        for _ in 0..(3 * FRAME_SAMPLES) {
            speaker.ring.samples.force_push(0.9);
        }
        let mut frame = [0.; FRAME_SAMPLES];
        assert!(speaker.read_frame(&mut frame).unwrap());
        assert_eq!(frame, [0.9; FRAME_SAMPLES]);
        speaker.clear();
        assert!(!speaker.read_frame(&mut frame).unwrap());
        for _ in 0..FRAME_SAMPLES {
            speaker.ring.samples.force_push(0.25);
        }
        assert!(speaker.read_frame(&mut frame).unwrap());
        assert_eq!(frame, [0.25; FRAME_SAMPLES]);
    }
}
