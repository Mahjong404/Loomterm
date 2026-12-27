//! Private COM class and test-owned ConPTY only. The child runs the same
//! Handoff library under its installed filename, with no registry changes.
#![cfg(windows)]
use loom_platform::{ipc::ProcessIdentity, probe};
use loom_protocol::Action;
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

#[test]
#[ignore = "test-only COM relay child"]
fn relay() {
    let root = PathBuf::from(env::var_os("LOOMTERM_ROOT").unwrap());
    let marker = env::var("LOOM_HANDOFF_MARKER").unwrap();
    let result = if let Some(path) = env::var_os("LOOM_HANDOFF_INSTALL") {
        loomterm_handoff::exercise_remote(Path::new(&path))
    } else {
        loomterm_handoff::exercise()
    };
    if marker == "offline" {
        assert!(result.is_err());
        return;
    }
    let (_input, output) = result.unwrap();
    let mut output = fs::File::from(output);
    output.write_all(marker.as_bytes()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !root.join("release").exists() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
}

struct TestHost {
    install: tempfile::TempDir,
    root: PathBuf,
    relays: Vec<Child>,
}

impl TestHost {
    fn new() -> Self {
        let runs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/runs/r4-validation");
        fs::create_dir_all(&runs).unwrap();
        let install = tempfile::tempdir_in(runs.canonicalize().unwrap()).unwrap();
        let root = install.path().join("data");
        fs::create_dir(&root).unwrap();
        // The relay is not a direct child of the enrolled launcher.
        let owner = ProcessIdentity::parent().unwrap();
        fs::write(
            root.join(".owner.json"),
            serde_json::to_vec(&owner).unwrap(),
        )
        .unwrap();
        let service = Path::new(env!("CARGO_BIN_EXE_loomterm-service"));
        for file in [
            "loomterm-service.exe",
            "conpty.dll",
            "OpenConsole.exe",
            "OpenConsoleProxy.dll",
        ] {
            fs::copy(service.with_file_name(file), install.path().join(file)).unwrap();
        }
        fs::copy(
            env::current_exe().unwrap(),
            install.path().join("loomterm-handoff.exe"),
        )
        .unwrap();
        Self {
            install,
            root,
            relays: Vec::new(),
        }
    }

    fn spawn(&mut self, marker: &str) {
        let child = Command::new(self.install.path().join("loomterm-handoff.exe"))
            .args(["--exact", "--ignored", "relay", "--nocapture"])
            .env("LOOMTERM_ROOT", &self.root)
            .env("LOOM_HANDOFF_MARKER", marker)
            .spawn()
            .unwrap();
        self.relays.push(child);
    }

    fn await_marker(&mut self, marker: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            for child in &mut self.relays {
                assert!(child.try_wait().unwrap().is_none(), "relay exited early");
            }
            if let Ok(result) = loom_client::call(&self.root, Action::List)
                && let Some(ids) = result["terminals"].as_array()
            {
                for id in ids {
                    let target = id.as_str().unwrap().to_owned();
                    let read = loom_client::call(&self.root, Action::Read { target }).unwrap();
                    if read["tail"]
                        .as_str()
                        .is_some_and(|text| text.contains(marker))
                    {
                        let layout = loom_client::call(&self.root, Action::Layout).unwrap();
                        assert_eq!(
                            layout["metadata"][id.as_str().unwrap()]["title"],
                            "R4 Handoff"
                        );
                        return read["instance_id"].as_str().unwrap().to_owned();
                    }
                }
            }
            assert!(Instant::now() < deadline, "missing {marker}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn release(&mut self) -> bool {
        let _ = fs::write(self.root.join("release"), []);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut ok = true;
        for mut child in self.relays.drain(..) {
            while child.try_wait().is_ok_and(|v| v.is_none()) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            if child.try_wait().is_ok_and(|v| v.is_none()) {
                let _ = child.kill();
                ok = false;
            }
            ok &= child.wait().is_ok_and(|s| s.success());
        }
        ok
    }

    fn stop(&self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if probe(&self.root).is_ok_and(|p| p.is_none_or(|p| !p.active)) {
                return true;
            }
            let _ = loom_client::call(&self.root, Action::StopTerminate);
            thread::sleep(Duration::from_millis(50));
        }
        false
    }
}

#[test]
#[ignore = "interactive desktop, sibling Handoff + Desktop binaries and Explorer required"]
fn private_cross_process_handoff() {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
    };
    struct DesktopWindow {
        pid: u32,
        visible: bool,
    }
    unsafe extern "system" fn find_window(hwnd: HWND, data: LPARAM) -> i32 {
        let mut owner = 0;
        // SAFETY: the synchronous enumerator borrows the caller's DesktopWindow.
        unsafe {
            let target = &mut *(data as *mut DesktopWindow);
            GetWindowThreadProcessId(hwnd, &mut owner);
            target.visible = owner == target.pid && IsWindowVisible(hwnd) != 0;
            i32::from(!target.visible)
        }
    }
    unsafe extern "system" fn close_window(hwnd: HWND, pid: LPARAM) -> i32 {
        let mut owner = 0;
        // SAFETY: restrict close to the isolated provider's authenticated GUI.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut owner);
            if owner == pid as u32 && IsWindowVisible(hwnd) != 0 {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
        1
    }
    let install = Path::new(env!("CARGO_BIN_EXE_loomterm-service"))
        .parent()
        .unwrap();
    for mode in ["service", "local"] {
        let mut host = TestHost::new();
        let store = loom_platform::SafeStore::open(&host.root).unwrap();
        drop(store);
        let policy = host.root.join("policy.toml");
        let initial = fs::read_to_string(&policy)
            .unwrap()
            .replace("mode = \"service\"", &format!("mode = \"{mode}\""));
        fs::write(&policy, &initial).unwrap();
        let mut relay = Command::new(install.join("loomterm-handoff.exe"))
            .arg("-Embedding")
            .env("LOOMTERM_ROOT", &host.root)
            .spawn()
            .unwrap();
        let child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "--ignored", "relay", "--nocapture"])
            .env("LOOMTERM_ROOT", &host.root)
            .env("LOOM_HANDOFF_INSTALL", install)
            .env("LOOM_HANDOFF_MARKER", "cross-process")
            .spawn()
            .unwrap();
        host.relays.push(child);
        let instance = host.await_marker("cross-process");
        let wait = |key: &str, expected: Option<bool>| {
            let deadline = Instant::now() + Duration::from_secs(12);
            loop {
                let status = loom_client::call(&host.root, Action::Status).unwrap();
                assert_eq!(status["provider_mode"], mode);
                if expected.map_or_else(|| status[key].is_u64(), |flag| status[key] == flag) {
                    eprintln!("{mode} {key} = {}", status[key]);
                    return status;
                }
                assert!(Instant::now() < deadline, "{status}");
                thread::sleep(Duration::from_millis(50));
            }
        };
        let gui = wait("desktop_pid", None);
        assert_eq!(gui["instance_id"], instance);
        assert_eq!(gui["active"], 1);
        assert_eq!(gui["tray_visible"], false);
        let pid = gui["desktop_pid"].as_u64().unwrap();
        // SAFETY: pin the authenticated GUI process before asking it to exit.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid as u32) };
        assert!(!handle.is_null());
        // SAFETY: OpenProcess transferred a unique handle.
        let process = unsafe { OwnedHandle::from_raw_handle(handle) };
        let deadline = Instant::now() + Duration::from_secs(12);
        // The lease can precede the first visible GPUI window.
        let mut desktop = DesktopWindow {
            pid: pid as u32,
            visible: false,
        };
        loop {
            // SAFETY: the callback never retains the stack pointer.
            unsafe { EnumWindows(Some(find_window), (&raw mut desktop) as LPARAM) };
            if desktop.visible {
                break;
            }
            assert!(Instant::now() < deadline, "{mode} desktop did not open");
            thread::sleep(Duration::from_millis(50));
        }
        eprintln!("{mode} Desktop window visible, tray initially off");
        if mode == "service" {
            for flag in [true, false, true] {
                fs::write(
                    &policy,
                    initial.replace(
                        "show_tray_icon = false",
                        &format!("show_tray_icon = {flag}"),
                    ),
                )
                .unwrap();
                wait("tray_visible", Some(flag));
            }
        }
        assert!(host.release());
        assert!(relay.wait().unwrap().success());
        let deadline = Instant::now() + Duration::from_secs(10);
        while loom_client::call(&host.root, Action::Status).unwrap()["active"] != 0 {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(50));
        }
        // SAFETY: only the authenticated Desktop PID for this temporary root.
        unsafe { EnumWindows(Some(close_window), pid as LPARAM) };
        assert!(host.stop());
        // SAFETY: the owned process handle remains live across the wait.
        let wait = unsafe { WaitForSingleObject(process.as_raw_handle(), 12000) };
        assert_eq!(wait, WAIT_OBJECT_0, "{mode} Desktop did not exit");
        eprintln!("{mode} Desktop exited");
    }
}

impl Drop for TestHost {
    fn drop(&mut self) {
        self.release();
        self.stop();
    }
}

/// Even the enrolled launcher’s ordinary client has no Handoff privilege.
fn reject_non_relay(root: &Path) {
    use loom_protocol::{Hello, Request, Response, VERSION, receive, send};
    let p = probe(root).unwrap().unwrap();
    let mut conn = loom_platform::ipc::Endpoint::new(&loom_platform::endpoint(&p.identity))
        .unwrap()
        .connect(Instant::now() + Duration::from_secs(4))
        .unwrap();
    let hello = Hello {
        env_id: p.identity.env_id,
        instance_id: p.running_instance.unwrap(),
        version: VERSION,
    };
    send(&mut conn, &hello).unwrap();
    hello
        .verify(
            &receive::<loom_protocol::Result<Hello>>(&mut conn)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    let action = Action::Handoff {
        payload: vec![0; 6],
        title: "refuse".to_owned(),
    };
    send(
        &mut conn,
        &Request {
            request_id: hello.instance_id,
            action,
        },
    )
    .unwrap();
    let rejected = receive::<Response>(&mut conn).unwrap().unwrap_err();
    assert_eq!(rejected.detail, "handoff_peer");
}

#[test]
fn cold_then_online_handoff_keeps_one_instance_during_mode_change() {
    let mut host = TestHost::new();
    host.spawn("cold-marker");
    let instance = host.await_marker("cold-marker");
    // This isolated installation deliberately has no Desktop. Failure to
    // start the UI must leave the accepted terminal discoverable.
    assert!(!host.install.path().join("loomterm-desktop.exe").exists());
    let accepted = loom_client::call(&host.root, Action::Status).unwrap();
    assert_eq!(accepted["active"], 1);
    assert!(accepted["desktop_pid"].is_null());
    reject_non_relay(&host.root);
    let policy = host.root.join("policy.toml");
    let text = fs::read_to_string(&policy).unwrap();
    fs::write(
        &policy,
        text.replace("mode = \"service\"", "mode = \"local\""),
    )
    .unwrap();
    let status = loom_client::call(&host.root, Action::Status).unwrap();
    assert_eq!(status["pending_mode"], "local", "{status}");
    host.spawn("warm-marker");
    assert_eq!(host.await_marker("warm-marker"), instance);
    assert_eq!(
        loom_client::call(&host.root, Action::Status).unwrap()["active"],
        2
    );
    assert!(host.release());
    assert!(host.stop());
    // Once local is effective a new relay must not resurrect Service.
    host.spawn("offline");
    assert!(host.release());
    assert!(!probe(&host.root).unwrap().unwrap().active);
}
