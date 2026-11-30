use std::{error::Error, path::PathBuf, sync::atomic::Ordering, sync::Arc};

use clap::Parser;
use pocketperiph_proto::DEFAULT_USB_PORT;
use pocketperiphd::Server;

#[derive(Parser)]
#[command(version, about = "PocketPeriph desktop daemon")]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
    #[arg(long, default_value_t = 47810)]
    wifi_port: u16,
    #[arg(long)]
    no_wifi: bool,
    #[arg(long, default_value_t = DEFAULT_USB_PORT)]
    port: u16,
    #[arg(long)]
    adb: Option<PathBuf>,
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    no_adb: bool,
    #[arg(long)]
    exit_after_pongs: Option<u64>,
    #[arg(long, value_name = "none|wav:PATH|pipewire|device[:NAME]")]
    mic_sink: Option<String>,
    #[arg(long, value_name = "none|tone:HZ|wav:PATH|pipewire|device[:NAME]")]
    speaker_source: Option<String>,
    #[arg(long)]
    exit_after_mic_seconds: Option<u64>,
}

#[derive(clap::Subcommand)]
enum Command {
    Latency {
        #[arg(long)]
        serial: Option<String>,
    },
    MeasureAec {
        #[command(flatten)]
        options: pocketperiphd::measure::Options,
        /// Play the near-end stimulus through this macOS output device.
        #[arg(long, value_name = "NAME")]
        near_end_device: Option<String>,
        #[arg(long, conflicts_with = "double_talk")]
        no_double_talk: bool,
    },
    Devices,
    Pair,
    Paired,
    Unpair {
        phone: String,
    },
}

fn default_name() -> std::io::Result<String> {
    #[cfg(target_os = "macos")]
    if let Ok(output) = std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
    {
        let name = String::from_utf8_lossy(&output.stdout);
        if output.status.success() && !name.trim().is_empty() {
            return Ok(name.trim().to_owned());
        }
    }
    #[cfg(windows)]
    if let Ok(name) = std::env::var("COMPUTERNAME") {
        if !name.trim().is_empty() {
            return Ok(name);
        }
    }
    Ok(hostname::get()?.to_string_lossy().into_owned())
}

fn main() -> Result<(), Box<dyn Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = Args::parse();
    if let Some(command) = args.command {
        use pocketperiphd::wifi;
        match command {
            Command::Latency { serial } => {
                let name = args.name.unwrap_or(default_name()?);
                let wifi = if args.no_wifi {
                    None
                } else {
                    Some(wifi::Wifi::bind(args.wifi_port, &name)?)
                };
                let mut server = Server::bind(args.port, name, None, None)?.with_wifi(wifi);
                if let Some(spec) = args.mic_sink {
                    server = server.with_mic_sink(&spec, None)?;
                }
                if let Some(spec) = args.speaker_source {
                    server = server.with_speaker_source(Some(&spec))?;
                }
                let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let signal = stop.clone();
                ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
                let adb = args
                    .adb
                    .or_else(|| std::env::var_os("ADB").map(Into::into))
                    .unwrap_or_else(|| "adb".into());
                return Ok(pocketperiphd::latency::command(
                    server,
                    &adb,
                    serial,
                    !args.no_adb,
                    stop,
                )?);
            }
            Command::MeasureAec {
                mut options,
                near_end_device,
                no_double_talk,
            } => {
                options.double_talk &= !no_double_talk;
                let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let signal = stop.clone();
                ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
                let adb = args
                    .adb
                    .or_else(|| std::env::var_os("ADB").map(Into::into))
                    .unwrap_or_else(|| "adb".into());
                return Ok(pocketperiphd::measure::command(
                    options,
                    near_end_device.as_deref(),
                    &adb,
                    args.name.unwrap_or(default_name()?),
                    args.port,
                    stop,
                )?);
            }
            Command::Devices => {
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                {
                    pocketperiphd::audio::device::list_devices()
                }
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                {
                    println!("Device backends are available on macOS and Windows; on Linux use PipeWire.");
                    Ok(())
                }
            }
            Command::Pair => wifi::command("pair", ""),
            Command::Paired => wifi::command("paired", ""),
            Command::Unpair { phone } => wifi::command("unpair", &phone),
        }?;
        return Ok(());
    }
    let name = match args.name {
        Some(name) => name,
        None => default_name()?,
    };
    let adb = (!args.no_adb).then(|| {
        args.adb
            .or_else(|| std::env::var_os("ADB").map(Into::into))
            .unwrap_or_else(|| "adb".into())
    });
    let shutdown = Arc::default();
    let wifi = if args.no_wifi {
        None
    } else {
        Some(pocketperiphd::wifi::Wifi::bind(args.wifi_port, &name)?)
    };
    let server = Server::bind(args.port, name, adb, args.exit_after_pongs)?.with_wifi(wifi);
    let server = match args.mic_sink {
        Some(spec) => server.with_mic_sink(&spec, args.exit_after_mic_seconds)?,
        None => server.with_default_mic_sink(args.exit_after_mic_seconds)?,
    };
    let signal: Arc<std::sync::atomic::AtomicBool> = Arc::clone(&shutdown);
    let server = server.with_speaker_source(args.speaker_source.as_deref())?;
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
    server.run(shutdown)?;
    Ok(())
}
