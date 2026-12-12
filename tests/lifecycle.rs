/* SPDX-License-Identifier: GPL-3.0-or-later */
/*! Client command exit status and socket cleanup tests without a compositor. */
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let mut random = [0u8; 8];
        getrandom::getrandom(&mut random).unwrap();
        /* Keep derived Unix socket paths below Darwin's path length limit. */
        let path = PathBuf::from(format!(
            "/tmp/waypipe-lifecycle-{}-{:016x}",
            std::process::id(),
            u64::from_ne_bytes(random)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn helper(&self, body: &str) -> PathBuf {
        let path = self.0.join("ssh");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_fake_ssh(test_dir: &TestDir, helper: &Path, expected_exit: i32) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_waypipe"))
        .env_remove("WAYLAND_SOCKET")
        .env("WAYLAND_DISPLAY", "wayland-lifecycle-test")
        .arg("--compress=none")
        .arg("--ssh-bin")
        .arg(helper)
        .arg("--socket")
        .arg(test_dir.0.join("channel"))
        .args(["ssh", "audit", "true"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let output = child.wait_with_output().unwrap();
            panic!(
                "fake SSH lifecycle timed out: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(expected_exit),
        "fake SSH exit status was not preserved: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "fake SSH lifecycle reported an error: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    for entry in fs::read_dir(&test_dir.0).unwrap() {
        assert!(
            !entry
                .unwrap()
                .file_name()
                .as_encoded_bytes()
                .starts_with(b"channel"),
            "client socket was not cleaned up"
        );
    }
}

#[test]
fn fake_ssh_success_preserves_zero_exit() {
    let test_dir = TestDir::new();
    check_fake_ssh(&test_dir, Path::new("/usr/bin/true"), 0);
}

#[test]
fn fake_ssh_failure_preserves_nonzero_exit() {
    let test_dir = TestDir::new();
    check_fake_ssh(&test_dir, Path::new("/usr/bin/false"), 1);
}

#[test]
fn fake_ssh_preserves_arbitrary_exit_code() {
    let test_dir = TestDir::new();
    for code in [37, 255] {
        let helper = test_dir.helper(&format!("exit {code}"));
        check_fake_ssh(&test_dir, &helper, code);
    }
}

#[test]
fn fake_ssh_preserves_signal_exit() {
    let test_dir = TestDir::new();
    let helper = test_dir.helper("kill -TERM $$");
    check_fake_ssh(
        &test_dir,
        &helper,
        128 + nix::sys::signal::Signal::SIGTERM as i32,
    );
}
