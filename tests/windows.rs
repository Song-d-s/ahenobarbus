#![cfg(windows)]

use std::{
    fs,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_aheno");

#[test]
fn heavy_jobs_take_turns() {
    let dir = std::env::temp_dir().join(format!("aheno queue {}", std::process::id()));
    let run = || {
        let mut c = Command::new(BIN);
        c.env("AHENO_HOME", &dir).env_remove("AHENO_JOB").arg("run");
        c
    };

    // The first job reads until we close its input.
    let mut first = run()
        .args(["cmd.exe", "/d", "/c", "echo ready & sort >nul"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(first.stdout.take().unwrap()).read_line(&mut ready).unwrap();
    assert_eq!(ready.trim(), "ready");

    let other = run().args(["--slots", "2", "--", "cmd.exe", "/d", "/c", "echo %AHENO_JOB%"]).output().unwrap();
    assert!(other.status.success());
    assert_eq!(String::from_utf8_lossy(&other.stdout).trim(), "1");

    let mut next = run().args(["--max-wait", "0", "cmd.exe", "/d", "/c", "exit 23"]).stderr(Stdio::piped()).spawn().unwrap();
    let mut notice = String::new();
    BufReader::new(next.stderr.take().unwrap()).read_line(&mut notice).unwrap();
    assert!(notice.starts_with("aheno: waiting"), "{notice}");
    assert!(next.try_wait().unwrap().is_none());
    assert!(first.wait().unwrap().success());
    assert_eq!(next.wait().unwrap().code(), Some(23));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reports_bad_options_and_missing_programs() {
    let status = |args: &[&str]| Command::new(BIN).env("AHENO_JOB", "1").args(args).output().unwrap().status.code();
    assert_eq!(status(&["setup"]), Some(2));
    assert_eq!(status(&["run", "--slots", "many"]), Some(2));
    assert_eq!(status(&["run", "no-such-aheno-program.exe"]), Some(127));
}
