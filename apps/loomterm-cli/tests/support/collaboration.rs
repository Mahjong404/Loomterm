use super::*;

const LIMIT: Duration = Duration::from_secs(25);

fn publish(path: &Path, data: &[u8]) {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data).unwrap();
    fs::rename(tmp, path).unwrap();
}

// Run the real CLI from inside the managed process tree, without copying
// owner credentials or relying on any inherited environment variable.
#[test]
#[ignore = "driven by managed_agent_workflow inside a PTY"]
fn managed_agent() {
    let Some(path) = fixture_path() else { return };
    for n in 0..64 {
        let signal = path.with_extension(format!("in{n}"));
        within(LIMIT, || {
            signal.exists() || path.with_extension("exit").exists()
        });
        if !signal.exists() {
            break;
        }
        let args: Vec<String> = serde_json::from_slice(&fs::read(signal).unwrap()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_loomterm-cli"))
            .env_clear()
            .arg("--data-root")
            .arg(path.parent().unwrap())
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        publish(&path.with_extension(format!("out{n}")), &output.stdout);
    }
}

#[test]
#[ignore = "driven by managed_agent_workflow inside a PTY"]
fn marked_task() {
    let Some(path) = fixture_path() else { return };
    println!("OUTSIDE_BEFORE\x1b]133;C;aid=loomterm\x07FROZEN_TEXT");
    std::io::stdout().flush().unwrap();
    within(LIMIT, || path.with_extension("advance").exists());
    println!("AFTER_SNAPSHOT");
    std::io::stdout().flush().unwrap();
    within(LIMIT, || path.with_extension("more").exists());
    println!("AFTER_APPROVAL\x1b]7502;state=blocked;task=worker;seq=1;reason=waiting\x1b\\");
    std::io::stdout().flush().unwrap();
    fs::write(path.with_extension("reported"), b"ready").unwrap();
    within(LIMIT, || path.with_extension("end").exists());
    println!("\x1b]133;D;0;aid=loomterm\x07OUTSIDE_AFTER");
    std::io::stdout().flush().unwrap();
    within(LIMIT, || path.with_extension("exit").exists());
}

struct Release(PathBuf);
impl Drop for Release {
    fn drop(&mut self) {
        for extension in ["more", "end", "exit"] {
            let _ = fs::write(self.0.with_extension(extension), b"go");
        }
    }
}

#[test]
fn managed_agent_workflow() {
    let root = Root::new();
    let agent = Release(root.join("agent"));
    let task = Release(root.join("task"));
    let launched = launch(&root, "collaboration::marked_task", &task.0, Some("50ms"));
    let t = launched["target"].as_str().unwrap();
    let src = launch(&root, "collaboration::managed_agent", &agent.0, None);
    let id = src["terminal_id"].as_str().unwrap();
    let mut sequence = 0;
    let mut invoke = |args: &[&str]| {
        let n = sequence;
        sequence += 1;
        publish(
            &agent.0.with_extension(format!("in{n}")),
            &serde_json::to_vec(args).unwrap(),
        );
        let output = agent.0.with_extension(format!("out{n}"));
        within(LIMIT, || output.exists());
        serde_json::from_slice::<Value>(&fs::read(output).unwrap()).unwrap()
    };
    assert_eq!(invoke(&["skill", "agent"])["topic"], "agent");
    assert_eq!(invoke(&["schema"])["schema_version"], "1");
    assert_eq!(invoke(STATUS)["code"], "AccessDenied");
    assert_eq!(invoke(&["inspect", "@current"])["terminal_id"], id);
    assert_eq!(invoke(&["read", t])["detail"], "approval_required_no_gui");
    assert_eq!(invoke(&["send", "@focused", "WRONG"])["code"], "NotFound");
    let fact = invoke(&[
        "agent",
        "emit",
        "--state",
        "blocked",
        "--task-id",
        "build",
        "--seq",
        "1",
        "--reason",
        "confirm",
    ]);
    assert_eq!(fact["agent"]["fact"], "Blocked");
    let fact = invoke(&[
        "agent",
        "emit",
        "--state",
        "done",
        "--task-id",
        "build",
        "--seq",
        "2",
        "--reason",
        "finished",
    ]);
    let record = &fact["agent"];
    assert_eq!(record["terminal_id"], id, "{fact}");
    assert_eq!(record["source"], "L1Emit");
    assert!(record["unread_epoch"].is_number());
    ok(&root, &["send", id, "x"]);
    assert_eq!(ok(&root, &["agent", "status", id])["agents"][0], *record);
    let read = ok(
        &root,
        &[
            "agent",
            "mark-read",
            id,
            "--session-id",
            record["session_id"].as_str().unwrap(),
            "--published-epoch",
            &record["published_epoch"].to_string(),
        ],
    );
    assert_eq!(read["consumed"], true);

    ok(&root, &["access", "simulate", "on"]);
    within(LIMIT, || {
        ok(&root, &["read", t])["tail"]
            .as_str()
            .unwrap()
            .contains("FROZEN_TEXT")
    });
    let approval = |error: Value| {
        assert_eq!(error["code"], "AccessDenied", "{error}");
        assert_eq!(error["detail"], "approval_required", "{error}");
        error["request_id"].as_str().unwrap().to_owned()
    };
    // A pending claim must keep the approval ID even as each poll gets
    // a fresh transport request. The owner can still decide after timeout.
    let pending = invoke(&["read", t, "--wait-approval", "--timeout", "350ms"]);
    assert_eq!(pending["code"], "WaitTimeout", "{pending}");
    let pending_id = pending["request_id"].as_str().unwrap();
    let status = ok(&root, &["access", "status"]);
    assert_eq!(status["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(status["approvals"][0]["approval_id"], pending_id);
    assert_eq!(status["approvals"][0]["terminal_id"], t);
    ok(&root, &["access", "deny", pending_id]);
    assert_eq!(
        invoke(&["access", "claim", pending_id])["code"],
        "AccessDenied"
    );
    let once = approval(invoke(&["read", t]));
    ok(&root, &["access", "approve", &once, "--mode", "once"]);
    fs::write(task.0.with_extension("advance"), b"go").unwrap();
    within(LIMIT, || {
        ok(&root, &["read", t])["tail"]
            .as_str()
            .unwrap()
            .contains("AFTER_SNAPSHOT")
    });
    let snapshot = invoke(&["access", "claim", &once]);
    assert_eq!(
        snapshot["frozen_lines"].as_str().unwrap().trim(),
        "FROZEN_TEXT",
        "{snapshot}"
    );
    assert_eq!(snapshot["max_reads"], 1);
    assert_eq!(invoke(&["access", "claim", &once])["code"], "AccessDenied");
    let before_disable = approval(invoke(&["read", t]));
    ok(
        &root,
        &["access", "approve", &before_disable, "--mode", "once"],
    );
    let policy = |policy: loom_core::Policy| {
        fs::write(root.join("policy.toml"), toml::to_string(&policy).unwrap()).unwrap();
        assert_eq!(
            ok(&root, &["policy", "show"])["policy"]["access"]["cli_workspace_api"],
            policy.access.cli_workspace_api
        );
    };
    policy(loom_core::Policy::restricted());
    assert_eq!(
        invoke(&["agent", "emit", "--state", "error", "--reason", "offline"])["detail"],
        "workspace_disabled"
    );
    fs::write(task.0.with_extension("more"), b"go").unwrap();
    within(LIMIT, || task.0.with_extension("reported").exists());
    err(&root, &["agent", "status", t], "AccessDenied");
    policy(loom_core::Policy::default());
    within(LIMIT, || {
        ok(&root, &["agent", "status", t])["agents"][0]["source"] == "L2Osc"
    });
    within(LIMIT, || {
        ok(&root, &["read", t])["tail"]
            .as_str()
            .unwrap()
            .contains("AFTER_APPROVAL")
    });
    // Re-enabling CLI access must not resurrect unclaimed grants.
    assert_eq!(
        invoke(&["access", "claim", &before_disable])["code"],
        "AccessDenied"
    );
    let revoked = approval(invoke(&["read", t]));
    ok(&root, &["access", "approve", &revoked, "--mode", "once"]);
    ok(&root, &["access", "revoke", &revoked]);
    assert_eq!(
        invoke(&["access", "claim", &revoked])["code"],
        "AccessDenied"
    );
    let stream = approval(invoke(&["watch", t, "--timeout", "0ms"]));
    ok(&root, &["access", "approve", &stream, "--mode", "once"]);
    let event = invoke(&["watch", &stream, "--timeout", "0ms"]);
    assert_eq!(event["command_id"], "r_1", "{event}");
    let output = event["output"].as_str().unwrap();
    assert!(output.contains("AFTER_APPROVAL") && !output.contains("OUTSIDE"));
    fs::write(task.0.with_extension("end"), b"go").unwrap();
    ok(
        &root,
        &["wait", t, "--command-id", "r_1", "--timeout", "5s"],
    );
    assert_eq!(
        invoke(&["watch", &stream, "--timeout", "0ms"])["code"],
        "AccessDenied"
    );
    err(
        &root,
        &["wait", t, "--command-id", "r_2", "--timeout", "50ms"],
        "WaitTimeout",
    );
    let grant = approval(invoke(&["send", t, "NOT_SENT"]));
    err(
        &root,
        &["access", "approve", &grant, "--mode", "once"],
        "AccessDenied",
    );
    ok(&root, &["access", "approve", &grant, "--mode", "session"]);
    assert_eq!(invoke(STATUS)["code"], "AccessDenied");
    assert_eq!(invoke(&["kill", t])["code"], "AccessDenied");
    assert_eq!(invoke(&["send", t, "X"])["committed_bytes"], 1);
    ok(&root, &["attach", t]);
    assert_eq!(ok(&root, &["detach", t])["human_override_locked"], true);
    assert_eq!(invoke(&["send", t, "Y"])["detail"], "human_control");
    ok(&root, &["access", "handback", t]);
    assert_eq!(invoke(&["send", t, "Z"])["committed_bytes"], 1);
    let result = ["read", t, "--command-id", "r_1"];
    assert!(
        invoke(&result)["output"]
            .as_str()
            .unwrap()
            .contains("FROZEN_TEXT")
    );
    ok(&root, &["access", "revoke", &grant]);
    let denied = invoke(&result);
    assert_eq!(denied["code"], "AccessDenied");
    assert!(denied.get("tail").is_none());
    drop(task);
    drop(agent);
    for target in [t, id] {
        assert_eq!(
            ok(&root, &["wait", target, "--timeout", "10s"])["exit_code"],
            0
        );
    }
    assert!(
        ok(&root, &["read", t])["tail"]
            .as_str()
            .unwrap()
            .contains("OUTSIDE_AFTER")
    );
    stop(&root);
}

#[test]
#[ignore = "driven by prompt_and_ledger inside a PTY"]
fn shell_prompt() {
    let Some(path) = fixture_path() else { return };
    print!("\x1b]133;A;aid=loomterm\x07PROMPT_READY>\x1b]133;B\x07");
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    println!(
        "\x1b]133;C;aid=loomterm\x07EXECUTED_{}\x1b]133;D;0;aid=loomterm\x07",
        line.trim()
    );
    print!("\x1b]133;A;aid=loomterm\x07NEXT_PROMPT>\x1b]133;B\x07");
    std::io::stdout().flush().unwrap();
    within(LIMIT, || path.with_extension("exit").exists());
}

#[test]
fn prompt_and_ledger() {
    let root = Root::new();
    let fixture = Release(root.join("shell"));
    let shell = launch(&root, "collaboration::shell_prompt", &fixture.0, None);
    let target = shell["terminal_id"].as_str().unwrap();
    within(LIMIT, || {
        ok(&root, &["read", target])["tail"]
            .as_str()
            .unwrap()
            .contains("PROMPT_READY")
    });
    let id = uuid::Uuid::now_v7().to_string();
    let args = ["run", target, "once", "--request-id", &id];
    let receipt = ok(&root, &args);
    assert_eq!(receipt["command_id"], "r_1");
    assert_eq!(ok(&root, &args), receipt);
    assert_eq!(ok(&root, &["inspect", "--request-id", &id]), receipt);
    err(
        &root,
        &["run", target, "changed", "--request-id", &id],
        "Conflict",
    );
    ok(
        &root,
        &["wait", target, "--command-id", "r_1", "--timeout", "5s"],
    );
    let output = ok(&root, &["read", target, "--command-id", "r_1"]);
    assert_eq!(output["output"].as_str().unwrap().trim(), "EXECUTED_once");
    within(LIMIT, || {
        ok(&root, &["read", target])["tail"]
            .as_str()
            .unwrap()
            .contains("NEXT_PROMPT")
    });
    let view = ok(&root, &["attach", target, "--read-only"]);
    assert!(view["rows"].is_array());
    ok(&root, &["send", target, "draft"]);
    err(&root, &["run", target, "never"], "Busy");
    assert_eq!(ok(&root, &["key", target, "enter"])["committed_bytes"], 1);
    drop(fixture);
    ok(&root, &["wait", target, "--timeout", "10s"]);
    stop(&root);
}

#[test]
fn groups_pages_and_mixed_batch_results() {
    let root = Root::new();
    let launch = || {
        #[cfg(windows)]
        let cmd = ["cmd.exe", "/d", "/q", "/k"];
        #[cfg(unix)]
        let cmd = ["/bin/sh", "-s"];
        let mut args = vec!["new", "--"];
        args.extend(cmd);
        ok(&root, &args)["terminal_id"].as_str().unwrap().to_owned()
    };
    let (a, b) = (launch(), launch());
    let first = ok(&root, &["list", "--limit", "1"]);
    let next = ok(
        &root,
        &[
            "list",
            "--limit",
            "1",
            "--cursor",
            first["next_cursor"].as_str().unwrap(),
        ],
    );
    assert_ne!(first["terminals"][0], next["terminals"][0]);
    assert!(next["next_cursor"].is_null());
    let group = ok(&root, &["group", "create", "dev"]);
    let g = group["group_id"].as_str().unwrap();
    ok(&root, &["group", "assign", &a, g]);
    assert_eq!(
        ok(&root, &["group", "list"])["groups"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    ok(&root, &["group", "assign", &a]);
    ok(&root, &["group", "delete", g]);
    let mixed = Command::new(env!("CARGO_BIN_EXE_loomterm-cli"))
        .env("LOOMTERM_ROOT", &*root)
        .args(["--json", "inspect", &a, "missing", &b])
        .output()
        .unwrap();
    assert!(!mixed.status.success());
    let batch: Value = serde_json::from_slice(&mixed.stdout).unwrap();
    assert_eq!(batch["items"][0]["result"]["terminal_id"], a);
    assert_eq!(batch["items"][1]["error"]["code"], "NotFound");
    assert_eq!(batch["items"][2]["result"]["terminal_id"], b);
    ok(&root, &["kill", &a, &b]);
    stop(&root);
}
