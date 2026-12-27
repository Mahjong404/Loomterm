mod support;
use loom_platform::{
    endpoint,
    ipc::{Connection, Endpoint},
    probe,
};
use loom_protocol::{Action, Hello, Request, Response, Result, VERSION, receive, send};
use std::{
    env, fs,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};
use support::{Root, cli, err, ok, start, stop};
use uuid::Uuid;

fn handshake(root: &Path, version: u32) -> Result<Connection> {
    let p = probe(root)?.unwrap();
    let hello = Hello {
        version,
        env_id: p.identity.env_id.clone(),
        instance_id: p.running_instance.unwrap(),
    };
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut conn = Endpoint::new(&endpoint(&p.identity))
        .unwrap()
        .connect(deadline)
        .unwrap();
    conn.set_deadline(deadline);
    send(&mut conn, &hello)?;
    hello.verify(&receive::<Result<Hello>>(&mut conn)??)?;
    Ok(conn)
}

#[test]
fn idle_stop_counts_other_connections_and_negotiation_rejects_wrong_version() {
    let root = Root::new();
    let run = start(&root);
    let mismatch = handshake(&root, VERSION + 1).err().unwrap();
    assert_eq!(mismatch.code, loom_core::ErrorCode::ProtocolMismatch);
    let conn = handshake(&root, VERSION).unwrap();
    err(&root, &["service", "stop", "--if-idle"], "Busy");
    drop(conn);
    assert_eq!(
        ok(&root, &["service", "status"])["instance_id"],
        run["instance_id"]
    );
    stop(&root)
}

#[test]
#[ignore = "direct child of the registered launcher"]
fn replay_client() {
    let root = std::path::PathBuf::from(env::var_os("R1_REPLAY_ROOT").unwrap());
    let submit = |request: &Request| -> Response {
        let mut c = handshake(&root, VERSION)?;
        send(&mut c, request)?;
        receive(&mut c)?
    };
    #[cfg(windows)]
    let argv = ["cmd.exe", "/d", "/c", "echo once >> seen"];
    #[cfg(unix)]
    let argv = ["/bin/sh", "-c", "echo once >> seen"];
    let mut req = Request {
        request_id: Uuid::now_v7().to_string(),
        action: Action::New {
            expected_layout_rev: 0,
            argv: argv.into_iter().map(str::to_owned).collect(),
            cwd: root.clone(),
            background: true,
        },
    };
    let a = submit(&req).unwrap();
    assert_eq!(submit(&req).unwrap(), a);
    req.action = Action::List;
    assert_eq!(
        submit(&req).unwrap_err().code,
        loom_core::ErrorCode::Conflict
    );
    fs::write(root.join("id"), a["terminal_id"].as_str().unwrap()).unwrap();
}

#[test]
fn replay_returns_one_receipt_and_does_not_launch_a_second_process() {
    let root = Root::new();
    start(&root);
    assert!(
        Command::new(env::current_exe().unwrap())
            .args(["--ignored", "--exact", "replay_client"])
            .env("R1_REPLAY_ROOT", root.as_os_str())
            .status()
            .unwrap()
            .success()
    );
    let id = fs::read_to_string(root.join("id")).unwrap();
    ok(&root, &["wait", &id, "--timeout", "10s"]);
    assert_eq!(
        fs::read_to_string(root.join("seen")).unwrap().trim(),
        "once"
    );
    stop(&root)
}

#[test]
fn foreground_replay_after_a_lost_reply_uses_the_original_launch_arguments() {
    let root = Root::new();
    let id = Uuid::now_v7().to_string();
    #[cfg(windows)]
    let program = ["cmd.exe", "/d", "/c", "echo once >> foreground"];
    #[cfg(unix)]
    let program = ["/bin/sh", "-c", "echo once >> foreground"];
    let launch = |argv: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_loomterm-cli"));
        command
            .current_dir(&*root)
            .env("LOOMTERM_ROOT", root.as_os_str())
            .args(["new", "--request-id", &id, "--"])
            .args(argv);
        command
    };
    // Discard the first CLI's output, then recover by ID. After the process
    // exits both creating and pruning its Pane have advanced the layout.
    assert!(
        launch(&program)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    );
    let receipt = ok(&root, &["inspect", "--request-id", &id]);
    let terminal = receipt["terminal_id"].as_str().unwrap();
    ok(&root, &["wait", terminal, "--timeout", "10s"]);
    let second = launch(&program).output().unwrap();
    assert!(second.status.success(), "{second:?}");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&second.stdout).unwrap(),
        receipt
    );
    let conflict = launch(&["changed"]).output().unwrap();
    assert!(!conflict.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&conflict.stdout).unwrap()["code"],
        "Conflict"
    );
    assert_eq!(
        fs::read_to_string(root.join("foreground")).unwrap().trim(),
        "once"
    );
    stop(&root);
}

#[test]
fn bounded_result_expires_before_idle_shutdown() {
    let root = Root::new();
    let first = start(&root);
    let id = first["terminal_id"].as_str().unwrap();
    let status = ["service", "status"];
    let started = Instant::now();
    thread::sleep(Duration::from_secs(loom_protocol::RESULT_SECS + 1));
    err(&root, &["wait", id], "ResultExpired");
    assert_eq!(ok(&root, &status)["instance_id"], first["instance_id"]);
    while cli(&root, &status)["state"] != "stopped" {
        assert!(
            started.elapsed() < Duration::from_secs(70),
            "probe kept provider alive"
        );
        thread::sleep(Duration::from_secs(1));
    }
    err(&root, &["wait", id], "InstanceChanged");
    assert_eq!(ok(&root, &status)["state"], "stopped");
}

#[test]
fn offline_commands_and_explicit_targets_do_not_fall_back() {
    let root = Root::new();
    let missing = root.join("absent");
    for action in ["schema", "help", "version"] {
        ok(&missing, &[action]);
    }
    let schema = ok(&missing, &["--schema-version", "1", "schema"]);
    assert_eq!(schema["schema_version"], "1");
    assert_eq!(schema["error"]["contains_recovery_advice"], false);
    assert_eq!(schema["result_retention"]["expires_on_service_exit"], true);
    err(
        &missing,
        &["--schema-version", "999", "new"],
        "ProtocolMismatch",
    );
    for topic in ["terminal", "agent", "workspace", "remote", "access"] {
        assert_eq!(ok(&missing, &["skill", topic])["topic"], topic);
    }
    err(&missing, &["skill", "invalid"], "Conflict");
    assert!(!missing.exists());
    start(&root);
    err(&root, &["--data-root", "relative", "list"], "StorageFault");
    assert_eq!(
        ok(
            &root,
            &[
                "--data-root",
                missing.to_str().unwrap(),
                "service",
                "status"
            ]
        )["state"],
        "uninitialized"
    );
    assert!(!missing.exists());
    stop(&root)
}

#[test]
fn a_fresh_environment_requires_independent_launcher_enrollment() {
    let fixture = Root::new();
    let root = fixture.join("unregistered");
    err(&root, &["new", "--background"], "AccessDenied");
    assert!(!root.exists());
    let binary = Path::new(env!("CARGO_BIN_EXE_loomterm-cli"))
        .with_file_name(format!("loomterm-service{}", env::consts::EXE_SUFFIX));
    let output = Command::new(binary)
        .arg("--launcher-identity")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!root.exists());
    fs::create_dir(&root).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(root.join(".owner.json"), output.stdout).unwrap();
    let first = start(&root);
    let request = first["request_id"].as_str().unwrap();
    let receipt = ok(&root, &["inspect", "--request-id", request]);
    assert_eq!(receipt["terminal_id"], first["terminal_id"]);
    err(
        &root,
        &["inspect", "--request-id", &Uuid::now_v7().to_string()],
        "DeliveryUnknown",
    );
    #[cfg(windows)]
    let program = ["cmd.exe", "/d", "/c", "exit 0"];
    #[cfg(unix)]
    let program = ["/bin/sh", "-c", "exit 0"];
    let mut args = vec!["new", "--background", "--"];
    args.extend(program);
    let background = ok(&root, &args);
    let key = background["request_id"].as_str().unwrap();
    assert_eq!(ok(&root, &["inspect", "--request-id", key]), background);
    let result = ok(
        &root,
        &[
            "wait",
            background["terminal_id"].as_str().unwrap(),
            "--timeout",
            "5s",
        ],
    );
    assert_eq!(result["exit_code"], 0, "{result}");
    stop(&root)
}
