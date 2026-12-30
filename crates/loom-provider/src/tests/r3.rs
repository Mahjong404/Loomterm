use super::*;
use loom_core::Principal;
use loom_protocol::Action;

fn as_terminal(host: &mut Host, origin: &str, action: Action) -> Response {
    host.state.handle(
        Principal::TerminalPrincipal(origin.into()),
        Request {
            request_id: Uuid::now_v7().to_string(),
            action,
        },
    )
}

fn trust(host: &mut Host, origin: &str, target: &str) -> String {
    let err = as_terminal(
        host,
        origin,
        Send {
            target: target.into(),
            text: "NEVER_SUBMIT".into(),
            enter: false,
        },
    )
    .unwrap_err();
    assert_eq!(err.detail, "approval_required");
    let approval = err.request_id.unwrap();
    assert_eq!(
        call(
            host,
            AccessApprove {
                target: approval.clone(),
                mode: "once".into()
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::AccessDenied
    );
    call(
        host,
        AccessApprove {
            target: approval.clone(),
            mode: "session".into(),
        },
    )
    .unwrap();
    approval
}

#[test]
fn trust_never_delegates_control_or_replays_a_write_and_handback_is_explicit() {
    let (dir, mut host) = fixture(ProviderMode::Service);
    let mut launch = || {
        call(&mut host, new_shell(dir.path())).unwrap()["terminal_id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (src, other, id) = (launch(), launch(), launch());
    let input = || Send {
        target: id.clone(),
        text: "x".into(),
        enter: false,
    };
    assert_eq!(
        as_terminal(&mut host, &src, input()).unwrap_err().detail,
        "approval_required_no_gui"
    );
    call(&mut host, ApprovalSimulator { enabled: true }).unwrap();
    let a = trust(&mut host, &src, &id);
    let b = trust(&mut host, &other, &id);
    for action in [
        AccessStatus,
        StopTerminate,
        Kill { target: id.clone() },
        AccessHandback { target: id.clone() },
    ] {
        assert_eq!(
            as_terminal(&mut host, &src, action).unwrap_err().code,
            ErrorCode::AccessDenied
        );
    }
    let read = || Read { target: id.clone() };
    assert!(
        !as_terminal(&mut host, &src, read()).unwrap()["tail"]
            .as_str()
            .unwrap()
            .contains("NEVER_SUBMIT")
    );
    assert_eq!(
        as_terminal(&mut host, &src, input()).unwrap()["committed_bytes"],
        1
    );
    let control = call(&mut host, read()).unwrap()["control"]["control_epoch"].clone();
    call(&mut host, AccessRevoke { target: b }).unwrap();
    let mut policy = host.policy().policy.clone();
    policy.service_ui.show_tray_icon = true;
    policy_at(dir.path(), &policy);
    as_terminal(&mut host, &src, input()).unwrap();
    assert_eq!(
        call(&mut host, read()).unwrap()["control"]["control_epoch"],
        control
    );
    call(&mut host, Attach { target: id.clone() }).unwrap();
    call(&mut host, Detach { target: id.clone() }).unwrap();
    assert_eq!(
        as_terminal(&mut host, &src, input()).unwrap_err().detail,
        "human_control"
    );
    call(&mut host, AccessHandback { target: id.clone() }).unwrap();
    as_terminal(&mut host, &src, input()).unwrap();
    let epoch = host.policy().auth_epoch;
    call(&mut host, AccessRevoke { target: a }).unwrap();
    assert!(host.policy().auth_epoch > epoch);
    assert_eq!(
        as_terminal(
            &mut host,
            &src,
            ReadResult {
                target: id.clone(),
                command_id: "r_1".into()
            }
        )
        .unwrap_err()
        .code,
        ErrorCode::AccessDenied
    );
    assert_eq!(
        as_terminal(&mut host, &src, List).unwrap_err().code,
        ErrorCode::AccessDenied
    );
    host.terminate();
    finish(&mut host);
}

#[test]
fn busy_shell_and_cursor_expiry_never_trigger_fallback() {
    let (dir, mut host) = fixture(ProviderMode::Local);
    let id = call(&mut host, new_shell(dir.path())).unwrap()["terminal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let err = call(
        &mut host,
        Run {
            target: id.clone(),
            command: "echo DONT_RUN".into(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::Busy);
    let watch = |cursor| Watch {
        target: Some(id.clone()),
        timeout_ms: 0,
        cursor,
    };
    assert_eq!(
        call(&mut host, watch(Some("previous:0".into())))
            .unwrap_err()
            .code,
        ErrorCode::CursorExpired
    );
    let snapshot = call(&mut host, watch(None)).unwrap();
    assert_eq!(snapshot["events"][0]["kind"], "snapshot");
    let cursor = snapshot["cursor"].as_str().unwrap().to_owned();
    call(&mut host, Attach { target: id.clone() }).unwrap();
    let events = call(&mut host, watch(Some(cursor))).unwrap();
    // The shell may write its prompt after the snapshot. The first
    // control event must still be this takeover, exactly once.
    let control: Vec<_> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] != "output")
        .collect();
    assert_eq!(control.len(), 1);
    assert_eq!(control[0]["kind"], "takeover");
    assert_eq!(control[0]["terminal_id"], id);
    assert_eq!(
        call(&mut host, List).unwrap()["terminals"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    host.terminate();
    finish(&mut host);
}

#[test]
fn lost_interactive_lease_releases_holder_but_keeps_human_override() {
    let (dir, mut host) = fixture(ProviderMode::Local);
    let id = call(&mut host, new_shell(dir.path())).unwrap()["terminal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let lease = crate::Lease::new();
    let view = "test-view".to_string();
    let request = |action| Request {
        request_id: Uuid::now_v7().to_string(),
        action,
    };
    host.state
        .local(
            &lease,
            request(AttachView {
                target: id.clone(),
                view_id: view.clone(),
                mode: "request".into(),
            }),
        )
        .unwrap();
    assert_eq!(
        host.state
            .local(&lease, request(RenewMedia { view_id: view }))
            .unwrap_err()
            .code,
        ErrorCode::AccessDenied
    );
    lease.revoke();
    let status = call(&mut host, Inspect { target: id.clone() }).unwrap();
    assert!(status["control"]["holder"].is_null());
    assert_eq!(status["control"]["human_override_locked"], true);
    let handback = call(&mut host, AccessHandback { target: id }).unwrap();
    assert_eq!(handback["human_override_locked"], false);
    host.terminate();
    finish(&mut host);
}

#[test]
fn set_scrollback_validates_limit_and_updates_state() {
    let (_dir, mut host) = fixture(ProviderMode::Local);
    assert_eq!(
        call(&mut host, SetScrollback { lines: 100_001 })
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert_eq!(
        call(&mut host, SetScrollback { lines: 50_000 }).unwrap()["scrollback"],
        50_000
    );
    host.terminate();
    finish(&mut host);
}
