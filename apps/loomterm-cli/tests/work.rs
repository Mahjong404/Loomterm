//! PTY child fixtures re-enter this executable by exact test name. The
//! trailing skip filter carries one absolute path as a single argv element.
mod support;

use serde_json::Value;
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::Barrier,
    thread,
    time::{Duration, Instant},
};
use support::{Root, err, ok, start, stop};

const STATUS: &[&str] = &["service", "status"];

fn within(timeout: Duration, mut predicate: impl FnMut() -> bool) {
    let end = Instant::now() + timeout;
    while !predicate() {
        assert!(Instant::now() < end, "PTY child deadline exceeded");
        thread::sleep(Duration::from_millis(20));
    }
}

fn launch(root: &Path, scenario: &str, marker: &Path, timeout: Option<&str>) -> Value {
    let exe = env::current_exe().unwrap();
    let mut args = vec!["new"];
    if let Some(limit) = timeout {
        args.extend(["--wait", "--timeout", limit]);
    } else {
        args.push("--background");
    }
    args.extend([
        "--",
        exe.to_str().unwrap(),
        "--ignored",
        "--exact",
        scenario,
        "--nocapture",
        "--test-threads=1",
        "--skip",
        marker.to_str().unwrap(),
    ]);
    if timeout.is_some() {
        err(root, &args, "WaitTimeout")
    } else {
        ok(root, &args)
    }
}

fn fixture_path() -> Option<PathBuf> {
    let mut args = env::args_os();
    args.next()?;
    for expected in ["--ignored", "--exact"] {
        if args.next()? != expected {
            return None;
        }
    }
    args.next()?;
    for expected in ["--nocapture", "--test-threads=1", "--skip"] {
        if args.next()? != expected {
            return None;
        }
    }
    let path = PathBuf::from(args.next()?);
    (path.is_absolute() && args.next().is_none()).then_some(path)
}

#[test]
#[ignore = "run inside the managed PTY"]
fn record_invocation() {
    let Some(path) = fixture_path() else { return };
    // Append once per execution. A replay after a lost wait receipt adds a
    // second record, even if the first process is still waiting for release.
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"once\n")
        .unwrap();
    within(Duration::from_secs(40), || {
        path.with_extension("go").exists()
    });
    println!("LOOM_FIXTURE_COMPLETE");
}

fn release(root: &Path, path: &Path, id: &str) -> Value {
    fs::write(path.with_extension("go"), b"go").unwrap();
    let done = ok(root, &["wait", id, "--timeout", "10s"]);
    assert_eq!(done["terminal_id"], id);
    assert_eq!(done["running"], false);
    assert_eq!(done["exit_code"], 0, "{done}");
    assert_eq!(fs::read(path).unwrap(), b"once\n");
    done
}

#[test]
fn simultaneous_launchers_share_one_instance_and_each_work_item_runs_once() {
    let fixture = Root::new();
    let root: &Path = &fixture;
    const CLIENTS: usize = 4;
    let rendezvous = Barrier::new(CLIENTS);
    let results = thread::scope(|scope| {
        let jobs: Vec<_> = (0..CLIENTS)
            .map(|index| {
                let barrier = &rendezvous;
                scope.spawn(move || {
                    let marker = root.join(format!("once {index}"));
                    barrier.wait();
                    let launched = launch(root, "record_invocation", &marker, None);
                    (marker, launched)
                })
            })
            .collect();
        jobs.into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    let status = ok(root, STATUS);
    assert_eq!(status["state"], "ready");
    assert!(status["env_id"].is_string() && status["instance_id"].is_string());
    assert_eq!(
        ok(root, &["list"])["terminals"].as_array().unwrap().len(),
        CLIENTS
    );
    let mut ids = std::collections::HashSet::new();
    for (marker, started) in &results {
        assert_eq!(started["instance_id"], status["instance_id"]);
        let id = started["terminal_id"].as_str().unwrap();
        assert!(ids.insert(id));
        let done = release(root, marker, id);
        assert_eq!(done["instance_id"], status["instance_id"]);
    }
    stop(root);
}

#[test]
fn timed_out_work_keeps_its_identity_across_waits_but_not_restarts() {
    let root = Root::new();
    let marker = root.join("delayed work");
    let timed = launch(&root, "record_invocation", &marker, Some("50ms"));
    let id = timed["target"].as_str().unwrap();
    let live = ok(&root, &["inspect", id]);
    assert_eq!(live["terminal_id"], id);
    assert_eq!(live["running"], true);
    err(&root, &["service", "stop", "--if-idle"], "Busy");
    let again = err(&root, &["wait", id, "--timeout", "50ms"], "WaitTimeout");
    assert_eq!(again["target"], id);
    let done = release(&root, &marker, id);
    assert_eq!(done["instance_id"], live["instance_id"]);
    let tail = ok(&root, &["read", id]);
    assert!(
        tail["tail"]
            .as_str()
            .unwrap()
            .contains("LOOM_FIXTURE_COMPLETE"),
        "{tail}"
    );
    stop(&root);
    start(&root);
    assert_ne!(ok(&root, STATUS)["instance_id"], live["instance_id"]);
    err(&root, &["wait", id, "--timeout", "10s"], "InstanceChanged");
    assert_eq!(fs::read(marker).unwrap(), b"once\n");
    stop(&root);
}

#[test]
fn a_failed_command_does_not_close_the_interactive_shell() {
    let root = Root::new();
    #[cfg(windows)]
    let (program, first, second, exit) = (
        &["cmd.exe", "/d", "/q", "/k"][..],
        "cmd.exe /d /c exit 23",
        "echo LOOM_NONZERO_%ERRORLEVEL%",
        "exit 0",
    );
    #[cfg(unix)]
    let (program, first, second, exit) = (
        &["/bin/sh", "-i"][..],
        "(exit 23)",
        r#"printf 'LOOM_NONZERO_%s\n' "$?""#,
        "exit 0",
    );
    let mut args = vec!["new", "--background", "--"];
    args.extend_from_slice(program);
    let shell = ok(&root, &args);
    let id = shell["terminal_id"].as_str().unwrap();
    for line in [first, second] {
        ok(&root, &["send", id, line, "--enter"]);
    }
    // Neither typed command contains the expanded marker, so echo alone
    // cannot satisfy the assertion.
    within(Duration::from_secs(10), || {
        let read = ok(&root, &["read", id]);
        assert_eq!(read["running"], true, "{read}");
        read["tail"].as_str().unwrap().contains("LOOM_NONZERO_23")
    });
    ok(&root, &["send", id, exit, "--enter"]);
    assert_eq!(ok(&root, &["wait", id, "--timeout", "10s"])["exit_code"], 0);
    stop(&root);
}

#[test]
#[ignore = "run inside the managed PTY"]
fn query_from_terminal() {
    let Some(path) = fixture_path() else { return };
    let here = path.parent().unwrap();
    let other = PathBuf::from(fs::read_to_string(&path).unwrap());
    let invoke = |target: &Path, args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_loomterm-cli"))
            .env_clear()
            .arg("--data-root")
            .arg(target)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&output.stdout)
            .unwrap_or_else(|_| panic!("missing JSON: {:?}", output))
    };
    let result = [
        invoke(here, STATUS),
        invoke(here, &["inspect", "@current"]),
        invoke(&other, STATUS),
    ];
    fs::write(
        path.with_extension("result"),
        serde_json::to_vec(&result).unwrap(),
    )
    .unwrap();
}

#[test]
fn managed_cli_with_a_clean_environment_cannot_inherit_owner_rights() {
    let here = Root::new();
    let other = Root::new();
    start(&other);
    let marker = here.join("origin evidence");
    fs::write(&marker, other.to_str().unwrap()).unwrap();
    let launched = launch(&here, "query_from_terminal", &marker, None);
    let id = launched["terminal_id"].as_str().unwrap();
    let done = ok(&here, &["wait", id, "--timeout", "20s"]);
    assert_eq!(done["exit_code"], 0, "{done}");
    let [local, current, foreign]: [Value; 3] =
        serde_json::from_slice(&fs::read(marker.with_extension("result")).unwrap()).unwrap();
    assert_eq!(local["code"], "AccessDenied", "{local}");
    assert_eq!(local["detail"], "terminal_restricted");
    assert_eq!(current["terminal_id"], id, "{current}");
    assert_eq!(foreign["code"], "AccessDenied", "{foreign}");
    assert_eq!(foreign["detail"], "unknown_principal");
    stop(&here);
    stop(&other);
}

#[test]
fn killing_one_terminal_leaves_the_other_work_running() {
    let root = Root::new();
    let left = root.join("left work");
    let right = root.join("right work");
    let first = launch(&root, "record_invocation", &left, None);
    let second = launch(&root, "record_invocation", &right, None);
    let a = first["terminal_id"].as_str().unwrap();
    let b = second["terminal_id"].as_str().unwrap();
    within(Duration::from_secs(10), || left.exists() && right.exists());
    ok(&root, &["kill", a]);
    assert_eq!(ok(&root, &["inspect", b])["running"], true);
    release(&root, &right, b);
    stop(&root);
}

#[path = "support/collaboration.rs"]
mod collaboration;
