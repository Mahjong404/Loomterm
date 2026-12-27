use super::*;
use loom_protocol::Action;

fn request(action: Action) -> Request {
    Request {
        request_id: Uuid::now_v7().to_string(),
        action,
    }
}

#[test]
fn policy_update_preserves_desktop_and_rejects_cli_and_drafts() {
    let (dir, host) = fixture(ProviderMode::Local);
    let mut local = LocalBackend(host);
    let lease = local.request(request(DesktopLease)).unwrap();
    let old = local.host().policy();
    let mut policy = old.policy.clone();
    policy.service_ui.show_tray_icon = true;
    let save = |expected_rev, policy| {
        request(PolicyUpdate {
            expected_rev,
            policy,
        })
    };
    let r = local.request(save(old.policy_rev, policy.clone())).unwrap();
    assert_eq!(r["policy_rev"], old.policy_rev + 1);
    assert_eq!(r["auth_epoch"], old.auth_epoch);
    assert_eq!(
        local
            .request(save(old.policy_rev, policy.clone()))
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    policy.access.cli_workspace_api = false;
    let r = local
        .request(save(old.policy_rev + 1, policy.clone()))
        .unwrap();
    assert_eq!(r["auth_epoch"], old.auth_epoch + 1);
    assert_eq!(loom_platform::offline_policy(dir.path()).unwrap().0, policy);
    assert_eq!(
        call(local.host(), List).unwrap_err().code,
        ErrorCode::AccessDenied
    );
    local.request(request(List)).unwrap();
    local.request(request(Layout)).unwrap();
    local
        .request(request(Watch {
            target: None,
            cursor: None,
            timeout_ms: 0,
        }))
        .unwrap();
    policy.access.cli_workspace_api = true;
    local
        .request(save(old.policy_rev + 2, policy.clone()))
        .unwrap();
    let path = dir.path().join("policy.toml");
    fs::write(&path, "draft=").unwrap();
    assert_eq!(
        call(local.host(), List).unwrap_err().code,
        ErrorCode::AccessDenied
    );
    assert_eq!(
        local
            .request(save(old.policy_rev + 3, policy))
            .unwrap_err()
            .code,
        ErrorCode::PolicyReloadFailed
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "draft=");
    local.request(request(Layout)).unwrap();
    assert_eq!(local.request(request(DesktopLease)).unwrap(), lease);
    local.close();
    finish(local.host());
}

#[test]
fn live_gui_without_simulator_publishes_approval_and_cancels_on_disconnect() {
    let (dir, mut host) = fixture(ProviderMode::Service);
    let mut launch = || {
        call(&mut host, new_shell(dir.path())).unwrap()["terminal_id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (origin, target) = (launch(), launch());
    let gui = Lease::new();
    let mut desktop = |action| host.state.local(&gui, request(action)).unwrap();
    assert_eq!(desktop(AccessStatus)["simulator"], false);
    let cursor = desktop(Watch {
        target: None,
        cursor: None,
        timeout_ms: 0,
    })["cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let ask = |host: &mut Host| {
        host.state
            .handle(
                loom_core::Principal::TerminalPrincipal(origin.clone()),
                request(Read {
                    target: target.clone(),
                }),
            )
            .unwrap_err()
    };
    let approval = ask(&mut host);
    assert_eq!(approval.detail, "approval_required");
    let events = call(
        &mut host,
        Watch {
            target: None,
            cursor: Some(cursor),
            timeout_ms: 0,
        },
    )
    .unwrap();
    assert!(
        events["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "approval")
    );
    call(
        &mut host,
        AccessApprove {
            target: approval.request_id.unwrap(),
            mode: "session".into(),
        },
    )
    .unwrap();
    assert_eq!(
        call(
            &mut host,
            AccessRevoke {
                target: "@all".into()
            }
        )
        .unwrap()["revoked"],
        1
    );
    assert_eq!(ask(&mut host).detail, "approval_required");
    gui.revoke();
    assert_eq!(ask(&mut host).detail, "approval_required_no_gui");
    assert_eq!(
        call(&mut host, AccessStatus).unwrap()["approvals"],
        serde_json::json!([])
    );
    host.terminate();
    finish(&mut host);
}
