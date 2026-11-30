use crate::audio::{device::DeviceMicSink, MicSink, FRAME_SAMPLES};
use std::{
    fs::File,
    io::{self, BufReader},
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(super) fn open(name: &str) -> io::Result<DeviceMicSink> {
    if name.trim().is_empty() {
        return Err(io::Error::other("expected a nonempty near-end device name"));
    }
    DeviceMicSink::open(Some(name)).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "near-end output device '{name}' not found; run `pocketperiphd devices` to list outputs"
            ),
        ),
        _ => error,
    })
}

pub(super) struct Player {
    stop: Option<Sender<()>>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl Player {
    pub(super) fn start(name: &str, file: File) -> io::Result<Self> {
        Self::stream(file, open(name)?)
    }

    fn stream(file: File, mut sink: impl MicSink + 'static) -> io::Result<Self> {
        let wav = hound::WavReader::new(BufReader::new(file)).map_err(io::Error::other)?;
        let (stop, cancel) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("near-end-playback".into())
            .spawn(move || {
                let mut samples = wav.into_samples::<i16>();
                let mut deadline = Instant::now();
                loop {
                    let mut frame = [0.; FRAME_SAMPLES];
                    for (sample, value) in frame.iter_mut().zip(&mut samples) {
                        *sample = f32::from(value.map_err(io::Error::other)?) / 32768.;
                    }
                    sink.write_frame(&frame)?;
                    deadline += Duration::from_millis(10);
                    if cancel.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        != Err(RecvTimeoutError::Timeout)
                    {
                        return Ok(());
                    }
                }
            })?;
        Ok(Self {
            stop: Some(stop),
            worker: Some(worker),
        })
    }

    pub(super) fn check(&mut self) -> io::Result<()> {
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            self.worker
                .take()
                .unwrap()
                .join()
                .map_err(|_| io::Error::other("near-end playback thread panicked"))??;
        }
        Ok(())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Frame;

    struct Capture(Sender<Frame>);
    impl MicSink for Capture {
        fn name(&self) -> String {
            "capture".into()
        }
        fn write_frame(&mut self, frame: &Frame) -> io::Result<()> {
            self.0.send(*frame).map_err(io::Error::other)
        }
    }

    #[test]
    fn replays_same_pcm_from_start_and_pads_final_frame() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut wav = hound::WavWriter::new(
            file.as_file(),
            hound::WavSpec {
                channels: 1,
                sample_rate: crate::audio::SAMPLE_RATE,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..FRAME_SAMPLES {
            wav.write_sample(16384i16).unwrap();
        }
        wav.write_sample(-8192i16).unwrap();
        wav.finalize().unwrap();
        for _ in 0..2 {
            let (send, frames) = mpsc::channel();
            let mut player = Player::stream(file.reopen().unwrap(), Capture(send)).unwrap();
            let next = || frames.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(next(), [0.5; FRAME_SAMPLES]);
            let last = next();
            assert_eq!(last[0], -0.25);
            assert_eq!(last[1..], [0.; FRAME_SAMPLES - 1]);
            player.check().unwrap();
        }
    }
}
