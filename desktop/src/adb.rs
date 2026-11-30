use std::{
    collections::HashSet,
    io::{self, Read},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

pub(super) fn devices(output: &str) -> HashSet<&str> {
    output
        .lines()
        .skip_while(|line| line.trim() != "List of devices attached")
        .skip(1)
        .filter_map(|line| {
            let (serial, state) = line
                .rsplit_once('\t')
                .or_else(|| line.trim().rsplit_once(char::is_whitespace))?;
            (state.trim() == "device" && !serial.trim().is_empty()).then(|| serial.trim())
        })
        .collect()
}

fn capture(mut pipe: impl Read + Send + 'static) -> Receiver<io::Result<Vec<u8>>> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = pipe.read_to_end(&mut bytes).map(|_| bytes);
        let _ = sender.send(result);
    });
    receiver
}

pub(super) fn output(command: &mut Command) -> io::Result<String> {
    output_with_timeout(command, Duration::from_secs(5))
}

fn output_with_timeout(command: &mut Command, timeout: Duration) -> io::Result<String> {
    let deadline = Instant::now() + timeout;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let timed_out = || {
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "adb {} timed out",
                command
                    .get_args()
                    .map(|arg| arg.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        )
    };
    let stdout = capture(child.stdout.take().unwrap());
    let stderr = capture(child.stderr.take().unwrap());
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(result.err().unwrap_or_else(&timed_out));
            }
        }
    };
    let collect = |pipe: Receiver<io::Result<Vec<u8>>>| {
        pipe.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => timed_out(),
                mpsc::RecvTimeoutError::Disconnected => io::Error::other("adb pipe reader stopped"),
            })?
    };
    let stdout = collect(stdout)?;
    let stderr = collect(stderr)?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "{}: {}",
            status,
            String::from_utf8_lossy(&stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

fn has_reverse(list: &str, endpoint: &str) -> bool {
    list.lines().any(|line| {
        let mut fields = line.split_whitespace().rev();
        fields.next() == Some(endpoint) && fields.next() == Some(endpoint)
    })
}

pub(super) fn watch(adb: PathBuf, port: u16, stop: Receiver<()>) {
    let mut configured = HashSet::<String>::new();
    let endpoint = format!("tcp:{port}");
    loop {
        match output(Command::new(&adb).arg("devices")) {
            Ok(list) => {
                let online = devices(&list);
                configured.retain(|serial| online.contains(serial.as_str()));
                for serial in online {
                    if configured.contains(serial) {
                        match output(Command::new(&adb).args(["-s", serial, "reverse", "--list"])) {
                            Ok(list) if has_reverse(&list, &endpoint) => continue,
                            Ok(_) => {
                                configured.remove(serial);
                            }
                            Err(error) => {
                                log::warn!("adb reverse --list failed serial={serial}: {error}");
                                continue;
                            }
                        }
                    }
                    match output(
                        Command::new(&adb).args(["-s", serial, "reverse", &endpoint, &endpoint]),
                    ) {
                        Ok(_) => {
                            configured.insert(serial.to_owned());
                            log::info!("adb reverse ok serial={serial}");
                        }
                        Err(error) => log::warn!("adb reverse failed serial={serial}: {error}"),
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                log::warn!(
                    "adb not found: {}; continuing without device detection",
                    adb.display()
                );
                return;
            }
            Err(error) => log::warn!("adb devices failed: {error}"),
        }
        if stop.recv_timeout(Duration::from_secs(1))
            != Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_with_spaces() {
        let list = "List of devices attached\r\nadb-phone (2)._adb-tls-connect._tcp\t device  \r\nusb123   device\n";
        assert_eq!(
            devices(list),
            HashSet::from(["adb-phone (2)._adb-tls-connect._tcp", "usb123"])
        );
    }

    #[test]
    fn reverse_rule_requires_both_endpoints() {
        assert!(has_reverse("UsbFfs tcp:47800 tcp:47800\r\n", "tcp:47800"));
        assert!(!has_reverse(
            "UsbFfs tcp:47800 tcp:80\nUsbFfs tcp:80 tcp:47800\n",
            "tcp:47800"
        ));
    }

    #[cfg(unix)]
    #[test]
    fn hung_command_times_out() {
        let error = output_with_timeout(Command::new("sleep").arg("10"), Duration::from_millis(50))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn empty_list() {
        assert!(devices("List of devices attached\n\n").is_empty());
    }

    #[test]
    fn online_devices_only() {
        let list = "* daemon not running; starting now at tcp:5037\r\n* daemon started successfully\r\nList of devices attached\r\na\tdevice\r\nb\toffline\r\nc\tunauthorized\r\nd\tdevice\r\n";
        assert_eq!(devices(list), HashSet::from(["a", "d"]));
    }
}
