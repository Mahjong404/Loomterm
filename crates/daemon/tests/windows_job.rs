#![cfg(windows)]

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
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

const DAEMON: &str = env!("CARGO_BIN_EXE_loomterm-daemon");
const PROBE_DIR: &str = "LOOMTERM_TEST_JOB_LAUNCHER_DIR";
const REQUIRE_INDEPENDENT: &str = "LOOMTERM_TEST_JOB_REQUIRE_INDEPENDENT";
const PROBE_TIME: Duration = Duration::from_secs(25);

#[test]
#[ignore = "requires an independent Windows Daemon host"]
fn restartable_daemon_survives_a_killed_launcher_job_when_breakaway_is_permitted() {
    let directory = TestDirectory::new();
    let (job, mut launcher) = launch_in_job(&directory.0, true, true);
    let initial = launcher_reply(&directory.0, &mut launcher);
    assert_eq!(initial["ok"], true, "{initial}");
    let created = &initial["reply"];
    assert_eq!(created["instance"]["lifecycle"], "independent");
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
    let (_job, mut launcher) = launch_in_job(&directory.0, false, true);
    let reply = launcher_reply(&directory.0, &mut launcher);
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["error"]
            .as_str()
            .unwrap()
            .contains("immediate Job prohibits breakaway"),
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
fn host_managed_daemon_survives_launcher_exit_and_restarts_after_job_close() {
    let directory = TestDirectory::new();
    let (job, mut launcher) = launch_in_job(&directory.0, false, false);
    let initial = launcher_reply(&directory.0, &mut launcher);
    assert_eq!(initial["ok"], true, "{initial}");
    let created = &initial["reply"];
    assert_eq!(created["instance"]["lifecycle"], "host_managed");
    let terminal = created["status"]["terminal"].as_str().unwrap();
    let daemon = observe_process(&created["instance"]["pid"]);
    let shell = observe_process(&created["status"]["pid"]);
    assert!(is_member(&job, &launcher));
    assert!(is_member(&job, &daemon));
    assert!(is_member(&job, &shell));
    until("host-managed Shell readiness", || {
        let reply = call(&directory.0, &["inspect", terminal]);
        screen_contains(&reply, "JOB_PROBE_READY").then_some(())
    });

    launcher.kill().unwrap();
    assert!(!wait_for(&mut launcher).success());
    assert_eq!(poll_process(&daemon, Duration::ZERO), WAIT_TIMEOUT);
    assert_eq!(poll_process(&shell, Duration::ZERO), WAIT_TIMEOUT);
    let retained = call(&directory.0, &["inspect", terminal]);
    assert_eq!(retained["instance"], created["instance"]);
    assert_eq!(retained["status"]["pid"], created["status"]["pid"]);
    assert_eq!(retained["status"]["state"]["outcome"], "running");
    fs::write(directory.0.join("check"), b"state").unwrap();
    let cwd = directory.0.file_name().unwrap().to_str().unwrap();
    let marker = format!("job-state-retained:{cwd}");
    until(
        "Shell reports its retained variable and working directory",
        || screen_contains(&call(&directory.0, &["inspect", terminal]), &marker).then_some(()),
    );
    let strict = output(&mut daemon_command(
        &directory.0,
        &["start", "--require-independent"],
    ));
    assert!(!strict.status.success());
    assert!(String::from_utf8_lossy(&strict.stderr).contains("host-managed"));
    assert_eq!(
        call(&directory.0, &["start"])["instance"],
        created["instance"]
    );

    drop(job);
    assert_eq!(poll_process(&daemon, PROBE_TIME), WAIT_OBJECT_0);
    assert_eq!(poll_process(&shell, PROBE_TIME), WAIT_OBJECT_0);
    assert!(
        !output(&mut daemon_command(&directory.0, &["status"]))
            .status
            .success()
    );
    let (replacement_job, mut replacement) = launch_in_job(&directory.0, false, false);
    let next = launcher_reply(&directory.0, &mut replacement);
    assert_eq!(next["ok"], true, "{next}");
    // A Runtime ID is scoped to the original instance.
    assert_ne!(next["reply"]["instance"]["id"], created["instance"]["id"]);
    assert!(
        !output(&mut daemon_command(&directory.0, &["inspect", terminal]))
            .status
            .success()
    );
    replacement.stdin.as_mut().unwrap().write_all(b"q").unwrap();
    assert!(wait_for(&mut replacement).success());
    let next_daemon = observe_process(&next["reply"]["instance"]["pid"]);
    let next_shell = observe_process(&next["reply"]["status"]["pid"]);
    assert_eq!(call(&directory.0, &["stop"])["phase"], "stopped");
    assert_eq!(poll_process(&next_daemon, PROBE_TIME), WAIT_OBJECT_0);
    assert_eq!(poll_process(&next_shell, PROBE_TIME), WAIT_OBJECT_0);
    drop(replacement_job);
}

#[test]
fn launcher_job_probe() {
    let Some(directory) = env::var_os(PROBE_DIR) else {
        return;
    };
    let directory = PathBuf::from(directory);
    let mut gate = [0];
    io::stdin().read_exact(&mut gate).unwrap();
    let strict = env::var_os(REQUIRE_INDEPENDENT).is_some();
    let mut start = daemon_command(&directory, &["start"]);
    if strict {
        start.arg("--require-independent");
    }
    let started = launcher_output(&directory, &mut start);
    let powershell =
        env::var_os("LOOMTERM_TEST_POWERSHELL").unwrap_or_else(|| "powershell.exe".into());
    let result = if started.status.success() {
        launcher_output(&directory, daemon_command(&directory, &["new", "--cwd"])
        .arg(&directory)
        .arg("--")
        .arg(powershell)
        .args([
            "-NoProfile", "-NonInteractive", "-Command",
            "$value='job-state-retained'; [Console]::WriteLine('JOB_PROBE_READY'); $end=[DateTime]::UtcNow.AddSeconds(45); $checked=$false; while (!(Test-Path -LiteralPath 'release') -and [DateTime]::UtcNow -lt $end) { if (!$checked -and (Test-Path -LiteralPath 'check')) { [Console]::WriteLine($value+':'+(Get-Item -LiteralPath '.').Name); $checked=$true }; Start-Sleep -Milliseconds 100 }; [Console]::WriteLine($value); exit 37",
        ]))
    } else {
        started
    };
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

fn launch_in_job(directory: &Path, breakaway: bool, strict: bool) -> (OwnedHandle, Child) {
    let reply = directory.join("launcher.json");
    if reply.exists() {
        fs::remove_file(reply).unwrap();
    }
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
    let mut command = Command::new(env::current_exe().unwrap());
    if strict {
        command.env(REQUIRE_INDEPENDENT, "1");
    } else {
        command.env_remove(REQUIRE_INDEPENDENT);
    }
    let mut launcher = command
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

fn launcher_output(directory: &Path, command: &mut Command) -> Output {
    // Use the CLI process exit as the completion signal, even if another process holds a writer.
    let stdout = directory.join("launcher.stdout");
    let stderr = directory.join("launcher.stderr");
    let mut child = command
        .stdout(fs::File::create(&stdout).unwrap())
        .stderr(fs::File::create(&stderr).unwrap())
        .spawn()
        .unwrap();
    Output {
        status: wait_for(&mut child),
        stdout: fs::read(stdout).unwrap(),
        stderr: fs::read(stderr).unwrap(),
    }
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
    let raw = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    assert!(
        !raw.is_null(),
        "observe process: {}",
        io::Error::last_os_error()
    );
    unsafe { OwnedHandle::from_raw_handle(raw) }
}

fn is_member(job: &OwnedHandle, process: &impl AsRawHandle) -> bool {
    let mut member = 0;
    // SAFETY: the process and specific test Job handles remain live for the call.
    let result =
        unsafe { IsProcessInJob(process.as_raw_handle(), job.as_raw_handle(), &mut member) };
    assert_ne!(
        result,
        0,
        "query test Job membership: {}",
        io::Error::last_os_error()
    );
    member != 0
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

fn launcher_reply(directory: &Path, launcher: &mut Child) -> Value {
    until("launcher's bounded reply", || {
        let reply = fs::read(directory.join("launcher.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        if reply.is_none() {
            assert!(
                launcher.try_wait().unwrap().is_none(),
                "launcher exited before publishing its reply"
            );
        }
        reply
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
