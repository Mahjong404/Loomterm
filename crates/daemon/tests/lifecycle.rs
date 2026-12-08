use std::{
    fs, io,
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;

#[cfg(windows)]
#[path = "lifecycle/measure.rs"]
mod measure;

const EXE: &str = env!("CARGO_BIN_EXE_loomterm-daemon");
const TIMEOUT: Duration = Duration::from_secs(25);

struct Instance {
    root: PathBuf,
}

impl Instance {
    fn new() -> Self {
        let mut random = [0; 8];
        getrandom::fill(&mut random).unwrap();
        let root =
            std::env::temp_dir().join(format!("loom-daemon-{:016x}", u64::from_ne_bytes(random)));
        fs::create_dir(&root).unwrap();
        Self { root }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(EXE);
        command
            .arg("--state-dir")
            .arg(self.root.join("state"))
            .args(["--idle-seconds", "3"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn output(&self, args: &[&str]) -> Output {
        collect(self.command(args).spawn().unwrap())
    }

    fn call(&self, args: &[&str]) -> Value {
        response(self.output(args))
    }

    fn work(&self) -> Value {
        let child = self
            .command(&["new", "--cwd"])
            .arg(&self.root)
            .arg("--")
            .args(hold_shell())
            .spawn()
            .unwrap();
        response(collect(child))
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = fs::write(self.root.join("release"), b"stop");
        if let Ok(mut child) = self
            .command(&["stop"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let _ = wait(&mut child);
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn wait(child: &mut Child) -> io::Result<()> {
    let deadline = Instant::now() + TIMEOUT;
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}

fn collect(mut child: Child) -> Output {
    wait(&mut child).expect("bounded Daemon command");
    child.wait_with_output().unwrap()
}

fn response(output: Output) -> Value {
    assert!(
        output.status.success(),
        "Daemon CLI: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn until<T>(expectation: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "waiting for {expectation}");
        thread::sleep(Duration::from_millis(35));
    }
}

#[cfg(unix)]
fn hold_shell() -> [&'static str; 3] {
    [
        "/bin/sh",
        "-c",
        r#"value=daemon-retained; printf 'PROBE_READY\n'; n=0; while [ ! -f ./release ] && [ "$n" -lt 45 ]; do sleep 1; n=$((n+1)); done; printf '%s:%s\n' "$value" "${PWD##*/}"; exit 37"#,
    ]
}

#[cfg(windows)]
fn hold_shell() -> [std::ffi::OsString; 5] {
    [
        std::env::var_os("LOOMTERM_TEST_POWERSHELL").unwrap_or_else(|| "powershell.exe".into()),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-Command".into(),
        r#"$value='daemon-retained'; [Console]::WriteLine('PROBE_READY'); $end=[DateTime]::UtcNow.AddSeconds(45); while (!(Test-Path -LiteralPath 'release') -and [DateTime]::UtcNow -lt $end) { Start-Sleep -Milliseconds 100 }; [Console]::WriteLine($value+':'+(Get-Item -LiteralPath '.').Name); exit 37"#.into(),
    ]
}

fn terminal_id(reply: &Value) -> &str {
    reply["status"]["terminal"].as_str().unwrap()
}

fn screen_contains(reply: &Value, marker: &str) -> bool {
    reply["status"]["screen"]
        .as_str()
        .is_some_and(|screen| screen.contains(marker))
}

fn wait_shell(instance: &Instance, terminal: &str) {
    until("real Shell output", || {
        let inspect = instance.call(&["inspect", terminal]);
        screen_contains(&inspect, "PROBE_READY").then_some(())
    });
}

#[test]
fn terminal_exit_publishes_the_last_output() {
    let daemon = Instance::new();
    daemon.call(&["start"]);
    for (mode, rows) in [
        ("open", 10),
        ("closed", 10),
        ("timeout", 10),
        ("plain", 10),
        ("plain", 4_096),
    ] {
        let mut child = daemon.command(&["new", "--cwd"]);
        child.arg(&daemon.root).arg("--");
        #[cfg(unix)]
        child.args([
            "/bin/sh",
            "-c",
            r#"[ "$0" = plain ] || printf '\033[?2026h'
row=0; while [ "$row" -lt "$1" ]; do
    printf 'ordinary output for a terminating process\n'
    row=$((row + 1))
done
printf 'EXIT-OUTPUT-MARKER\n'
[ "$0" != closed ] || printf '\033[?2026l'
[ "$0" != timeout ] || sleep 1
exit 0"#,
            mode,
            &rows.to_string(),
        ]);
        #[cfg(windows)]
        child
            .arg(
                std::env::var_os("LOOMTERM_TEST_POWERSHELL")
                    .unwrap_or_else(|| "powershell.exe".into()),
            )
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!(
                r#"$esc = [char]27
if ('{mode}' -ne 'plain') {{ [Console]::Write("$esc[?2026h") }}
[Console]::Write(('ordinary output for a terminating process' + "`r`n") * {rows})
[Console]::WriteLine('EXIT-OUTPUT-MARKER')
if ('{mode}' -eq 'closed') {{ [Console]::Write("$esc[?2026l") }}
if ('{mode}' -eq 'timeout') {{ Start-Sleep -Seconds 1 }}
exit 0"#,
            ));
        let started = response(collect(child.spawn().unwrap()));
        let terminal = terminal_id(&started);
        let final_state = until("terminal exit", || {
            let result = daemon.call(&["inspect", terminal]);
            (result["status"]["state"]["outcome"] == "exited").then_some(result)
        });
        assert_eq!(final_state["status"]["state"]["code"], 0);
        assert!(
            screen_contains(&final_state, "EXIT-OUTPUT-MARKER"),
            "{mode} with {rows} rows: {final_state}"
        );
    }
}

#[test]
fn workspace_restores_layout_and_rejects_stale_instance_edits() {
    let daemon = Instance::new();
    let first = daemon.work();
    let terminal = terminal_id(&first);
    wait_shell(&daemon, terminal);
    let page = daemon.call(&["rpc", "workspace", r#"{"offset":0}"#]);
    let instance = page["instance"]["id"].as_str().unwrap();
    let tab = &page["page"]["tab"]["id"];
    let pane = &page["page"]["panes"][0]["id"];
    assert_eq!(page["page"]["panes"][0]["terminal"], terminal);
    let rename = serde_json::json!({
        "instance": instance, "revision": page["page"]["revision"],
        "edit": { "operation": "rename_tab", "tab": tab, "name": "Kept Tab" },
    });
    daemon.call(&["rpc", "workspace_edit", &rename.to_string()]);
    let renamed = daemon.call(&["rpc", "workspace", r#"{"offset":0}"#]);
    assert_eq!(renamed["page"]["panes"][0]["terminal"], terminal);
    daemon.call(&["stop"]);
    daemon.call(&["start"]);
    let restored = daemon.call(&["rpc", "workspace", r#"{"offset":0}"#]);
    assert_ne!(restored["instance"]["id"], instance);
    assert_eq!(restored["page"]["tab"]["name"], "Kept Tab");
    assert_eq!(&restored["page"]["tab"]["id"], tab);
    assert_eq!(&restored["page"]["panes"][0]["id"], pane);
    assert!(restored["page"]["panes"][0]["terminal"].is_null());
    assert!(!daemon.output(&["inspect", terminal]).status.success());
    let stale = serde_json::json!({
        "instance": instance, "revision": restored["page"]["revision"],
        "edit": { "operation": "close_pane", "pane": pane },
    });
    let rejected = daemon.output(&["rpc", "workspace_edit", &stale.to_string()]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("different Daemon instance"));
    assert_eq!(
        daemon.call(&["rpc", "workspace", r#"{"offset":0}"#])["page"],
        restored["page"]
    );
}

#[test]
fn damaged_workspace_document_does_not_block_a_headless_terminal() {
    let daemon = Instance::new();
    let state = daemon.root.join("state");
    create_state_directory(&state);
    let path = state.join("workspace.json");
    fs::write(&path, b"{broken").unwrap();
    let response = daemon.work();
    wait_shell(&daemon, terminal_id(&response));
    let result = daemon.output(&["rpc", "workspace", r#"{"offset":0}"#]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Decode"));
    daemon.call(&["stop"]);
    assert_eq!(fs::read(path).unwrap(), b"{broken");
}

fn create_state_directory(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    }
    #[cfg(not(unix))]
    fs::create_dir(path).unwrap();
}

#[cfg(unix)]
fn observe_idle_exit(instance: &Instance, _: u32) -> impl FnOnce() + use<> {
    let endpoint = instance.root.join("state").join("control.sock");
    assert!(endpoint.exists());
    move || {
        until("Daemon removes its idle endpoint", || {
            (!endpoint.exists()).then_some(())
        })
    }
}

#[cfg(windows)]
fn observe_idle_exit(_: &Instance, pid: u32) -> impl FnOnce() + use<> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };

    // SAFETY: the process ID comes from the live endpoint, and the returned handle is owned.
    let handle = unsafe {
        let raw = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        assert!(
            !raw.is_null(),
            "open Daemon: {}",
            io::Error::last_os_error()
        );
        OwnedHandle::from_raw_handle(raw)
    };
    move || {
        // SAFETY: the captured handle remains live until the wait completes.
        let result =
            unsafe { WaitForSingleObject(handle.as_raw_handle(), TIMEOUT.as_millis() as u32) };
        assert_eq!(result, WAIT_OBJECT_0, "Daemon idle exit");
    }
}

#[test]
fn daemon_owns_real_shells_and_can_restart() {
    let instance = Instance::new();
    let start = ["start"];
    let calls: Vec<_> = (0..5)
        .map(|_| instance.command(&start).spawn().unwrap())
        .collect();
    let handles: Vec<_> = calls.into_iter().map(collect).map(response).collect();
    let identity = &handles[0]["instance"];
    assert!(identity["id"].as_str().is_some());
    assert!(identity.get("lifecycle").is_none());
    for handle in &handles {
        assert_eq!(&handle["instance"], identity);
        assert_eq!(handle["phase"], "ready");
    }
    let first = instance.work();
    let another = instance.work();
    let terminal = terminal_id(&first);
    let separate = terminal_id(&another);
    assert_ne!(terminal, separate);
    assert_ne!(first["status"]["pid"], another["status"]["pid"]);
    wait_shell(&instance, terminal);
    wait_shell(&instance, separate);
    let active = instance.call(&["status"]);
    assert_eq!(&active["instance"], identity);
    assert_eq!(active["terminals"], 2);
    let await_idle = observe_idle_exit(&instance, identity["pid"].as_u64().unwrap() as u32);

    let closed = instance.call(&["close", separate]);
    assert!(matches!(
        closed["status"]["state"]["outcome"].as_str(),
        Some("stopping" | "stopped")
    ));
    until("separate Shell stops", || {
        let status = instance.call(&["inspect", separate]);
        (status["status"]["state"]["outcome"] == "stopped").then_some(())
    });
    assert_eq!(
        instance.call(&["inspect", terminal])["status"]["state"]["outcome"],
        "running"
    );
    fs::write(instance.root.join("release"), b"finish").unwrap();
    let final_state = until("real exit status and preserved Shell state", || {
        let status = instance.call(&["inspect", terminal]);
        (status["status"]["state"]["outcome"] == "exited").then_some(status)
    });
    assert_eq!(final_state["status"]["state"]["code"], 37);
    assert_eq!(final_state["status"]["pid"], first["status"]["pid"]);
    let folder = instance.root.file_name().unwrap().to_str().unwrap();
    assert!(screen_contains(
        &final_state,
        &format!("daemon-retained:{folder}")
    ));
    await_idle();
    assert!(!instance.output(&["status"]).status.success());
    let replacement = instance.call(&start);
    assert_ne!(&replacement["instance"]["id"], &identity["id"]);
    assert!(!instance.output(&["inspect", terminal]).status.success());
    assert_eq!(instance.call(&["stop"])["phase"], "stopped");
}

#[cfg(unix)]
#[test]
fn recovers_a_stale_socket_but_preserves_a_non_socket_endpoint() {
    use std::os::unix::net::UnixListener;

    let instance = Instance::new();
    let state = instance.root.join("state");
    create_state_directory(&state);
    let endpoint = state.join("control.sock");
    let listener = UnixListener::bind(&endpoint).unwrap();
    drop(listener);
    assert_eq!(instance.call(&["start"])["phase"], "ready");
    assert_eq!(instance.call(&["stop"])["phase"], "stopped");
    assert!(!endpoint.exists());

    fs::write(&endpoint, b"preserve this file").unwrap();
    assert!(!instance.output(&["start"]).status.success());
    assert_eq!(fs::read(&endpoint).unwrap(), b"preserve this file");
}
