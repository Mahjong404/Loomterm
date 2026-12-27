use super::*;
use serde_json::{Value, json};

#[test]
fn partial_launch_receipt_survives_wait_failure_and_explicit_retry() {
    for mode in MODES {
        let (dir, mut host) = fixture(mode);
        let path = dir.path().join("workspace.json");
        let original = fs::read(&path).unwrap();
        let mut changed: Value = serde_json::from_slice(&original).unwrap();
        changed["header"]["file_epoch"] = json!(99);
        let foreign = serde_json::to_vec(&changed).unwrap();
        fs::write(&path, &foreign).unwrap();
        let mut req = Request {
            request_id: Uuid::now_v7().to_string(),
            action: new_shell(dir.path()),
        };
        *req.action.layout_revision().unwrap() = host.state.workspace().layout_rev;
        let receipt = host.direct(req.clone()).unwrap();
        assert_eq!(receipt["layout_saved"], false);
        assert_eq!(receipt["storage_err"]["code"], "StorageFault");
        let id = receipt["terminal_id"].as_str().unwrap().to_owned();
        assert_eq!(
            call(
                &mut host,
                Receipt {
                    id: req.request_id.clone()
                }
            )
            .unwrap(),
            receipt
        );
        *req.action.layout_revision().unwrap() = host.state.workspace().layout_rev;
        assert_eq!(host.direct(req.clone()).unwrap(), receipt);
        if let New { background, .. } = &mut req.action {
            *background = true;
        }
        assert_eq!(host.direct(req).unwrap_err().code, ErrorCode::Conflict);
        assert_eq!(call(&mut host, List).unwrap()["terminals"], json!([id]));
        call(&mut host, StopWait).unwrap();
        let failed = call(&mut host, Status).unwrap();
        assert_eq!(failed["state"], "drain_failed");
        assert_eq!(failed["surviving_ids"], json!([id]));
        assert_eq!(failed["storage_err"], receipt["storage_err"]);
        assert_eq!(failed["layout_saved"], false);
        assert_eq!(
            call(&mut host, StopForce).unwrap_err().code,
            ErrorCode::Conflict
        );
        assert_eq!(
            call(&mut host, StopRetry).unwrap_err().code,
            ErrorCode::StorageFault
        );
        assert_eq!(fs::read(&path).unwrap(), foreign);
        fs::write(&path, original).unwrap();
        let retry = call(&mut host, StopRetry).unwrap();
        assert_eq!(retry["drain"], "wait");
        assert_eq!(retry["layout_saved"], true);
        assert!(retry["storage_err"].is_null());
        assert_eq!(retry["surviving_ids"], json!([id]));
        call(&mut host, StopTerminate).unwrap();
        finish(&mut host);
        drop(host);
        let mut next = open(dir.path(), mode);
        assert_eq!(call(&mut next, Layout).unwrap()["pending"], json!([id]));
        assert_eq!(call(&mut next, Status).unwrap()["active"], 0);
        next.terminate();
        finish(&mut next);
    }
}

#[test]
fn timeout_blocks_new_commands_and_retry_preserves_live_work() {
    for mode in MODES {
        let (dir, mut host) = fixture(mode);
        let created = call(&mut host, new_shell(dir.path())).unwrap();
        let id = created["terminal_id"].as_str().unwrap().to_owned();
        call(&mut host, StopWait).unwrap();
        host.state.expire_wait();
        let failed = call(&mut host, Status).unwrap();
        assert_eq!(failed["state"], "drain_failed");
        assert_eq!(failed["surviving_ids"], json!([id]));
        assert_eq!(failed["storage_fault"], false);
        let run = Run {
            target: id.clone(),
            command: "echo NEVER".into(),
        };
        assert_eq!(
            call(&mut host, run).unwrap_err().code,
            ErrorCode::ProviderStopping
        );
        assert_eq!(call(&mut host, StopRetry).unwrap()["drain"], "wait");
        assert_eq!(
            call(&mut host, StopCancel).unwrap()["surviving_ids"],
            json!([id])
        );
        assert_eq!(
            call(&mut host, Inspect { target: id }).unwrap()["running"],
            true
        );
        call(&mut host, StopTerminate).unwrap();
        finish(&mut host);
    }
}

#[test]
fn final_commit_fences_both_headers_and_force_keeps_the_crash_marker() {
    for mode in MODES {
        for file in ["env.meta.json", "workspace.json"] {
            for field in ["env_id", "file_epoch", "write_nonce"] {
                let (dir, mut host) = fixture(mode);
                let path = dir.path().join(file);
                let mut disk: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                disk["header"][field] = if field == "file_epoch" {
                    json!(99)
                } else {
                    json!(Uuid::now_v7().to_string())
                };
                let foreign = serde_json::to_vec(&disk).unwrap();
                fs::write(&path, &foreign).unwrap();
                let layout = dir.path().join("workspace.json");
                let before = fs::read(&layout).unwrap();
                let instance = host.identity().instance_id.clone();
                call(&mut host, StopTerminate).unwrap();
                host.step().unwrap();
                let failed = call(&mut host, Status).unwrap();
                assert_eq!(failed["state"], "drain_failed", "{file} {field}");
                assert_eq!(failed["surviving_ids"], json!([]));
                assert_eq!(failed["storage_fault"], true);
                assert_eq!(failed["storage_err"]["code"], "StorageFault");
                assert_eq!(
                    call(&mut host, StopRetry).unwrap_err().code,
                    ErrorCode::StorageFault
                );
                call(&mut host, StopCancel).unwrap();
                assert_eq!(
                    call(&mut host, new_shell(dir.path())).unwrap_err().code,
                    ErrorCode::StorageFault
                );
                call(&mut host, StopTerminate).unwrap();
                host.step().unwrap();
                let forced = call(&mut host, StopForce).unwrap();
                assert!(host.stopped());
                assert_eq!(forced["storage_fault"], true);
                drop(host);
                assert_eq!(fs::read(path).unwrap(), foreign);
                assert_eq!(fs::read(layout).unwrap(), before);
                let retained: Value = serde_json::from_slice(&before).unwrap();
                assert_eq!(retained["value"]["running_instance"], instance);
            }
        }
    }
}

#[test]
fn online_policy_draft_survives_cold_restricted_management_until_external_repair() {
    for draft in [
        "schema_version = 1\n[access]\ncli_workspace_api =",
        "schema_version = 1",
    ] {
        let (dir, mut host) = fixture(ProviderMode::Service);
        let path = dir.path().join("policy.toml");
        let before = host.policy();
        fs::write(&path, draft).unwrap();
        let online = call(&mut host, loom_protocol::Action::Policy).unwrap();
        assert_eq!(online["policy_error"]["code"], "PolicyReloadFailed");
        assert_eq!(online["cli_enabled"], false);
        assert_eq!(host.policy().policy, before.policy);
        assert_eq!(host.policy().policy_rev, before.policy_rev);
        assert_eq!(host.policy().auth_epoch, before.auth_epoch);
        assert_eq!(
            call(&mut host, List).unwrap_err().code,
            ErrorCode::AccessDenied
        );
        host.terminate();
        finish(&mut host);
        drop(host);
        let mut cold = open(dir.path(), ProviderMode::Service);
        assert_eq!(cold.policy().policy, loom_core::Policy::restricted());
        assert_eq!(
            call(&mut cold, Status).unwrap()["policy_error"]["code"],
            "PolicyReloadFailed"
        );
        assert_eq!(
            call(&mut cold, new_shell(dir.path())).unwrap_err().code,
            ErrorCode::AccessDenied
        );
        let overwrite = PolicyUpdate {
            expected_rev: cold.policy().policy_rev,
            policy: before.policy.clone(),
        };
        assert_eq!(
            call(&mut cold, overwrite).unwrap_err().code,
            ErrorCode::PolicyReloadFailed
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), draft);
        policy_at(dir.path(), &before.policy);
        assert_eq!(call(&mut cold, List).unwrap()["terminals"], json!([]));
        assert!(call(&mut cold, Status).unwrap()["policy_error"].is_null());
        cold.terminate();
        finish(&mut cold);
    }
}

#[test]
fn same_instance_history_overflow_requires_a_new_authorized_snapshot() {
    let (dir, mut host) = fixture(ProviderMode::Service);
    let terminal = call(&mut host, new_shell(dir.path())).unwrap();
    let target = terminal["terminal_id"].as_str().unwrap().to_owned();
    let watch = |cursor| Watch {
        target: Some(target.clone()),
        cursor,
        timeout_ms: 0,
    };
    let old = call(&mut host, watch(None)).unwrap();
    // Each pair publishes two events to the same 512-entry journal.
    for _ in 0..257 {
        call(&mut host, StopWait).unwrap();
        call(&mut host, StopCancel).unwrap();
    }
    let expired = watch(Some(old["cursor"].as_str().unwrap().to_owned()));
    assert_eq!(
        call(&mut host, expired).unwrap_err().code,
        ErrorCode::CursorExpired
    );
    let snapshot = call(&mut host, watch(None)).unwrap();
    assert_eq!(snapshot["events"][0]["terminals"], json!([target]));
    let resume = watch(Some(snapshot["cursor"].as_str().unwrap().to_owned()));
    call(
        &mut host,
        Attach {
            target: target.clone(),
        },
    )
    .unwrap();
    let page = call(&mut host, resume).unwrap();
    assert!(
        page["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "takeover")
    );
    policy_at(dir.path(), &loom_core::Policy::restricted());
    for action in [
        watch(None),
        ReadResult {
            target: target.clone(),
            command_id: "r_1".into(),
        },
        Read { target },
    ] {
        assert_eq!(
            call(&mut host, action).unwrap_err().code,
            ErrorCode::AccessDenied
        );
    }
    host.terminate();
    finish(&mut host);
}
