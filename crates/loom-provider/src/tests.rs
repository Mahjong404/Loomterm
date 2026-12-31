use super::*;
use loom_core::Policy;
use loom_protocol::Action::*;
use std::fs;

fn fixture(mode: ProviderMode) -> (tempfile::TempDir, Host) {
    #[cfg(windows)]
    loomterm_runtime::term::pty::beside_test().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(
        root.join(".owner.json"),
        serde_json::to_vec(&ProcessIdentity::current().unwrap()).unwrap(),
    )
    .unwrap();
    let mut policy = Policy::default();
    policy.provider.mode = mode;
    policy_at(root, &policy);
    let host = open(root, mode);
    (dir, host)
}

fn open(root: &Path, mode: ProviderMode) -> Host {
    match mode {
        ProviderMode::Local => LocalBackend::open(root).unwrap().0,
        ProviderMode::Service => ServiceHost::open(root).unwrap().0,
    }
}

fn policy_at(root: &Path, policy: &Policy) {
    fs::write(root.join("policy.toml"), toml::to_string(policy).unwrap()).unwrap();
}
fn new_shell(root: &Path) -> loom_protocol::Action {
    #[cfg(windows)]
    let args = ["cmd.exe", "/d", "/q", "/k"];
    #[cfg(unix)]
    let args = ["/bin/sh", "-s"];
    New {
        expected_layout_rev: 0,
        argv: args.into_iter().map(String::from).collect(),
        cwd: root.to_owned(),
        background: false,
    }
}
fn call(host: &mut Host, mut action: loom_protocol::Action) -> Response {
    if let Some(rev) = action.layout_revision() {
        *rev = host.state.workspace().layout_rev;
    }
    host.direct(Request {
        request_id: Uuid::now_v7().to_string(),
        action,
    })
}
fn finish(host: &mut Host) {
    let end = Instant::now() + Duration::from_secs(15);
    while !host.stopped() {
        assert!(Instant::now() < end, "stuck drain");
        host.step().unwrap();
    }
}
const MODES: [ProviderMode; 2] = [ProviderMode::Service, ProviderMode::Local];

#[test]
fn mode_switch_preserves_owner_and_existing_work() {
    for mode in MODES {
        let (dir, mut host) = fixture(mode);
        let root = dir.path();
        assert!(Host::open(root, mode).is_err());
        let unknown = format!("t_{}_{}", host.identity().instance_id, Uuid::now_v7());
        assert_eq!(
            call(&mut host, Inspect { target: unknown })
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        assert_eq!(call(&mut host, StopIfIdle).unwrap()["drain"], "if_idle");
        let id = call(&mut host, new_shell(root)).unwrap()["terminal_id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(call(&mut host, Status).unwrap()["state"], "ready");
        assert_eq!(
            call(&mut host, StopIfIdle).unwrap_err().code,
            ErrorCode::Busy
        );
        call(&mut host, StopWait).unwrap();
        assert_eq!(
            call(&mut host, new_shell(root)).unwrap_err().code,
            ErrorCode::ProviderStopping
        );
        call(&mut host, Attach { target: id.clone() }).unwrap();
        call(&mut host, Read { target: id.clone() }).unwrap();
        call(
            &mut host,
            Send {
                target: id.clone(),
                text: "echo hello".into(),
                enter: true,
            },
        )
        .unwrap();
        let old = host.policy();
        let mut p = old.policy.clone();
        let other = if mode == ProviderMode::Local {
            ProviderMode::Service
        } else {
            ProviderMode::Local
        };
        p.provider.mode = other;
        policy_at(root, &p);
        assert_eq!(
            call(&mut host, Status).unwrap()["pending_mode"],
            serde_json::json!(other)
        );
        assert_eq!(host.policy().auth_epoch, old.auth_epoch);
        assert!(host.policy().policy_rev > old.policy_rev);
        p.access.cli_workspace_api = false;
        policy_at(root, &p);
        assert_eq!(
            call(&mut host, List).unwrap_err().code,
            ErrorCode::AccessDenied
        );
        assert!(host.policy().auth_epoch > old.auth_epoch);
        assert_eq!(call(&mut host, StopCancel).unwrap()["state"], "ready");
        p.access.cli_workspace_api = true;
        policy_at(root, &p);
        call(&mut host, StopTerminate).unwrap();
        assert_eq!(
            call(&mut host, Attach { target: id.clone() })
                .unwrap_err()
                .code,
            ErrorCode::ProviderStopping
        );
        finish(&mut host);
        drop(host);
        let mut next = open(root, other);
        assert_eq!(
            call(&mut next, Layout).unwrap()["pending"],
            serde_json::json!([id])
        );
        assert_eq!(
            call(&mut next, Inspect { target: id }).unwrap_err().code,
            ErrorCode::InstanceChanged
        );
        assert_eq!(call(&mut next, Status).unwrap()["active"], 0);
        call(&mut next, StopIfIdle).unwrap();
        finish(&mut next);
        assert_eq!(
            call(&mut next, new_shell(root)).unwrap_err().code,
            ErrorCode::ProviderStopping
        );
        drop(next);
        p.recovery.restore_workspace_layout = false;
        policy_at(root, &p);
        let mut clean = open(root, other);
        assert_eq!(
            call(&mut clean, Layout).unwrap()["pending"],
            serde_json::json!([])
        );
        clean.terminate();
        finish(&mut clean);
    }
}

#[test]
fn split_and_detach_never_terminate_work() {
    for mode in MODES {
        let (dir, mut host) = fixture(mode);
        let mut create = || {
            call(&mut host, new_shell(dir.path())).unwrap()["terminal_id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let a = create();
        let b = create();
        call(
            &mut host,
            Split {
                expected_layout_rev: 0,
                target: a.clone(),
                other: b.clone(),
            },
        )
        .unwrap();
        call(
            &mut host,
            PaneDetach {
                expected_layout_rev: 0,
                target: format!("pane_{b}"),
            },
        )
        .unwrap();
        call(
            &mut host,
            TabDetach {
                expected_layout_rev: 0,
                target: a,
            },
        )
        .unwrap();
        assert_eq!(call(&mut host, Status).unwrap()["active"], 2);
        host.terminate();
        finish(&mut host);
    }
}

#[test]
fn failed_layout_save_retains_created_process_and_retry_is_explicit() {
    for mode in MODES {
        let (dir, mut host) = fixture(mode);
        let path = dir.path().join("workspace.json");
        let original = fs::read(&path).unwrap();
        fs::write(&path, b"external edit").unwrap();
        let receipt = call(&mut host, new_shell(dir.path())).unwrap();
        assert_eq!(receipt["layout_saved"], false);
        assert!(receipt["storage_err"].is_object());
        assert_eq!(
            call(&mut host, List).unwrap()["terminals"][0],
            receipt["terminal_id"]
        );
        assert_eq!(
            call(&mut host, new_shell(dir.path())).unwrap_err().code,
            ErrorCode::StorageFault
        );
        assert!(call(&mut host, StopRetry).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"external edit");
        fs::write(&path, original).unwrap();
        assert_eq!(call(&mut host, StopRetry).unwrap()["layout_saved"], true);
        host.terminate();
        finish(&mut host);
    }
}

#[test]
fn closing_and_reopening_covers_all_eight_policy_combinations() {
    for mode in MODES {
        for restore in [true, false] {
            for cli in [true, false] {
                let (dir, mut host) = fixture(mode);
                let mut p = host.policy().policy.clone();
                p.recovery.restore_workspace_layout = restore;
                p.access.cli_workspace_api = cli;
                policy_at(dir.path(), &p);
                host.state
                    .local(
                        &host.local,
                        Request {
                            request_id: Uuid::now_v7().to_string(),
                            action: new_shell(dir.path()),
                        },
                    )
                    .unwrap();
                assert_eq!(call(&mut host, List).is_ok(), cli);
                call(&mut host, StopWait).unwrap();
                assert_eq!(call(&mut host, StopCancel).unwrap()["active"], 1);
                match mode {
                    ProviderMode::Local => {
                        let mut local = LocalBackend(host);
                        local.close();
                        host = local.0;
                    }
                    ProviderMode::Service => {
                        host.step().unwrap();
                        assert_eq!(call(&mut host, Status).unwrap()["active"], 1);
                        call(&mut host, StopTerminate).unwrap();
                    }
                }
                finish(&mut host);
                drop(host);
                let mut next = open(dir.path(), mode);
                assert_eq!(
                    next.state.store.workspace().tabs.len(),
                    usize::from(restore)
                );
                assert_eq!(call(&mut next, Status).unwrap()["active"], 0);
                next.terminate();
                finish(&mut next);
            }
        }
    }
}
#[test]
fn partial_exit_contracts_only_dead_pane_and_timeout_preserves_survivor() {
    for mode in MODES {
        let (dir, mut host) = fixture(mode);
        let mut create = || {
            call(&mut host, new_shell(dir.path())).unwrap()["terminal_id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let a = create();
        let b = create();
        call(
            &mut host,
            Split {
                expected_layout_rev: 0,
                target: a.clone(),
                other: b.clone(),
            },
        )
        .unwrap();
        call(
            &mut host,
            Close {
                target: b,
                terminate: true,
            },
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while call(&mut host, Status).unwrap()["active"] != 1 {
            assert!(Instant::now() < deadline);
            host.step().unwrap();
        }
        assert_eq!(
            layout::work(host.state.store.workspace(), &a).unwrap(),
            vec![a.clone()]
        );
        call(&mut host, StopWait).unwrap();
        host.state.expire_wait();
        let failed = call(&mut host, Status).unwrap();
        assert_eq!(failed["state"], "drain_failed");
        assert_eq!(failed["surviving_ids"], serde_json::json!([a]));
        call(&mut host, StopCancel).unwrap();
        call(
            &mut host,
            TabClose {
                expected_layout_rev: 0,
                target: a,
            },
        )
        .unwrap();
        host.terminate();
        finish(&mut host);
    }
}

#[test]
fn local_frames_retain_budget_without_copying_bytes() {
    let (dir, host) = fixture(ProviderMode::Local);
    let mut local = LocalBackend(host);
    let target = call(local.host(), new_shell(dir.path())).unwrap()["terminal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    local
        .request(Request {
            request_id: Uuid::now_v7().to_string(),
            action: Subscribe {
                target,
                view_id: "local".into(),
                control: true,
            },
        })
        .unwrap();
    let frame = local.snapshot("local").unwrap();
    assert!(Arc::ptr_eq(&frame, &frame.clone()));
    let mut frames = vec![frame];
    while let Ok(frame) = local.snapshot("local") {
        assert!(frames.len() < 32);
        frames.push(frame);
    }
    assert_eq!(frames.len(), 16);
    drop(frames);
    local.snapshot("local").unwrap();
    local.close();
    finish(local.host());
}

#[test]
fn agent_focus_requires_live_bound_view_and_exact_publication() {
    let (dir, mut host) = fixture(ProviderMode::Local);
    let target = call(&mut host, new_shell(dir.path())).unwrap()["terminal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut local = LocalBackend(host);
    let req = |action| Request {
        request_id: Uuid::now_v7().to_string(),
        action,
    };
    let view_id = "reader".to_owned();
    let subscribed = local
        .request(req(Subscribe {
            target: target.clone(),
            view_id: view_id.clone(),
            control: false,
        }))
        .unwrap();
    let emit = |seq| AgentEmit {
        target: target.clone(),
        fact: loom_core::AgentFact::Done,
        task_id: None,
        source_seq: Some(seq),
        reason: "complete".into(),
    };
    let record = |r: serde_json::Value| {
        serde_json::from_value::<loom_core::AgentStateRecord>(r["agent"].clone()).unwrap()
    };
    let first = record(local.request(req(emit(1))).unwrap());
    assert!(first.unread());
    let report = |epoch, modal_occluded, surface_ready, presented| FocusReport {
        view_id: view_id.clone(),
        presented,
        report: loom_core::FocusReport {
            gui_lease_id: subscribed["gui_lease_id"].as_str().unwrap().into(),
            window_id: "window".into(),
            tab_id: Some(target.clone()),
            pane_id: Some(format!("pane_{target}")),
            window_focused: true,
            modal_occluded,
            surface_ready,
            focus_epoch: epoch,
        },
    };
    for (n, modal, ready) in [(1, true, true), (2, false, false)] {
        let ack = local
            .request(req(report(n, modal, ready, first.read_key())))
            .unwrap();
        assert_eq!(ack["consumed"], false);
    }
    let second = record(local.request(req(emit(2))).unwrap());
    assert!(second.unread());
    let stale = local
        .request(req(report(3, false, true, first.read_key())))
        .unwrap();
    assert_eq!(stale["consumed"], false);
    assert_eq!(stale["stale"], true);
    assert!(
        local
            .request(req(report(2, false, true, second.read_key())))
            .is_err()
    );
    let queried = local
        .request(req(AgentList {
            target: Some(target.clone()),
        }))
        .unwrap();
    assert_eq!(queried["agents"][0]["unread_epoch"], second.published_epoch);
    let mut future = second.read_key();
    future.published_epoch += 1;
    assert_eq!(
        local
            .request(req(report(4, false, true, future)))
            .unwrap_err()
            .detail,
        "focus_binding"
    );
    let ack = local
        .request(req(report(5, false, true, second.read_key())))
        .unwrap();
    assert_eq!(ack["consumed"], true);
    assert!(!record(local.request(req(emit(3))).unwrap()).unread());
    let other = call(local.host(), new_shell(dir.path())).unwrap()["terminal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        local.request(req(AccessStatus)).unwrap()["simulator"],
        false
    );
    let pending = local
        .host()
        .state
        .handle(
            loom_core::Principal::TerminalPrincipal(other),
            req(Read {
                target: "@focused".into(),
            }),
        )
        .unwrap_err();
    assert_eq!(pending.detail, "approval_required");
    local
        .request(req(Unsubscribe {
            view_id: view_id.clone(),
        }))
        .unwrap();
    assert!(record(local.request(req(emit(4))).unwrap()).unread());
    let pinned = local.request(req(AccessStatus)).unwrap();
    assert_eq!(pinned["approvals"][0]["terminal_id"], target);
    assert_eq!(
        pinned["approvals"][0]["approval_id"],
        pending.request_id.unwrap()
    );
    assert!(
        local
            .request(req(Read {
                target: "@focused".into()
            }))
            .is_err()
    );
    local.close();
    finish(local.host());
}

mod desktop;
mod r3;
mod recovery;

#[test]
fn mouse_requires_live_control_even_for_wheel() {
    use loom_api::{MouseButton, MouseGesture::*, MouseInput};
    let (dir, host) = fixture(ProviderMode::Local);
    let mut local = LocalBackend(host);
    let target = call(local.host(), new_shell(dir.path())).unwrap()["terminal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let subscribe = |id: &str, control| Subscribe {
        target: target.clone(),
        view_id: id.into(),
        control,
    };
    let mouse = |id: &str, gesture| Mouse {
        target: target.clone(),
        view_id: id.into(),
        event: MouseInput {
            revision: 1,
            row: 0,
            column: 0,
            modifiers: 0,
            gesture,
        },
    };
    local.action(subscribe("reader", false)).unwrap();
    local.action(subscribe("old", true)).unwrap();
    local.action(subscribe("new", true)).unwrap();
    for gesture in [
        Press(MouseButton::Left),
        Wheel {
            steps: 1,
            alternate: false,
        },
    ] {
        for (id, code) in [
            ("reader", ErrorCode::AccessDenied),
            ("old", ErrorCode::ControlRevoked),
        ] {
            let err = local.action(mouse(id, gesture)).unwrap_err();
            assert_eq!(err.code, code);
            eprintln!("{id} {gesture:?}: {code:?}");
        }
    }
    local.close();
    finish(local.host());
}

#[cfg(windows)]
#[test]
fn conpty_wheel_is_one_report_and_local_scroll_resumes() {
    use loom_api::{MouseGesture::Wheel, MouseInput};
    let (dir, host) = fixture(ProviderMode::Local);
    let mut local = LocalBackend(host);
    let mut action = new_shell(dir.path());
    let signal = dir.path().join("finish");
    let signal_path = signal.to_str().unwrap().replace('\'', "''");
    if let New { argv, .. } = &mut action {
        // Use the exact fixture path even when PowerShell's location differs
        // from the process working directory. Do not depend on PS providers.
        let script = format!(
            r#"
 1..120 | ForEach-Object {{ [Console]::WriteLine("row$_") }}
 $e=[char]27
 [Console]::Write("$e[?1049h$e[?1000h$e[?1006h")
 while (![IO.File]::Exists('{signal_path}')) {{ [Threading.Thread]::Sleep(25) }}
 [Console]::Write("$e[?1000l$e[?1006l$e[?1049l")
 [IO.File]::WriteAllText('{signal_path}.ack', 'sent')
 [Threading.Thread]::Sleep(15000)
 "#
        );
        *argv = [
            "powershell.exe",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &script,
        ]
        .map(String::from)
        .to_vec();
    }
    let target = call(local.host(), action).unwrap()["terminal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let view_id = "control".to_string();
    local
        .action(Subscribe {
            target: target.clone(),
            view_id: view_id.clone(),
            control: true,
        })
        .unwrap();
    let wait = |local: &mut LocalBackend, tracking| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let frame = local.snapshot(&view_id).unwrap();
            if frame.modes.mouse_tracking == tracking
                && (tracking == 0 && !frame.modes.alt_screen
                    || tracking != 0 && frame.modes.mouse_format == 2)
            {
                eprintln!(
                    "modes={:?} history={} offset={}",
                    frame.modes, frame.history_size, frame.offset
                );
                break frame.revision;
            }
            assert!(
                Instant::now() < deadline,
                "{:?}, mode reset sent={}",
                frame.modes,
                signal.with_extension("ack").exists()
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    };
    let wheel = |revision| Mouse {
        target: target.clone(),
        view_id: view_id.clone(),
        event: MouseInput {
            revision,
            row: 1,
            column: 2,
            modifiers: 0,
            gesture: Wheel {
                steps: 1,
                alternate: false,
            },
        },
    };
    let rev = wait(&mut local, 2);
    let result = local.action(wheel(rev)).unwrap();
    eprintln!("wheel {result}");
    assert_eq!(result["committed_bytes"], b"\x1b[<64;3;2M".len());
    assert_eq!(local.snapshot(&view_id).unwrap().offset, 0);
    fs::write(&signal, "").unwrap();
    let rev = wait(&mut local, 0);
    let dropped = local.action(wheel(rev)).unwrap();
    assert_eq!(dropped["accepted"], false);
    local
        .action(Scroll {
            target,
            view_id: view_id.clone(),
            offset: 3,
        })
        .unwrap();
    let offset = local.snapshot(&view_id).unwrap().offset;
    eprintln!("after exit {dropped} local offset={offset}");
    assert_eq!(offset, 3);
    local.close();
    finish(local.host());
}
