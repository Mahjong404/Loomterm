//! Exercise an isolated service with one real PTY. No system shutdown,
//! signal to a process group, or broadcast to the desktop is used.
use loom_platform::{ipc::ProcessIdentity, probe};
use loom_protocol::Action;
use std::{
    fs,
    path::Path,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

#[test]
#[ignore = "bounded PTY child"]
fn work() {
    thread::sleep(Duration::from_secs(15));
}

struct Service(Child);
impl Drop for Service {
    fn drop(&mut self) {
        if self.0.try_wait().is_ok_and(|s| s.is_none()) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

fn run(notify: impl FnOnce(u32)) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let owner = ProcessIdentity::parent().unwrap();
    fs::write(
        root.join(".owner.json"),
        serde_json::to_vec(&owner).unwrap(),
    )
    .unwrap();
    let mut service = Service(
        Command::new(env!("CARGO_BIN_EXE_loomterm-service"))
            .arg("--data-root")
            .arg(root)
            .env("LOOMTERM_ROOT", root)
            .spawn()
            .unwrap(),
    );
    let limit = Instant::now() + Duration::from_secs(10);
    while !ready(root) {
        assert!(service.0.try_wait().unwrap().is_none());
        assert!(Instant::now() < limit, "service was not ready");
        thread::sleep(Duration::from_millis(20));
    }
    let work = Action::New {
        expected_layout_rev: 0,
        argv: vec![
            std::env::current_exe()
                .unwrap()
                .into_os_string()
                .into_string()
                .unwrap(),
            "--exact".to_owned(),
            "--ignored".to_owned(),
            "work".to_owned(),
        ],
        cwd: root.to_owned(),
        background: false,
    };
    loom_client::call(root, work).unwrap();
    assert_eq!(
        loom_client::call(root, Action::Status).unwrap()["active"],
        1
    );
    let start = Instant::now();
    notify(service.0.id());
    while service.0.try_wait().unwrap().is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "service did not settle"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert!(service.0.wait().unwrap().success());
    let state = probe(root).unwrap().unwrap();
    assert!(!state.active && state.running_instance.is_none());
    assert!(!state.interrupted);
}

fn ready(root: &Path) -> bool {
    probe(root).is_ok_and(|p| p.is_some_and(|p| p.active))
        && loom_client::call(root, Action::Status).is_ok_and(|s| s["state"] == "ready")
}

#[cfg(unix)]
#[test]
fn service_drains_on_term_and_hup() {
    for signal in [libc::SIGTERM, libc::SIGHUP] {
        run(|pid| {
            let pid = i32::try_from(pid).unwrap();
            assert!(pid > 0);
            // SAFETY: signal only this test's live, unreaped service child.
            assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
        });
    }
}

#[cfg(windows)]
#[test]
fn service_drains_on_committed_session_end() {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetWindowThreadProcessId, SMTO_BLOCK, SendMessageTimeoutW,
            WM_ENDSESSION, WM_QUERYENDSESSION,
        },
    };
    struct Target {
        pid: u32,
        hwnd: HWND,
    }
    unsafe extern "system" fn find(hwnd: HWND, data: LPARAM) -> i32 {
        let mut owner = 0;
        // SAFETY: EnumWindows is synchronous and data is the caller's Target.
        unsafe {
            let target = &mut *(data as *mut Target);
            GetWindowThreadProcessId(hwnd, &mut owner);
            if owner == target.pid {
                let mut buf = [0u16; 64];
                let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
                if n > 0
                    && buf[..n as usize]
                        .iter()
                        .copied()
                        .eq("LoomtermServiceShutdown".encode_utf16())
                {
                    target.hwnd = hwnd;
                    return 0;
                }
            }
        }
        1
    }
    run(|pid| {
        let mut target = Target {
            pid,
            hwnd: std::ptr::null_mut(),
        };
        // SAFETY: inspect only the known child's class, never broadcast.
        unsafe {
            EnumWindows(Some(find), (&raw mut target) as isize);
        }
        assert!(!target.hwnd.is_null());
        for (message, value, want) in [(WM_QUERYENDSESSION, 0, 1), (WM_ENDSESSION, 1, 0)] {
            let mut result = 0;
            let mut owner = 0;
            // SAFETY: immediately recheck ownership before targeting the
            // test service. The test retains its process handle throughout.
            unsafe {
                GetWindowThreadProcessId(target.hwnd, &mut owner);
                assert_eq!(owner, pid);
                assert_ne!(
                    SendMessageTimeoutW(
                        target.hwnd,
                        message,
                        value,
                        0,
                        SMTO_BLOCK,
                        6000,
                        &mut result
                    ),
                    0
                );
            }
            assert_eq!(result, want);
        }
    });
}
