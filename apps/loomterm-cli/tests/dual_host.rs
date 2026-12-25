//! One command matrix against the real Local harness and Service executables.
//! Cargo stages both siblings through the host packages' entry tests.
mod support;
use loom_core::{Policy, ProviderMode};
use serde_json::json;
use std::{
    env, fs,
    io::{BufRead, Write},
    path::Path,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
use support::{Root, cli, err, ok, start, stop};

const STATUS: &[&str] = &["service", "status"];
const DENIED_NEW: &[&str] = &["new", "--", "no-launch-during-drain"];
const BUDGET: Duration = Duration::from_secs(12);

fn set_mode(root: &Path, mode: ProviderMode) {
    let mut policy = Policy::default();
    policy.provider.mode = mode;
    fs::write(root.join("policy.toml"), toml::to_string(&policy).unwrap()).unwrap();
}

struct Host {
    child: Child,
    root: Root,
}

impl Host {
    fn launch(mode: ProviderMode) -> Self {
        let root = Root::new();
        set_mode(&root, mode);
        let name = match mode {
            ProviderMode::Local => "loom-local-harness",
            ProviderMode::Service => "loomterm-service",
        };
        let binary = Path::new(env!("CARGO_BIN_EXE_loomterm-cli"))
            .with_file_name(format!("{name}{}", env::consts::EXE_SUFFIX));
        let child = Command::new(&binary)
            .arg("--data-root")
            .arg(&*root)
            .env("LOOMTERM_ROOT", &*root)
            .spawn()
            .unwrap_or_else(|e| panic!("{}: {e}", binary.display()));
        let mut host = Self { child, root };
        let limit = Instant::now() + BUDGET;
        loop {
            let status = cli(&host.root, STATUS);
            if status["state"] == "ready" {
                assert_eq!(status["provider_mode"], json!(mode));
                return host;
            }
            assert!(host.child.try_wait().unwrap().is_none());
            assert!(Instant::now() < limit, "{status}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn finish(&mut self) {
        let accepted = ok(&self.root, &["service", "stop", "--terminate"]);
        assert_eq!(accepted["drain"], "terminate");
        let limit = Instant::now() + BUDGET;
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < limit);
            thread::sleep(Duration::from_millis(15));
        }
        assert!(self.child.wait().unwrap().success());
        let probe = loom_platform::probe(&self.root).unwrap().unwrap();
        assert!(!probe.active && !probe.interrupted && probe.running_instance.is_none());
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        // A failed assertion must not orphan a test PTY or a restarted host.
        let active = || loom_platform::probe(&self.root).is_ok_and(|p| p.is_some_and(|p| p.active));
        if active() {
            let _ = Command::new(env!("CARGO_BIN_EXE_loomterm-cli"))
                .args(["--json", "service", "stop", "--terminate"])
                .env("LOOMTERM_ROOT", &*self.root)
                .output();
            let end = Instant::now() + BUDGET;
            while active() && Instant::now() < end {
                thread::sleep(Duration::from_millis(20));
            }
        }
        if self.child.try_wait().is_ok_and(|s| s.is_none()) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

#[test]
#[ignore = "bounded interactive PTY fixture"]
fn interactive() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{
            ENABLE_PROCESSED_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE,
            SetConsoleCtrlHandler, SetConsoleMode,
        };
        // The runner can pass down an ignore-Ctrl+C flag. Establish the
        // fixture's interrupt contract before announcing readiness. This
        // changes only the PTY child and its own isolated console.
        // SAFETY: the borrowed input handle stays open for the fixture's life.
        unsafe {
            let input = GetStdHandle(STD_INPUT_HANDLE);
            let mut mode = 0;
            assert_ne!(GetConsoleMode(input, &mut mode), 0);
            assert_ne!(SetConsoleMode(input, mode | ENABLE_PROCESSED_INPUT), 0);
            assert_ne!(SetConsoleCtrlHandler(None, 0), 0);
        }
    }
    thread::spawn(|| {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if line == "ping" {
                println!("received-ping");
                std::io::stdout().flush().unwrap();
            }
        }
    });
    println!("input-ready");
    std::io::stdout().flush().unwrap();
    thread::sleep(Duration::from_secs(60));
}

fn expect(root: &Path, id: &str, text: &str) {
    let limit = Instant::now() + BUDGET;
    loop {
        let read = ok(root, &["read", id]);
        if read["tail"].as_str().unwrap().contains(text) {
            return;
        }
        assert!(Instant::now() < limit, "missing {text} in {read}");
        thread::sleep(Duration::from_millis(15));
    }
}

fn work(root: &Path) -> String {
    let exe = env::current_exe().unwrap();
    let value = ok(
        root,
        &[
            "new",
            "--",
            exe.to_str().unwrap(),
            "--ignored",
            "--exact",
            "interactive",
            "--nocapture",
        ],
    );
    let id = value["terminal_id"].as_str().unwrap().to_owned();
    expect(root, &id, "input-ready");
    id
}

fn split(root: &Path) -> (String, String) {
    let layout = ok(root, &["layout"]);
    let tabs = layout["workspace"]["tabs"].as_array().unwrap();
    assert_eq!(tabs.len(), 2);
    let tab = tabs[0]["id"].as_str().unwrap();
    let pane = tabs[0]["layout"]["Leaf"]["id"].as_str().unwrap();
    ok(root, &["split", tab, tabs[1]["id"].as_str().unwrap()]);
    (tab.into(), pane.into())
}

fn exited(root: &Path, id: &str) {
    let end = ok(root, &["wait", id, "--timeout", "10s"]);
    assert_eq!(end["running"], false, "{end}");
}

fn exercise(mode: ProviderMode, next: ProviderMode) {
    let mut host = Host::launch(mode);
    let root = &*host.root;
    let instance = ok(root, STATUS)["instance_id"].clone();
    let first = work(root);
    let hidden = work(root);
    let (tab, pane) = split(root);
    ok(root, &["pane", "detach", &pane]);
    ok(root, &["tab", "detach", &tab]);
    assert_eq!(ok(root, &["layout"])["workspace"]["tabs"], json!([]));
    assert_eq!(ok(root, STATUS)["active"], 2);
    err(root, &["service", "stop", "--if-idle"], "Busy");
    let wait = ok(root, &["service", "stop", "--wait"]);
    assert_eq!(wait["drain"], "wait");
    err(root, DENIED_NEW, "ProviderStopping");
    ok(root, &["attach", &hidden]);
    ok(root, &["send", &hidden, "ping", "--enter"]);
    expect(root, &hidden, "received-ping");
    ok(root, &["detach", &hidden]);
    assert_eq!(ok(root, &["service", "stop", "--cancel"])["state"], "ready");
    assert_eq!(ok(root, &["interrupt", &first])["interrupted"], first);
    exited(root, &first);

    let a = work(root);
    let b = work(root);
    let (tab, _) = split(root);
    err(root, &["tab", "close", &tab], "Conflict");
    let stopped = ok(root, &["tab", "close", &tab, "--terminate"]);
    let ids = stopped["stopping"].as_array().unwrap();
    assert_eq!(ids.len(), 2);
    for id in [&a, &b] {
        assert!(ids.contains(&json!(id)));
        exited(root, id);
    }
    assert_eq!(ok(root, &["layout"])["workspace"]["tabs"], json!([]));
    assert_eq!(ok(root, &["inspect", &hidden])["running"], true);

    set_mode(root, next);
    let pending = ok(root, STATUS);
    assert_eq!(pending["provider_mode"], json!(mode));
    assert_eq!(pending["pending_mode"], json!(next));
    match mode {
        ProviderMode::Local => {
            err(root, DENIED_NEW, "ProviderStopping");
        }
        ProviderMode::Service => assert_eq!(start(root)["instance_id"], instance),
    }
    assert_eq!(ok(root, STATUS)["instance_id"], instance);
    host.finish();
    let root = &*host.root;
    let status = ok(root, STATUS);
    assert_eq!(status["state"], "stopped");
    assert_eq!(status["provider_mode"], json!(next));
    assert_eq!(ok(root, &["list"])["state"], "stopped");
    match next {
        ProviderMode::Local => {
            err(root, DENIED_NEW, "ProviderUnavailable");
            assert_eq!(ok(root, STATUS)["state"], "stopped");
        }
        ProviderMode::Service => {
            assert_ne!(start(root)["instance_id"], instance);
            err(root, &["inspect", &hidden], "InstanceChanged");
            stop(root);
        }
    }
}

#[test]
fn local_routes_until_the_last_terminal_is_reaped() {
    exercise(ProviderMode::Local, ProviderMode::Service);
}

#[test]
fn service_routes_until_the_last_terminal_is_reaped() {
    exercise(ProviderMode::Service, ProviderMode::Local);
}
