use crate::{adb, audio, mic, speaker, Server, Session};
use std::{
    collections::HashMap,
    io,
    path::Path,
    process::Command,
    sync::{atomic::AtomicBool, Arc, Mutex},
};

#[derive(Default, Clone)]
pub(crate) struct Probe(Arc<Mutex<Snapshot>>);

#[derive(Default)]
struct Snapshot {
    sync: Option<(u64, f64)>,
    writer: Option<u64>,
    mic: Option<mic::Sample>,
    mic_us: Option<f64>,
}

impl Probe {
    pub(super) fn finish(&self, server: &Server, session: &Session) {
        let mic = server
            .mic
            .as_ref()
            .and_then(|mic| *mic.sample.lock().unwrap());
        let mic_us = mic.and_then(|mic| mic.played).zip(session.sync).map(
            |((time, capture), (_, offset))| {
                (time - server.start).as_secs_f64() * 1e6 - capture as f64 + offset
            },
        );
        *self.0.lock().unwrap() = Snapshot {
            sync: session.sync,
            writer: session.writer.stats().writer_us,
            mic,
            mic_us,
        };
    }
}

struct Silent;
impl audio::SpeakerSource for Silent {
    fn name(&self) -> String {
        "latency:silence".into()
    }
    fn read_frame(&mut self, frame: &mut audio::Frame) -> io::Result<bool> {
        frame.fill(0.);
        Ok(true)
    }
}
impl audio::MicSink for Silent {
    fn name(&self) -> String {
        "latency:discard".into()
    }
    fn write_frame(&mut self, _: &audio::Frame) -> io::Result<()> {
        Ok(())
    }
}

fn phone_fields<'a>(logs: &'a str, name: &str) -> io::Result<HashMap<&'a str, &'a str>> {
    let mut found = false;
    let mut fields = HashMap::new();
    let mut active = false;
    for line in logs.lines() {
        if line.starts_with("link transport=") {
            active = line
                .split_once(" peer=")
                .is_some_and(|(_, peer)| peer == name);
            if active {
                found = true;
                fields.clear();
                fields.insert(
                    "transport",
                    line.split_whitespace()
                        .nth(1)
                        .unwrap()
                        .trim_start_matches("transport="),
                );
            }
        } else if active && (line.starts_with("latency mic ") || line.starts_with("speaker stats "))
        {
            fields.extend(
                line.split_whitespace()
                    .filter_map(|field| field.split_once('=')),
            );
        }
    }
    if !found {
        return Err(io::Error::other(
            "no logcat handshake for this run; check the adb device and app version",
        ));
    }
    Ok(fields)
}

pub fn command(
    mut server: Server,
    adb_path: &Path,
    serial: Option<String>,
    reverse: bool,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    let list = adb::output(Command::new(adb_path).arg("devices"))?;
    let devices = adb::devices(&list);
    let serial = serial
        .as_deref()
        .filter(|id| devices.contains(*id))
        .or_else(|| {
            (serial.is_none() && devices.len() == 1).then(|| *devices.iter().next().unwrap())
        })
        .ok_or_else(|| {
            io::Error::other("select one connected adb device with latency --serial SERIAL")
        })?;
    let run = |args: &[&str]| adb::output(Command::new(adb_path).args(["-s", serial]).args(args));
    if reverse {
        run(&["reverse", "tcp:47800", &format!("tcp:{}", server.port()?)])?;
    }
    let name = format!(
        "latency-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_micros()
    );
    server.name.clone_from(&name);
    server.adb = None;
    server.exit_after_pongs = Some(10);
    let probe = Probe::default();
    server.latency = Some(probe.clone());
    if server.mic.is_none() {
        server.mic = Some(mic::Mic::new(Box::new(Silent), None));
    }
    if server.speaker.is_none() {
        server.speaker = Some(Arc::new(Mutex::new(speaker::Device::Test(Box::new(
            Silent,
        )))));
    }
    if server.run(stop)? != 10 {
        return Err(io::Error::other("latency run interrupted"));
    }
    let logs = run(&["logcat", "-d", "-v", "raw", "-s", "PocketPeriph:I"])?;
    let phone = phone_fields(&logs, &name)?;
    let snapshot = probe.0.lock().unwrap();
    let row = |stage, value: Option<f64>| {
        println!(
            "{stage:<44} {}",
            value.map_or_else(|| "unavailable".into(), |n| format!("{n:.3}"))
        )
    };
    println!("Transport: {} (adb device {serial})", phone["transport"]);
    println!("{:<44} Value", "Stage");
    row(
        "Desktop speaker read to socket (ms)",
        snapshot.writer.map(|v| v as f64 / 1000.),
    );
    for (label, field, scale) in [
        ("Phone speaker jitter depth (ms)", "buffer_ms", 1.),
        ("AudioTrack queued (frames)", "queued_frames", 1.),
        ("AudioTrack buffer (frames)", "buffer_frames", 1.),
        ("AudioTrack burst (frames)", "burst_frames", 1.),
        ("AudioTrack underruns (count)", "underruns", 1.),
        ("AudioRecord read (frames)", "read_frames", 1.),
        ("AudioRecord blocking read (ms)", "read_us", 0.001),
        ("Capture to read (ms)", "capture_read_us", 0.001),
        ("Mic processing (ms)", "process_us", 0.001),
        ("Mic encoder (ms)", "encode_us", 0.001),
        ("Mic enqueue to socket (ms)", "send_us", 0.001),
    ] {
        row(
            label,
            phone
                .get(field)
                .and_then(|v| v.parse::<f64>().ok())
                .map(|v| v * scale),
        );
    }
    row(
        "Desktop mic jitter depth (ms)",
        snapshot.mic.map(|s| s.depth_ms as f64),
    );
    row(
        "Desktop playout deadline offset (ms)",
        snapshot.mic.map(|s| s.offset_us as f64 / 1000.),
    );
    row(
        "Best clock-sync RTT (ms)",
        snapshot.sync.map(|s| s.0 as f64 / 1000.),
    );
    row(
        "Estimated mic capture to playout (ms)",
        snapshot.mic_us.map(|v| v / 1000.),
    );
    row(
        "Estimated speaker source to output (ms)",
        phone
            .get("receive_to_output_us")
            .and_then(|v| v.parse::<f64>().ok())
            .zip(snapshot.sync)
            .zip(snapshot.writer)
            .map(|((residence, (rtt, _)), writer)| {
                (residence + rtt as f64 / 2. + writer as f64) / 1000.
            }),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn takes_only_latest_matching_session() {
        let logs = "latency mic send_us=100\nlink transport=wifi peer=run\nspeaker stats burst_frames=1\nlink transport=usb peer=run\nlatency mic read_us=12\nlatency mic send_us=unknown\nlink transport=usb peer=else\nlatency mic read_us=400";
        let fields = phone_fields(logs, "run").unwrap();
        assert_eq!(fields["transport"], "usb");
        assert_eq!(fields["read_us"], "12");
        assert_eq!(fields["send_us"], "unknown");
        assert!(!fields.contains_key("burst_frames"));
        assert!(phone_fields(logs, "absent").is_err());
    }
}
