#![cfg(unix)]

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[test]
fn missing_player_fails_before_adb() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_pocketperiphd"))
        .env("PATH", dir.path())
        .args(["--adb", "unused-adb", "measure-aec"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--no-double-talk"));
}

#[test]
fn restores_selected_device_after_set_error_and_termination_signals() {
    let dir = tempfile::tempdir().unwrap();
    let adb = dir.path().join("fake-adb");
    let trace = dir.path().join("calls");
    fs::write(
        &adb,
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$TRACE"
case "$*" in
devices) printf 'List of devices attached\ntest-device\tdevice\n' ;;
*SET_MEDIA_VOLUME*) test "$FAIL_SET" = yes && exit 1; echo 'Broadcast completed: result=-1' ;;
*RESTORE_MEDIA_VOLUME*) echo 'Broadcast completed: result=-1' ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&adb, fs::Permissions::from_mode(0o700)).unwrap();
    for signal in [None, Some("-INT"), Some("-TERM"), Some("-HUP")] {
        fs::write(&trace, "").unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_pocketperiphd"))
            .arg("--adb")
            .arg(&adb)
            .args([
                "--port",
                "0",
                "--name",
                "test",
                "measure-aec",
                "--serial",
                "test-device",
                "--no-double-talk",
            ])
            .env("TRACE", &trace)
            .env("FAIL_SET", if signal.is_some() { "no" } else { "yes" })
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        if let Some(signal) = signal {
            while !fs::read_to_string(&trace)
                .unwrap()
                .contains("SET_MEDIA_VOLUME")
            {
                assert!(Instant::now() < deadline && child.try_wait().unwrap().is_none());
                thread::sleep(Duration::from_millis(10));
            }
            assert!(Command::new("kill")
                .args([signal, &child.id().to_string()])
                .status()
                .unwrap()
                .success());
        }
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("cleanup timed out");
            }
            thread::sleep(Duration::from_millis(10));
        };
        assert!(!status.success());
        let calls = fs::read_to_string(&trace).unwrap();
        assert!(
            calls.lines().last().unwrap().starts_with(
                "-s test-device shell am broadcast -a dev.pocketperiph.action.RESTORE_MEDIA_VOLUME"
            ),
            "{calls}"
        );
    }
}
