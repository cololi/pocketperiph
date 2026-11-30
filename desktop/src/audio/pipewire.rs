//! Virtual input device. The output stream supplies samples to capture clients;
//! Audio/Source/Virtual (not Stream/Output/Audio) exposes it as a selectable mic.

use super::{Frame, MicSink, FRAME_SAMPLES, SAMPLE_RATE};
use pipewire::{self as pw, properties::properties, proxy::ProxyT, spa, stream::StreamState};
use std::{
    cell::{Cell, RefCell},
    collections::{HashSet, VecDeque},
    io,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const CAPACITY: usize = FRAME_SAMPLES * 10;
type Ring = Arc<Mutex<VecDeque<f32>>>;

pub struct PipeWireSource {
    description: String,
    ring: Ring,
    streaming: Arc<AtomicBool>,
    stop: pw::channel::Sender<()>,
    worker: Option<JoinHandle<()>>,
}

impl PipeWireSource {
    pub fn new(description: &str) -> io::Result<Self> {
        if description.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "NUL in description",
            ));
        }
        let ring = Arc::new(Mutex::new(VecDeque::with_capacity(CAPACITY)));
        let streaming = Arc::new(AtomicBool::new(false));
        let (stop, receiver) = pw::channel::channel();
        let (ready, startup) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("pocketperiph-pw".into())
            .spawn({
                let ring = ring.clone();
                let streaming = streaming.clone();
                let description = description.to_owned();
                move || {
                    if let Err(error) = run(
                        &description,
                        ring,
                        streaming.clone(),
                        receiver,
                        ready.clone(),
                    ) {
                        let _ = ready.send(Err(io::Error::other(error.to_string())));
                    }
                    streaming.store(false, Ordering::Relaxed);
                }
            })?;
        let source = Self {
            description: description.into(),
            ring,
            streaming,
            stop,
            worker: Some(worker),
        };
        startup
            .recv_timeout(Duration::from_secs(5))
            .map_err(io::Error::other)??;
        Ok(source)
    }
}

fn run(
    description: &str,
    ring: Ring,
    streaming: Arc<AtomicBool>,
    stop: pw::channel::Receiver<()>,
    ready: mpsc::Sender<io::Result<()>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let quit = mainloop.clone();
    let _stop = stop.attach(mainloop.loop_(), move |_| quit.quit());
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let microphone = core.create_object::<pw::node::Node>(
        "adapter",
        &properties! {
                "factory.name" => "support.null-audio-sink",
                "media.class" => "Audio/Source/Virtual",
                "node.name" => "pocketperiph_mic",
                "node.description" => description,
                "media.type" => "Audio",
                "media.category" => "Capture",
                "node.latency" => "480/48000",
                "audio.position" => "[ MONO ]",
                "audio.rate" => "48000",
                "audio.format" => "F32LE",
                "adapter.auto-port-config" => "{ mode = dsp monitor = true position = preserve }",
        },
    )?;
    let mic_proxy_id = microphone.upcast_ref().id();
    let link_proxy_id = Rc::new(Cell::new(None));
    let initialized = Rc::new(Cell::new(false));
    let fatal = {
        let quit = mainloop.clone();
        let failure = ready.clone();
        move |message: String| {
            let _ = failure.send(Err(io::Error::other(message)));
            quit.quit();
        }
    };
    let _core_listener = core
        .add_listener_local()
        .error({
            let initialized = initialized.clone();
            let link = link_proxy_id.clone();
            let fatal = fatal.clone();
            move |id, _, result, message| {
                if !initialized.get()
                    || id == mic_proxy_id
                    || Some(id) == link.get()
                    || (id == pw::core::PW_ID_CORE
                        && io::Error::from_raw_os_error(-result).kind()
                            == io::ErrorKind::BrokenPipe)
                {
                    fatal(format!("PipeWire proxy {id}: {message}"));
                }
            }
        })
        .register();
    let mic_id = Rc::new(Cell::new(None));
    let bound_id = mic_id.clone();
    let _bound = microphone
        .upcast_ref()
        .add_listener_local()
        .bound(move |id| bound_id.set(Some(id)))
        .removed({
            let fatal = fatal.clone();
            move || fatal("microphone removed".into())
        })
        .register();
    let stream = pw::stream::StreamRc::new(
        core.clone(),
        "PocketPeriph feed",
        properties! {
            "media.type" => "Audio",
            "media.category" => "Playback",
            "node.name" => "pocketperiph_feed",
            "node.latency" => "480/48000",
            "node.passive" => "true",
            "adapter.auto-port-config" => "{ mode = dsp position = preserve }",
        },
    )?;
    let registry = core.get_registry()?;
    let link_core = core.clone();
    let feed_stream = stream.clone();
    let ports = Rc::new(RefCell::new(FeedPorts::default()));
    let readers = Rc::new(RefCell::new(HashSet::new()));
    let departing = readers.clone();
    let active = streaming.clone();
    let idle = streaming.clone();
    let reset = Arc::new(AtomicBool::new(true));
    let restart = reset.clone();
    let retired_link = link_proxy_id.clone();
    let removed = ports.clone();
    let connected = ready.clone();
    let _ports = registry
        .add_listener_local()
        .global(move |global| {
            if global.type_ == pw::types::ObjectType::Link {
                let output = global
                    .props
                    .and_then(|p| p.get("link.output.node"))
                    .and_then(|id| id.parse::<u32>().ok());
                if output.is_some() && output == mic_id.get() {
                    let mut readers = readers.borrow_mut();
                    if readers.is_empty() {
                        restart.store(true, Ordering::Release);
                    }
                    readers.insert(global.id);
                    active.store(true, Ordering::Release);
                }
                return;
            }
            if global.type_ != pw::types::ObjectType::Port {
                return;
            }
            let Some(props) = global.props else { return };
            let Some(node) = props.get("node.id").and_then(|id| id.parse::<u32>().ok()) else {
                return;
            };
            let mut ports = ports.borrow_mut();
            match props.get("port.direction") {
                Some("in") if Some(node) == mic_id.get() => ports.input = Some(global.id),
                Some("out") if node == feed_stream.node_id() => ports.output = Some(global.id),
                _ => return,
            }
            if let (Some(input), Some(output), None) = (ports.input, ports.output, &ports.link) {
                let link = link_core.create_object::<pw::link::Link>(
                    "link-factory",
                    &properties! {
                        "link.output.port" => output.to_string(),
                        "link.input.port" => input.to_string(),
                        "link.passive" => "true",
                    },
                );
                match link {
                    Ok(link) => {
                        link_proxy_id.set(Some(link.upcast_ref().id()));
                        let initialized = initialized.clone();
                        let sender = connected.clone();
                        let listener = link
                            .upcast_ref()
                            .add_listener_local()
                            .bound(move |_| {
                                if !initialized.replace(true) {
                                    let _ = sender.send(Ok(()));
                                }
                            })
                            .register();
                        ports.link = Some((listener, link));
                    }
                    Err(error) => {
                        fatal(error.to_string());
                    }
                }
            }
        })
        .global_remove(move |id| {
            let mut readers = departing.borrow_mut();
            if readers.remove(&id) && readers.is_empty() {
                idle.store(false, Ordering::Release);
            }
            let mut ports = removed.borrow_mut();
            if ports.input == Some(id) || ports.output == Some(id) {
                retired_link.set(None);
            }
            if ports.input == Some(id) {
                ports.input = None;
                ports.link = None;
            }
            if ports.output == Some(id) {
                ports.output = None;
                ports.link = None;
            }
        })
        .register();
    let quit = mainloop.clone();
    let mut priming = true;
    let stream_reset = reset.clone();
    let _state_listener = stream
        .add_local_listener::<()>()
        .state_changed(move |_, _, _, state| {
            if state == StreamState::Streaming {
                stream_reset.store(true, Ordering::Release);
            }
            if matches!(state, StreamState::Error(_) | StreamState::Unconnected) {
                let _ = ready.send(Err(io::Error::other(format!("stream {state:?}"))));
                quit.quit();
            }
        })
        .register()?;
    let _process_listener = stream
        .add_local_listener_with_user_data(ring)
        .process(move |stream, ring| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let requested = buffer.requested() as usize;
            let Some(data) = buffer.datas_mut().first_mut() else {
                return;
            };
            let mut bytes = 0;
            if let Some(samples) = data.data() {
                let frames = if requested == 0 {
                    FRAME_SAMPLES
                } else {
                    requested
                };
                bytes = frames.min(samples.len() / 4) * 4;
                let output = &mut samples[..bytes];
                output.fill(0);
                if let Ok(mut queue) = ring.lock() {
                    if reset.swap(false, Ordering::AcqRel) {
                        queue.clear();
                        priming = true;
                    }
                    let target = bytes / 4 + 2 * FRAME_SAMPLES;
                    if queue.len() >= target.min(CAPACITY) {
                        priming = false;
                    }
                    let discard = queue
                        .len()
                        .saturating_sub(target)
                        .next_multiple_of(FRAME_SAMPLES);
                    queue.drain(..discard);
                    if streaming.load(Ordering::Acquire) && !priming {
                        let count = queue.len().min(bytes / 4);
                        for (dest, sample) in output
                            .as_chunks_mut::<4>()
                            .0
                            .iter_mut()
                            .zip(queue.drain(..count))
                        {
                            *dest = sample.to_le_bytes();
                        }
                    }
                }
            }
            let chunk = data.chunk_mut();
            *chunk.offset_mut() = 0;
            *chunk.stride_mut() = 4;
            *chunk.size_mut() = bytes as u32;
        })
        .register()?;
    connect_audio(&stream, spa::utils::Direction::Output)?;
    mainloop.run();
    stream.disconnect()?;
    Ok(())
}

pub(super) fn connect_audio(
    stream: &pw::stream::StreamRc,
    direction: spa::utils::Direction,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut audio = spa::param::audio::AudioInfoRaw::new();
    audio.set_format(spa::param::audio::AudioFormat::F32LE);
    audio.set_rate(SAMPLE_RATE);
    audio.set_channels(1);
    let mut position = [0; spa::param::audio::MAX_CHANNELS];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_MONO;
    audio.set_position(position);
    let format = spa::pod::Value::Object(spa::pod::Object {
        type_: spa::sys::SPA_TYPE_OBJECT_Format,
        id: spa::sys::SPA_PARAM_EnumFormat,
        properties: audio.into(),
    });
    let bytes =
        spa::pod::serialize::PodSerializer::serialize(io::Cursor::new(Vec::new()), &format)?
            .0
            .into_inner();
    stream.connect(
        direction,
        None,
        pw::stream::StreamFlags::MAP_BUFFERS | pw::stream::StreamFlags::RT_PROCESS,
        &mut [spa::pod::Pod::from_bytes(&bytes).ok_or("invalid audio format")?],
    )?;
    Ok(())
}

#[derive(Default)]
struct FeedPorts {
    input: Option<u32>,
    output: Option<u32>,
    link: Option<(pw::proxy::ProxyListener, pw::link::Link)>,
}

impl MicSink for PipeWireSource {
    fn name(&self) -> String {
        format!("pipewire:{}", self.description)
    }
    fn write_frame(&mut self, frame: &Frame) -> io::Result<()> {
        if self.worker.as_ref().is_none_or(JoinHandle::is_finished) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "PipeWire source closed",
            ));
        }
        let mut queue = self
            .ring
            .lock()
            .map_err(|_| io::Error::other("audio queue poisoned"))?;
        if !self.streaming.load(Ordering::Acquire) {
            return Ok(());
        }
        let discard = (queue.len() + FRAME_SAMPLES).saturating_sub(CAPACITY);
        queue.drain(..discard);
        queue.extend(frame);
        Ok(())
    }
    fn has_consumers(&self) -> bool {
        self.streaming.load(Ordering::Relaxed)
    }
    fn close(&mut self) -> io::Result<()> {
        if let Some(worker) = self.worker.take() {
            let _ = self.stop.send(());
            worker
                .join()
                .map_err(|_| io::Error::other("PipeWire worker panicked"))?;
        }
        Ok(())
    }
}

impl Drop for PipeWireSource {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
