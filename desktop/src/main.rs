use std::{error::Error, path::PathBuf, sync::atomic::Ordering, sync::Arc};

use clap::Parser;
use pocketperiph_proto::DEFAULT_USB_PORT;
use pocketperiphd::Server;

#[derive(Parser)]
#[command(version, about = "PocketPeriph desktop daemon")]
struct Args {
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
    #[arg(long, value_name = "none|wav:PATH|pipewire")]
    mic_sink: Option<String>,
    #[arg(long)]
    exit_after_mic_seconds: Option<u64>,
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
    let server = Server::bind(args.port, name, adb, args.exit_after_pongs)?;
    let server = match args.mic_sink {
        Some(spec) => server.with_mic_sink(&spec, args.exit_after_mic_seconds)?,
        None => server.with_default_mic_sink(args.exit_after_mic_seconds)?,
    };
    let signal: Arc<std::sync::atomic::AtomicBool> = Arc::clone(&shutdown);
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
    server.run(shutdown)?;
    Ok(())
}
