//! Installation, cold-start and mode selection through the real CLI.
mod support;

use loom_core::{Policy, ProviderMode};
use serde_json::Value;
use std::{env, fs, path::Path, process::Command};
use support::{Root, err, ok, start, stop};

const STATUS: &[&str] = &["service", "status"];
#[cfg(windows)]
const NEW: &[&str] = &["new", "--background", "--", "cmd.exe", "/d", "/c", "exit 0"];
#[cfg(unix)]
const NEW: &[&str] = &["new", "--background", "--", "/bin/true"];

// Keep panic paths isolated too. A failing check must not leave an interactive
// child or its hosting service running after the test loses its temporary root.
struct Running(Root);
impl std::ops::Deref for Running {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        let active = || {
            loom_platform::probe(self)
                .ok()
                .flatten()
                .is_some_and(|p| p.active)
        };
        if active() {
            let _ = Command::new(env!("CARGO_BIN_EXE_loomterm-cli"))
                .env("LOOMTERM_ROOT", self.as_os_str())
                .args(["--json", "service", "stop", "--terminate"])
                .output();
            let end = std::time::Instant::now() + std::time::Duration::from_secs(8);
            while active() && std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
}

#[test]
fn cli_alone_reports_a_missing_service_without_initializing_an_environment() {
    let root = Running(Root::new());
    let isolated = tempfile::tempdir().unwrap();
    let bin = isolated.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let source = Path::new(env!("CARGO_BIN_EXE_loomterm-cli"));
    let exe = bin.join(source.file_name().unwrap());
    fs::copy(source, &exe).unwrap();
    let invoke = |args: &[&str]| {
        let output = Command::new(&exe)
            .env("LOOMTERM_ROOT", root.as_os_str())
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    for command in ["help", "version", "schema"] {
        assert!(invoke(&[command]).get("code").is_none());
    }
    let status = invoke(STATUS);
    assert_eq!(status["service_installed"], false);
    assert_eq!(status["state"], "uninitialized");
    let e = invoke(NEW);
    assert_eq!(e["code"], "ProviderUnavailable");
    assert_eq!(e["detail"], "service_not_installed");
    assert!(!root.join("env.meta.json").exists());
    assert!(!root.join("workspace.json").exists());
    assert!(!root.join("policy.toml").exists());
}

fn set_local(root: &Path) {
    let mut policy = Policy::default();
    policy.provider.mode = ProviderMode::Local;
    fs::write(root.join("policy.toml"), toml::to_string(&policy).unwrap()).unwrap();
}

#[cfg(windows)]
#[test]
fn sharing_violation_after_launch_keeps_one_discoverable_work_item() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = Running(Root::new());
    start(&root);
    let path = root.join("workspace.json");
    // Keep both JSON documents readable for fresh CLI discovery but deny
    // delete sharing through the entire atomic rename retry interval.
    let held = fs::File::options()
        .read(true)
        .share_mode(1 | 2)
        .open(&path)
        .unwrap();
    let before = fs::read(&path).unwrap();
    let id = uuid::Uuid::now_v7().to_string();
    let args = [
        "new",
        "--request-id",
        &id,
        "--",
        "cmd.exe",
        "/d",
        "/q",
        "/k",
    ];
    let receipt = ok(&root, &args);
    drop(held);
    assert_eq!(receipt["layout_saved"], false);
    assert_eq!(receipt["storage_err"]["code"], "StorageFault");
    let terminal = receipt["terminal_id"].as_str().unwrap();
    assert_eq!(ok(&root, &["inspect", "--request-id", &id]), receipt);
    assert_eq!(ok(&root, &args), receipt);
    let status = ok(&root, STATUS);
    assert_eq!(status["storage_fault"], true);
    assert_eq!(status["surviving_ids"], serde_json::json!([terminal]));
    assert_eq!(fs::read(&path).unwrap(), before);
    let repaired = ok(&root, &["service", "stop", "--retry"]);
    assert_eq!(repaired["layout_saved"], true);
    assert_eq!(repaired["storage_fault"], false);
    assert!(fs::read_to_string(path).unwrap().contains(terminal));
    ok(&root, &["send", terminal, "exit", "--enter"]);
    ok(&root, &["wait", terminal, "--timeout", "10s"]);
    stop(&root);
}

#[test]
fn local_policy_precedes_first_launch_and_the_live_host_owns_the_route() {
    let fresh = Running(Root::new());
    set_local(&fresh);
    assert_eq!(ok(&fresh, STATUS)["provider_mode"], "local");
    err(&fresh, NEW, "ProviderUnavailable");
    assert!(!fresh.join("env.meta.json").exists());
    let root = Running(Root::new());
    let first = start(&root);
    set_local(&root);
    let live = ok(&root, STATUS);
    assert_eq!(live["instance_id"], first["instance_id"]);
    assert_eq!(live["provider_mode"], "service");
    assert_eq!(live["pending_mode"], "local");
    assert_eq!(start(&root)["instance_id"], first["instance_id"]);
    stop(&root);
    let stopped = ok(&root, STATUS);
    assert_eq!(stopped["provider_mode"], "local");
    err(&root, NEW, "ProviderUnavailable");
    assert_eq!(ok(&root, STATUS)["state"], "stopped");
}

#[test]
fn detached_work_is_reachable_during_cancellable_wait() {
    let root = Running(Root::new());
    #[cfg(windows)]
    let program = ["cmd.exe", "/d", "/q", "/k"];
    #[cfg(unix)]
    let program = ["/bin/sh", "-i"];
    let mut args = vec!["new", "--"];
    args.extend(program);
    let work = ok(&root, &args);
    let id = work["terminal_id"].as_str().unwrap();
    // The trusted launcher runs a separate client, then drops its two
    // subscriptions. The real PTY must survive loss of both views.
    let child = Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", "remote_view_client"])
        .env("R2_VIEW_ROOT", root.as_os_str())
        .env("R2_VIEW_TARGET", id)
        .output()
        .unwrap();
    assert!(child.status.success(), "{child:?}");
    assert_eq!(fs::read_to_string(root.join("views-tested")).unwrap(), id);
    let layout = ok(&root, &["layout"]);
    let tab = layout["workspace"]["tabs"][0]["id"].as_str().unwrap();
    ok(&root, &["tab", "detach", tab]);
    assert_eq!(ok(&root, &["inspect", id])["running"], true);
    ok(&root, &["service", "stop", "--wait"]);
    err(&root, NEW, "ProviderStopping");
    ok(&root, &["attach", id]);
    ok(&root, &["detach", id]);
    ok(&root, &["service", "stop", "--cancel"]);
    ok(&root, &["send", id, "exit 0", "--enter"]);
    assert_eq!(ok(&root, &["wait", id, "--timeout", "10s"])["exit_code"], 0);
    stop(&root);
}

#[test]
fn incompatible_and_interrupted_hosts_are_not_empty_or_replaceable() {
    use loom_platform::{SafeStore, endpoint, ipc::Endpoint};
    use loom_protocol::{Hello, receive, send};
    use std::time::{Duration, Instant};
    let root = Root::new();
    let mut store = SafeStore::open(&root).unwrap();
    let mut server = Endpoint::new(&endpoint(store.identity()))
        .unwrap()
        .bind()
        .unwrap();
    store.mark_running("prior-host").unwrap();
    let actions = [NEW, &["list"], &["attach", "t_old"]];
    std::thread::scope(|scope| {
        scope.spawn(move || {
            for _ in actions {
                let deadline = Instant::now() + Duration::from_secs(10);
                let mut conn = server.accept(deadline).unwrap().unwrap();
                conn.set_deadline(deadline);
                let mut hello: Hello = receive(&mut conn).unwrap();
                assert_eq!(hello.instance_id, "prior-host");
                hello.version -= 1;
                send(&mut conn, &loom_protocol::Result::Ok(hello)).unwrap();
                // A rejected handshake must not be followed by a command.
                assert!(receive::<loom_protocol::Request>(&mut conn).is_err());
            }
        });
        for action in actions {
            err(&root, action, "ProtocolMismatch");
        }
    });
    drop(store); // Simulate a process gone without mark_stopped.
    for action in actions {
        err(&root, action, "StartUnknown");
    }
    let state = loom_platform::probe(&root).unwrap().unwrap();
    assert!(!state.active && state.interrupted);
    assert_eq!(state.running_instance.as_deref(), Some("prior-host"));
}

#[test]
#[ignore = "executed by the registered test launcher"]
fn remote_view_client() {
    use loom_protocol::Action;
    let root = std::path::PathBuf::from(env::var_os("R2_VIEW_ROOT").unwrap());
    let target = env::var("R2_VIEW_TARGET").unwrap();
    let client = loom_client::RemoteBackend::connect(&root).unwrap();
    client.subscribe(&target, "editor", true).unwrap();
    client.subscribe(&target, "observer", false).unwrap();
    let resize = |view: &str, columns| Action::Resize {
        target: target.clone(),
        view_id: view.into(),
        columns,
        rows: 24,
    };
    client.request(resize("editor", 80)).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    for view in ["editor", "observer"] {
        loop {
            let frame = client.snapshot(view).unwrap();
            let grid: Value = serde_json::from_slice(frame.bytes()).unwrap();
            assert_eq!(grid["revision"], frame.header.revision);
            if grid["columns"] == 80 && grid["lines"] == 24 {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "resize did not reach {view}"
            );
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
    client
        .request(Action::Key {
            target: target.clone(),
            view_id: "editor".into(),
            key: "enter".into(),
            modifiers: 0,
        })
        .unwrap();
    assert!(client.request(resize("observer", 90)).is_err());
    fs::write(root.join("views-tested"), target).unwrap();
}
