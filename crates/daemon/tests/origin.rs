//! R0 A29 probes only. No protocol field, environment variable or client
//! assertion authorizes a peer. A local membership miss never means Owner.
#![cfg(any(windows, target_os = "linux", target_os = "macos"))]

use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

#[cfg(windows)]
#[path = "origin/windows.rs"]
mod platform;
#[cfg(unix)]
#[path = "origin/unix.rs"]
mod platform;

const DEADLINE: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq, Eq)]
enum Principal {
    Terminal(&'static str),
    Unknown,
    Owner,
}

fn classify(origin: Option<&'static str>, verified_external: bool) -> Principal {
    match (origin, verified_external) {
        (Some(id), false) => Principal::Terminal(id),
        (None, true) => Principal::Owner,
        // Conflicting evidence is also a denial.
        _ => Principal::Unknown,
    }
}

#[test]
fn only_independent_positive_external_evidence_can_allow_owner() {
    assert_eq!(classify(None, true), Principal::Owner);
    assert_eq!(classify(Some("A"), true), Principal::Unknown);
    assert_eq!(classify(None, false), Principal::Unknown);
}

struct Roots(PathBuf);

impl Roots {
    fn new() -> Self {
        let id = getrandom::u64().unwrap();
        let path = env::temp_dir().join(format!("lt{id:x}"));
        fs::create_dir(&path).unwrap();
        for name in ["a", "b"] {
            fs::create_dir(path.join(name)).unwrap();
        }
        Self(path)
    }

    fn command(&self, test: &str) -> Command {
        let mut cmd = helper(test);
        cmd.current_dir(&self.0)
            .env("LOOMTERM_ROOT", self.0.join("b"));
        cmd
    }
}

impl Drop for Roots {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn helper(test: &str) -> Command {
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.args(["--exact", test, "--ignored", "--nocapture"]);
    cmd
}

fn poll<T>(mut observe: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = observe() {
            return value;
        }
        assert!(start.elapsed() < DEADLINE, "A29 fixture timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn evidence(event: std::fmt::Arguments<'_>) {
    writeln!(std::io::stderr().lock(), "A29 {}: {event}", env::consts::OS).unwrap();
}
