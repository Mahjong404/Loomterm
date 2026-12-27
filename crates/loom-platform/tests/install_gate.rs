//! Windows installation gate tests use isolated image copies of this harness.
//! No COM registration, system install path, or user environment is changed.
#![cfg(windows)]
use loom_platform::{install, ipc::Origin};
use std::{
    env, fs,
    io::{self, Read, Write},
    os::windows::io::AsRawHandle,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const IMAGES: [&str; 7] = [
    "loomterm-service.exe",
    "loomterm-desktop.exe",
    "loomterm-handoff.exe",
    "loomterm-updater.exe",
    "OpenConsole.exe",
    "bin/loomterm.exe",
    "bin/ltm.exe",
];

fn image(dir: &Path, name: &str, mode: &str) -> Command {
    let exe = name
        .split('/')
        .fold(dir.to_owned(), |p, component| p.join(component));
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    if !exe.exists() {
        fs::copy(env::current_exe().unwrap(), &exe).unwrap();
    }
    let mut cmd = Command::new(exe);
    cmd.args(["--ignored", "--exact", "install_child"])
        .current_dir(dir)
        .env("INSTALL_CHILD", mode)
        .stdin(Stdio::piped());
    cmd
}

fn temporary_install() -> tempfile::TempDir {
    let runs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/runs/r5-validation");
    fs::create_dir_all(&runs).unwrap();
    let tmp = tempfile::tempdir_in(runs.canonicalize().unwrap()).unwrap();
    fs::write(tmp.path().join("loom-install.json"), "{}").unwrap();
    tmp
}

struct Running(Vec<Child>);
impl Drop for Running {
    fn drop(&mut self) {
        for child in &mut self.0 {
            drop(child.stdin.take());
            let _ = child.wait();
        }
    }
}

#[test]
fn exact_installation_only_including_both_bin_clients() {
    let tmp = temporary_install();
    let dir = tmp.path();
    let mut running = Running(Vec::new());
    for name in IMAGES {
        running.0.push(image(dir, name, "hold").spawn().unwrap());
    }
    let other = temporary_install();
    running
        .0
        .push(image(other.path(), IMAGES[0], "hold").spawn().unwrap());
    let found = install::processes(dir).unwrap();
    assert_eq!(found.len(), IMAGES.len(), "{found:?}");
    for (name, child) in IMAGES.iter().zip(&running.0) {
        let expected = name.trim_start_matches("bin/");
        assert!(
            found
                .iter()
                .any(|p| p.pid == child.id() && p.image == expected)
        );
    }
    for child in &mut running.0 {
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
    }
    assert!(install::processes(dir).unwrap().is_empty());
    let lock = fs::File::create(dir.join(".loom-update.lock")).unwrap();
    lock.try_lock().unwrap();
    for name in ["bin/ltm.exe", "loomterm-handoff.exe"] {
        assert!(image(dir, name, "blocked").status().unwrap().success());
    }
    drop(lock);
    assert!(
        image(dir, "bin/ltm.exe", "hold")
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn install_listener_verifies_updater_image_and_origin() {
    let tmp = temporary_install();
    assert!(
        image(tmp.path(), IMAGES[0], "listen")
            .status()
            .unwrap()
            .success()
    );
}

fn serve(dir: &Path) {
    let listener = install::UpdateListener::start().unwrap().unwrap();
    let origin = Origin::new().unwrap();
    for mode in ["wrong", "managed", "status", "drain"] {
        let name = if mode == "wrong" {
            "foreign.exe"
        } else {
            "loomterm-updater.exe"
        };
        let mut child = image(dir, name, mode)
            .env("INSTALL_HOST", std::process::id().to_string())
            .spawn()
            .unwrap();
        if mode == "managed" {
            use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
            // SAFETY: the fixture child waits at the stdin gate until attached.
            assert_ne!(
                unsafe {
                    AssignProcessToJobObject(
                        origin.job_handle().as_raw_handle(),
                        child.as_raw_handle(),
                    )
                },
                0
            );
        }
        child.stdin.take().unwrap().write_all(b"r").unwrap();
        let mut count = 0;
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(req) = listener.poll() {
                count += 1;
                let allowed = req.authorized(std::iter::once(&origin));
                assert_eq!(allowed, matches!(mode, "status" | "drain"));
                if allowed {
                    assert_eq!(req.drain(), mode == "drain");
                    req.finish(serde_json::json!({"mode":mode}));
                }
            }
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "{mode}");
                break;
            }
            assert!(Instant::now() < end, "{mode}");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(count, usize::from(mode != "wrong"));
    }
}

#[test]
#[ignore = "subprocess of installation gate tests"]
fn install_child() {
    let dir = env::current_dir().unwrap().canonicalize().unwrap();
    assert_eq!(install::root().unwrap(), dir);
    match env::var("INSTALL_CHILD").unwrap().as_str() {
        "hold" => {
            install::admit().unwrap();
            assert_eq!(io::stdin().read(&mut [0]).unwrap(), 0);
        }
        "blocked" => assert_eq!(
            install::admit().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        ),
        "listen" => serve(&dir),
        mode => {
            io::stdin().read_exact(&mut [0]).unwrap();
            let pid = env::var("INSTALL_HOST").unwrap().parse().unwrap();
            let result = install::coordinate(&dir, pid, mode != "status");
            match mode {
                "wrong" | "managed" => assert!(result.is_err()),
                _ => assert_eq!(result.unwrap()["mode"], mode),
            }
        }
    }
}
