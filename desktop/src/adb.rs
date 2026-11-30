use std::{
    collections::{HashMap, HashSet},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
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

const RETRY: Duration = Duration::from_secs(30);
const MAX_RETRY: Duration = Duration::from_secs(600);

struct Attempt {
    next: Instant,
    delay: Duration,
}

struct DockStatus {
    locked: bool,
    needs_start: bool,
    token: u64,
}

impl DockStatus {
    fn parse(data: &str) -> Option<Self> {
        let mut fields = data.split(':');
        let locked = match fields.next()? {
            "locked" => true,
            "enabled" => false,
            _ => return None,
        };
        let link = fields.next()?;
        let recovery: bool = fields.next()?.parse().ok()?;
        let token = fields.next()?.parse().ok()?;
        let needs_start = match link {
            "connected" => false,
            "running" => recovery,
            "stopped" => true,
            _ => return None,
        };
        fields.next().is_none().then_some(Self {
            locked,
            needs_start,
            token,
        })
    }
}

fn auto_start(
    adb: &Path,
    serial: &str,
    active: &AtomicBool,
    attempts: &mut HashMap<String, Attempt>,
    now: Instant,
) -> io::Result<()> {
    let busy = || active.load(Ordering::Acquire);
    if busy()
        || attempts
            .get(serial)
            .is_some_and(|attempt| now < attempt.next)
    {
        return Ok(());
    }
    let attempt = attempts.entry(serial.to_owned()).or_insert(Attempt {
        next: now,
        delay: RETRY,
    });
    attempt.next = now + RETRY;
    let shell = |args: &[&str]| {
        log::info!("adb serial={serial}: shell {}", args.join(" "));
        output(Command::new(adb).args(["-s", serial, "shell"]).args(args))
    };
    let status = || -> io::Result<Option<DockStatus>> {
        let reply = shell(&[
            "am",
            "broadcast",
            "--user",
            "current",
            "-n",
            "dev.pocketperiph/.DockStatusReceiver",
        ])?;
        let (data, _) = reply
            .split_once("data=\"")
            .and_then(|(_, data)| data.split_once('"'))
            .ok_or_else(|| io::Error::other("dock status unavailable"))?;
        if data == "disabled" {
            return Ok(None);
        }
        DockStatus::parse(data)
            .map(Some)
            .ok_or_else(|| io::Error::other("unknown dock status"))
    };
    let Some(before) = status()?.filter(|state| state.needs_start) else {
        attempt.delay = RETRY;
        return Ok(());
    };
    let power = shell(&["dumpsys", "power"])?;
    let off = if power
        .lines()
        .any(|line| line.trim() == "mWakefulness=Awake")
    {
        false
    } else if power.lines().any(|line| {
        matches!(
            line.trim(),
            // Dreaming = screensaver while charging; KEYCODE_WAKEUP ends it.
            "mWakefulness=Asleep" | "mWakefulness=Dozing" | "mWakefulness=Dreaming"
        )
    }) {
        true
    } else {
        return Err(io::Error::other("unknown screen state"));
    };
    if busy() {
        return Ok(());
    }
    shell(&["input", "keyevent", "KEYCODE_WAKEUP"])?;
    let start = || -> io::Result<()> {
        if busy() {
            return Ok(());
        }
        let confirmed = || {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if busy() {
                    return true;
                }
                if let Ok(state) = status() {
                    if state.is_none_or(|state| {
                        !state.needs_start || (state.token != 0 && state.token != before.token)
                    }) {
                        return true;
                    }
                }
                if Instant::now() >= deadline {
                    return false;
                }
                thread::sleep(Duration::from_millis(120));
            }
        };
        // Always try the trampoline first: it shows over the keyguard (setShowWhenLocked), and
        // only a visible start gets an unsilenced microphone. A background FGS start is the
        // fallback when the activity start is not confirmed.
        let activity = shell(&["am", "start", "-n", "dev.pocketperiph/.StartActivity"]);
        if confirmed() {
            return Ok(());
        }
        if let Err(error) = activity {
            log::warn!("adb activity start serial={serial}: {error}");
        }
        if before.locked {
            log::warn!("phone locked: unlock once to start PocketPeriph");
        } else {
            log::warn!(
                "activity start not confirmed serial={serial}; falling back to start-foreground-service"
            );
        }
        if busy() || status()?.is_none_or(|state| !state.needs_start) {
            return Ok(());
        }
        shell(&[
            "am",
            "start-foreground-service",
            "-n",
            "dev.pocketperiph/.ConnectionService",
            "-a",
            "dev.pocketperiph.AUTO_START",
        ])?;
        if confirmed() {
            return Ok(());
        }
        Err(io::Error::other("phone did not confirm foreground start"))
    };
    let result = start();
    if result.is_err() {
        attempt.next = now + attempt.delay;
        attempt.delay = (attempt.delay * 2).min(MAX_RETRY);
    } else {
        attempt.delay = RETRY;
    }
    if off {
        shell(&["input", "keyevent", "KEYCODE_SLEEP"])?;
    }
    result
}

pub(super) fn watch(adb: PathBuf, port: u16, stop: Receiver<()>, active: Arc<AtomicBool>) {
    let mut attempts = HashMap::<String, Attempt>::new();
    let mut configured = HashSet::<String>::new();
    let endpoint = format!("tcp:{port}");
    loop {
        match output(Command::new(&adb).arg("devices")) {
            Ok(list) => {
                let online = devices(&list);
                attempts.retain(|serial, attempt| {
                    online.contains(serial.as_str()) || Instant::now() < attempt.next
                });
                configured.retain(|serial| online.contains(serial.as_str()));
                for serial in online {
                    if configured.contains(serial) {
                        match output(Command::new(&adb).args(["-s", serial, "reverse", "--list"])) {
                            Ok(list) if has_reverse(&list, &endpoint) => {}
                            Ok(_) => {
                                configured.remove(serial);
                            }
                            Err(error) => {
                                log::warn!("adb reverse --list failed serial={serial}: {error}");
                                continue;
                            }
                        }
                    }
                    if !configured.contains(serial) {
                        match output(
                            Command::new(&adb)
                                .args(["-s", serial, "reverse", &endpoint, &endpoint]),
                        ) {
                            Ok(_) => {
                                configured.insert(serial.to_owned());
                                log::info!("adb reverse ok serial={serial}");
                            }
                            Err(error) => {
                                log::warn!("adb reverse failed serial={serial}: {error}");
                                continue;
                            }
                        }
                    }
                    if let Err(error) =
                        auto_start(&adb, serial, &active, &mut attempts, Instant::now())
                    {
                        log::warn!("adb auto-start serial={serial}: {error}");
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

    #[cfg(unix)]
    #[test]
    fn docked_sequence_respects_session_setting_lock_and_per_device_cooldown() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let temp = tempfile::tempdir().unwrap();
        let adb = temp.path().join("adb");
        let log = temp.path().join("commands");
        fs::write(&adb, r##"#!/bin/sh
cd "${0%/*}" || exit 1
serial=$2; shift 3
printf '%s %s\n' "$serial" "$*" >>commands
case "$1 $2" in
 'am broadcast') state=enabled; link=stopped; recovery=false
    case "$serial" in locked|denied) state=locked;; running|connected) link=$serial;; recovery) link=running; recovery=true;; busy-recovery) link=connected; recovery=true;; esac
    data="$state:$link:$recovery:$(cat "$serial" 2>/dev/null || echo 0)"; [ "$serial" = disabled ] && data=disabled
    printf 'Broadcast completed: result=0, data="%s"\n' "$data";;
 'dumpsys power') if [ "$serial" = locked ]; then echo mWakefulness=Awake; elif [ "$serial" = dreaming ]; then echo mWakefulness=Dreaming; else echo mWakefulness=Asleep; fi;;
 'am start'|'am start-foreground-service') [ "$serial" = denied ] && exit 1
    [ "$serial:$2" = ignored:start ] || echo "$(($(cat "$serial" 2>/dev/null || echo 0)+1))" >"$serial";;
esac
"##).unwrap();
        fs::set_permissions(&adb, fs::Permissions::from_mode(0o700)).unwrap();
        let mut attempts = HashMap::new();
        let active = AtomicBool::new(true);
        let now = Instant::now();
        let mut run = |serial, seconds| {
            auto_start(
                &adb,
                serial,
                &active,
                &mut attempts,
                now + Duration::from_secs(seconds),
            )
            .is_ok()
        };
        run("usb", 0);
        assert!(!log.exists());
        active.store(false, Ordering::Release);
        run("usb", 0);
        let commands = fs::read_to_string(&log).unwrap();
        let query = "usb am broadcast --user current -n dev.pocketperiph/.DockStatusReceiver";
        assert_eq!(
            commands.lines().collect::<Vec<_>>(),
            [
                query,
                "usb dumpsys power",
                "usb input keyevent KEYCODE_WAKEUP",
                "usb am start -n dev.pocketperiph/.StartActivity",
                query,
                "usb input keyevent KEYCODE_SLEEP"
            ]
        );
        run("usb", 29);
        assert_eq!(fs::read_to_string(&log).unwrap(), commands);
        assert!(run("locked", 1));
        assert!(run("dreaming", 1));
        assert!(run("recovery", 1));
        for serial in ["disabled", "running", "connected", "busy-recovery"] {
            assert!(run(serial, 1));
            assert_eq!(
                fs::read_to_string(&log)
                    .unwrap()
                    .lines()
                    .filter(|line| line.starts_with(&format!("{serial} ")))
                    .count(),
                1
            );
        }
        assert!(!run("denied", 0));
        let mut seconds = 0;
        for delay in [30, 60, 120, 240, 480, 600, 600] {
            seconds += delay;
            let prior = fs::read_to_string(&log).unwrap();
            assert!(run("denied", seconds - 1));
            assert_eq!(fs::read_to_string(&log).unwrap(), prior);
            assert!(!run("denied", seconds));
        }
        assert!(run("ignored", 1));
        assert!(run("usb", 30));
        let all = fs::read_to_string(log).unwrap();
        // A locked phone still gets the trampoline first (it shows over the keyguard).
        assert!(all.contains("locked am start -n dev.pocketperiph/.StartActivity"));
        assert!(!all.contains("locked am start-foreground-service"));
        // The charging screensaver counts as off: woken, started, put back to sleep.
        assert!(all.contains("dreaming input keyevent KEYCODE_WAKEUP"));
        assert!(all.contains("dreaming am start -n dev.pocketperiph/.StartActivity"));
        assert!(all.contains("dreaming input keyevent KEYCODE_SLEEP"));
        assert!(all.contains("recovery am start -n"));
        let ignored: Vec<_> = all
            .lines()
            .filter(|line| line.starts_with("ignored ") && !line.contains("am broadcast"))
            .collect();
        assert!(ignored[2].contains("am start -n"));
        assert!(ignored[3].contains("am start-foreground-service"));
        assert!(ignored[4].contains("KEYCODE_SLEEP"));
        assert!(!all.contains("locked input keyevent KEYCODE_SLEEP"));
        assert_eq!(
            all.lines()
                .filter(|line| line.starts_with("disabled "))
                .count(),
            1
        );
        assert_eq!(all.matches("usb am start -n").count(), 2);
    }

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
