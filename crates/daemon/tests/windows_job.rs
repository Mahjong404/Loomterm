#![cfg(windows)]

#[path = "lifecycle/windows_host.rs"]
mod windows_host;

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::mem::size_of_val;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::ptr::null;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

const DAEMON: &str = env!("CARGO_BIN_EXE_loomterm-daemon");
const PROBE_DIR: &str = "LOOMTERM_TEST_JOB_LAUNCHER_DIR";
const PROBE_TIME: Duration = Duration::from_secs(25);

#[test]
#[ignore = "requires an independent Windows Daemon host"]
fn restartable_daemon_survives_a_killed_launcher_job_when_breakaway_is_permitted() {
    windows_host::require_independent_host();
    let directory = TestDirectory::new();
    let (job, mut launcher) = launch_in_job(&directory.0, true);
    let initial = launcher_reply(&directory.0);
    assert_eq!(initial["ok"], true, "{initial}");
    let created = &initial["reply"];
    let terminal = created["status"]["terminal"].as_str().unwrap();
    let daemon = observe_process(&created["instance"]["pid"]);
    let shell = observe_process(&created["status"]["pid"]);
    until("Shell reports readiness", || {
        let reply = call(&directory.0, &["inspect", terminal]);
        screen_contains(&reply, "JOB_PROBE_READY").then_some(())
    });

    drop(job);
    let killed = wait_for(&mut launcher);
    assert!(!killed.success());
    assert_eq!(poll_process(&daemon, Duration::ZERO), WAIT_TIMEOUT);
    assert_eq!(poll_process(&shell, Duration::ZERO), WAIT_TIMEOUT);
    let retained = call(&directory.0, &["inspect", terminal]);
    assert_eq!(retained["instance"], created["instance"]);
    assert_eq!(retained["status"]["pid"], created["status"]["pid"]);
    assert_eq!(retained["status"]["state"]["outcome"], "running");

    fs::write(directory.0.join("release"), b"exit").unwrap();
    let exited = until("Shell preserves state and exits", || {
        let reply = call(&directory.0, &["inspect", terminal]);
        (reply["status"]["state"]["outcome"] == "exited").then_some(reply)
    });
    assert!(screen_contains(&exited, "job-state-retained"));
    assert_eq!(exited["status"]["state"]["code"], 37);
    assert_eq!(poll_process(&shell, PROBE_TIME), WAIT_OBJECT_0);
    assert_eq!(call(&directory.0, &["stop"])["phase"], "stopped");
    assert_eq!(poll_process(&daemon, PROBE_TIME), WAIT_OBJECT_0);
}

#[test]
fn restrictive_job_refuses_start_and_leaves_no_daemon_endpoint() {
    let directory = TestDirectory::new();
    let (_job, mut launcher) = launch_in_job(&directory.0, false);
    let reply = launcher_reply(&directory.0);
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["error"]
            .as_str()
            .unwrap()
            .contains("permits breakaway"),
        "{reply}"
    );
    launcher.stdin.as_mut().unwrap().write_all(b"q").unwrap();
    assert!(wait_for(&mut launcher).success());
    assert!(
        !output(&mut daemon_command(&directory.0, &["status"]))
            .status
            .success()
    );
}

#[test]
fn launcher_job_probe() {
    let Some(directory) = env::var_os(PROBE_DIR) else {
        return;
    };
    let directory = PathBuf::from(directory);
    let mut gate = [0];
    io::stdin().read_exact(&mut gate).unwrap();
    let result = output(daemon_command(&directory, &["new", "--cwd"])
        .arg(&directory)
        .args([
            "--", "powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
            "$value='job-state-retained'; [Console]::WriteLine('JOB_PROBE_READY'); $end=[DateTime]::UtcNow.AddSeconds(45); while (!(Test-Path -LiteralPath 'release') -and [DateTime]::UtcNow -lt $end) { Start-Sleep -Milliseconds 100 }; [Console]::WriteLine($value); exit 37",
        ]));
    let reply = if result.status.success() {
        json!({ "ok": true, "reply": serde_json::from_slice::<Value>(&result.stdout).unwrap() })
    } else {
        json!({ "ok": false, "error": String::from_utf8_lossy(&result.stderr) })
    };
    fs::write(
        directory.join("launcher.json"),
        serde_json::to_vec(&reply).unwrap(),
    )
    .unwrap();
    io::stdin().read_exact(&mut gate).unwrap();
}

fn launch_in_job(directory: &Path, breakaway: bool) -> (OwnedHandle, Child) {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if breakaway {
        limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_BREAKAWAY_OK;
    }
    // SAFETY: creates a non-inheritable unnamed Job with a unique owned handle.
    let job = unsafe {
        let raw = CreateJobObjectW(null(), null());
        assert!(
            !raw.is_null(),
            "create test Job: {}",
            io::Error::last_os_error()
        );
        OwnedHandle::from_raw_handle(raw)
    };
    // SAFETY: the buffer and length match the Job object information class.
    let configured = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        )
    };
    assert_ne!(
        configured,
        0,
        "configure test Job: {}",
        io::Error::last_os_error()
    );
    let mut launcher = Command::new(env::current_exe().unwrap())
        .args(["--exact", "launcher_job_probe", "--nocapture"])
        .env(PROBE_DIR, directory)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    // SAFETY: Job and process handles remain live. The launcher waits for stdin before spawning.
    let assigned =
        unsafe { AssignProcessToJobObject(job.as_raw_handle(), launcher.as_raw_handle()) };
    assert_ne!(
        assigned,
        0,
        "assign launcher to test Job: {}",
        io::Error::last_os_error()
    );
    launcher.stdin.as_mut().unwrap().write_all(b"s").unwrap();
    (job, launcher)
}

fn daemon_command(directory: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(DAEMON);
    command
        .arg("--state-dir")
        .arg(directory.join("state"))
        .args(["--idle-seconds", "5"])
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn call(directory: &Path, arguments: &[&str]) -> Value {
    let output = output(&mut daemon_command(directory, arguments));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn output(command: &mut Command) -> Output {
    let mut child = command.spawn().unwrap();
    wait_for(&mut child);
    child.wait_with_output().unwrap()
}

fn wait_for(child: &mut Child) -> std::process::ExitStatus {
    // SAFETY: the Child retains its process handle while waiting.
    let result =
        unsafe { WaitForSingleObject(child.as_raw_handle(), PROBE_TIME.as_millis() as u32) };
    if result != WAIT_OBJECT_0 {
        let _ = child.kill();
        let _ = child.wait();
        panic!("timed out or failed to wait for child: {result}");
    }
    child.wait().unwrap()
}

fn observe_process(pid: &Value) -> OwnedHandle {
    let pid = u32::try_from(pid.as_u64().unwrap()).unwrap();
    // SAFETY: the live response identifies the process, and a non-null handle becomes owned.
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(
        !raw.is_null(),
        "observe process: {}",
        io::Error::last_os_error()
    );
    unsafe { OwnedHandle::from_raw_handle(raw) }
}

fn poll_process(process: &OwnedHandle, timeout: Duration) -> u32 {
    // SAFETY: the captured handle remains live during the wait.
    unsafe { WaitForSingleObject(process.as_raw_handle(), timeout.as_millis() as u32) }
}

fn until<T>(expectation: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + PROBE_TIME;
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "waiting for {expectation}");
        sleep(Duration::from_millis(35));
    }
}

fn launcher_reply(directory: &Path) -> Value {
    until("launcher's bounded reply", || {
        let bytes = fs::read(directory.join("launcher.json")).ok()?;
        serde_json::from_slice(&bytes).ok()
    })
}

fn screen_contains(reply: &Value, text: &str) -> bool {
    reply["status"]["screen"]
        .as_str()
        .is_some_and(|screen| screen.contains(text))
}

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).unwrap();
        let directory = env::temp_dir().join(format!("ltjob-{:016x}", u64::from_ne_bytes(bytes)));
        fs::create_dir(&directory).unwrap();
        Self(directory)
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::write(self.0.join("release"), b"stop");
        if let Ok(mut child) = daemon_command(&self.0, &["stop"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            // SAFETY: the child owns the process handle, and cleanup remains bounded.
            if unsafe { WaitForSingleObject(child.as_raw_handle(), PROBE_TIME.as_millis() as u32) }
                != WAIT_OBJECT_0
            {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}
