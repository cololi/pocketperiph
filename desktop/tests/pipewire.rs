#![cfg(all(target_os = "linux", feature = "pipewire"))]

use pocketperiphd::audio::{pipewire::PipeWireSource, Frame, MicSink, FRAME_SAMPLES, SAMPLE_RATE};
use std::{
    fs,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

fn until(label: &str, deadline: Instant, mut done: impl FnMut() -> bool) {
    loop {
        assert!(Instant::now() <= deadline, "timed out: {label}");
        if done() {
            return;
        }
        thread::sleep(Duration::from_millis(2));
    }
}

fn listed() -> bool {
    let result = Command::new("pactl")
        .args(["list", "short", "sources"])
        .output()
        .unwrap();
    assert!(result.status.success());
    String::from_utf8(result.stdout)
        .unwrap()
        .lines()
        .any(|line| line.split_whitespace().nth(1) == Some("pocketperiph_mic"))
}

struct Recorder(Child);

#[test]
fn capture_virtual_speaker() {
    use pocketperiphd::audio::{pipewire_sink::PipeWireSpeaker, SpeakerSource};
    use std::io::Write;
    use std::process::Stdio;
    if !Command::new("pw-cli")
        .args(["info", "0"])
        .output()
        .is_ok_and(|r| r.status.success())
    {
        assert!(PipeWireSpeaker::new("Probe").is_err());
        return;
    }
    let mut speaker = PipeWireSpeaker::new("PocketPeriph Speaker").unwrap();
    let mut frame = [2.; FRAME_SAMPLES];
    assert!(!speaker.read_frame(&mut frame).unwrap());
    assert_eq!(frame, [2.; FRAME_SAMPLES]);
    let play = |marker| {
        thread::spawn(move || {
            let mut player = Command::new("paplay")
                .args([
                    "--device",
                    "pocketperiph_speaker",
                    "--raw",
                    "--rate",
                    "48000",
                    "--channels",
                    "1",
                    "--format",
                    "s16le",
                    "--latency-msec=30",
                ])
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            let samples: Vec<_> = (0..if marker { 24000 } else { 48000 })
                .flat_map(|index| {
                    let sample = if marker {
                        30000
                    } else {
                        (12000. * (std::f64::consts::TAU * index as f64 / 48.).sin()) as i16
                    };
                    sample.to_le_bytes()
                })
                .collect();
            player.stdin.take().unwrap().write_all(&samples).unwrap();
            assert!(player.wait().unwrap().success());
        })
    };
    let marker = play(true);
    until(
        "marker reaches speaker",
        Instant::now() + Duration::from_secs(3),
        || speaker.read_frame(&mut frame).unwrap() && frame.iter().any(|sample| *sample > 0.65),
    );
    marker.join().unwrap();
    thread::sleep(Duration::from_millis(150));
    let player = play(false);
    let mut good = 0;
    until(
        "50 frames of captured 1 kHz",
        Instant::now() + Duration::from_secs(4),
        || {
            if !speaker.read_frame(&mut frame).unwrap() {
                return false;
            }
            assert!(
                frame.iter().all(|sample| sample.abs() < 0.65),
                "stale player data"
            );
            let (mut real, mut imag, mut energy) = (0., 0., 0.);
            for (index, sample) in frame.iter().enumerate() {
                let (sin, cos) = (std::f64::consts::TAU * index as f64 / 48.).sin_cos();
                let sample = f64::from(*sample);
                real += sample * cos;
                imag += sample * sin;
                energy += sample * sample;
            }
            if energy > 1. && 2. * (real * real + imag * imag) > 0.95 * 480. * energy {
                good += 1;
            }
            good >= 50
        },
    );
    player.join().unwrap();
    speaker.close().unwrap();
}
impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn record_virtual_microphone() {
    if !Command::new("pw-cli")
        .args(["info", "0"])
        .output()
        .is_ok_and(|result| result.status.success())
    {
        assert!(
            PipeWireSource::new("Probe").is_err(),
            "source connected but pw-cli probe failed"
        );
        eprintln!("Skipping recording: no reachable PipeWire daemon");
        return;
    }
    let mut source = PipeWireSource::new("PocketPeriph Microphone").unwrap();
    until(
        "PulseAudio source discovery",
        Instant::now() + Duration::from_secs(5),
        listed,
    );
    assert!(!source.has_consumers());
    for _ in 0..10 {
        source.write_frame(&[0.95; FRAME_SAMPLES]).unwrap();
    }
    let path = std::env::temp_dir().join(format!("pocketperiph-{}.wav", std::process::id()));
    let connect_deadline = Instant::now() + Duration::from_millis(500);
    let mut recorder = Recorder(
        Command::new("pw-record")
            .args([
                "--target",
                "pocketperiph_mic",
                "-P",
                "{ node.dont-fallback = true node.dont-reconnect = true }",
                "--rate",
                "48000",
                "--channels",
                "1",
                "--format",
                "s16",
            ])
            .arg(&path)
            .spawn()
            .unwrap(),
    );
    until("recorder connected", connect_deadline, || {
        source.has_consumers()
    });
    let tone: Frame = std::array::from_fn(|index| {
        0.5 * (std::f32::consts::TAU * 1000.0 * index as f32 / SAMPLE_RATE as f32).sin()
    });
    let start = Instant::now();
    for tick in 1..=200 {
        assert!(source.has_consumers());
        source.write_frame(&tone).unwrap();
        thread::sleep(
            (start + Duration::from_millis(tick * 10)).saturating_duration_since(Instant::now()),
        );
    }
    assert!(Command::new("kill")
        .arg("-INT")
        .arg(recorder.0.id().to_string())
        .status()
        .unwrap()
        .success());
    until(
        "recorder finished",
        Instant::now() + Duration::from_secs(2),
        || recorder.0.try_wait().unwrap().is_some(),
    );
    assert!(matches!(recorder.0.wait().unwrap().code(), Some(0 | 1)));
    until(
        "recorder disconnected",
        Instant::now() + Duration::from_secs(2),
        || !source.has_consumers(),
    );
    drop(source);
    until(
        "virtual source removed",
        Instant::now() + Duration::from_secs(2),
        || !listed(),
    );

    let bytes = fs::read(&path).unwrap();
    fs::remove_file(path).unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    let mut chunks = &bytes[12..];
    let pcm = loop {
        let size = u32::from_le_bytes(chunks[4..8].try_into().unwrap()) as usize;
        if &chunks[..4] == b"data" {
            break &chunks[8..8 + size];
        }
        chunks = &chunks[8 + size.next_multiple_of(2)..];
    };
    let samples: Vec<_> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| f64::from(i16::from_le_bytes(*pair)) / 32768.0)
        .collect();
    assert!(
        samples.len() > SAMPLE_RATE as usize * 3 / 2,
        "short recording"
    );
    assert!(
        samples.iter().all(|s| s.abs() < 0.75),
        "pre-connect marker leaked"
    );
    let length = SAMPLE_RATE as usize;
    let offset = (samples.len() - length) / 2;
    let window = &samples[offset..offset + length];
    let energy = window.iter().map(|s| s * s).sum::<f64>();
    let rms = (energy / length as f64).sqrt();
    assert!(rms > 0.33 * 0.5 / 2f64.sqrt(), "RMS {rms}");
    let gap = window
        .split(|s| s.abs() > 0.001)
        .map(<[_]>::len)
        .max()
        .unwrap_or(0);
    assert!(gap <= 48, "near-zero run: {gap} samples");
    let (mut real, mut imag) = (0.0, 0.0);
    for (index, sample) in window.iter().enumerate() {
        let phase = std::f64::consts::TAU * 1000.0 * index as f64 / length as f64;
        let (sin, cos) = phase.sin_cos();
        real += sample * cos;
        imag += sample * sin;
    }
    let fraction = 2.0 * (real * real + imag * imag) / (length as f64 * energy);
    assert!(fraction >= 0.90, "1 kHz energy fraction: {fraction}");
}

#[test]
#[ignore = "destructive: run only against a disposable PipeWire server"]
fn writes_fail_after_external_removal() {
    let mut removed = PipeWireSource::new("PocketPeriph removal probe").unwrap();
    assert!(Command::new("pw-cli")
        .args(["destroy", "pocketperiph_mic"])
        .status()
        .unwrap()
        .success());
    until(
        "writes detect externally removed node",
        Instant::now() + Duration::from_secs(2),
        || {
            removed
                .write_frame(&[0.0; FRAME_SAMPLES])
                .is_err_and(|error| error.kind() == std::io::ErrorKind::BrokenPipe)
        },
    );
}
