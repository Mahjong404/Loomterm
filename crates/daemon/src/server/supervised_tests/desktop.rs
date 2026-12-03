use super::*;
use crate::protocol::NotificationReply;
use loomterm_runtime::term::{clipboard::Packet, notify::Ask, pty::DesktopEvent};

#[test]
fn osc99_replies_target_the_source_terminal_across_a_selection_change() {
    let root = env::temp_dir().join(format!("lnt-{}", &identity().unwrap().id[..12]));
    let state = root.join("state");
    let mut fixture = Fixture {
        root,
        endpoint: Endpoint::new(&state).unwrap(),
        client: RpcClient::new(state).unwrap(),
        children: Vec::new(),
    };
    fixture.start();
    until("Daemon readiness", || {
        fixture.client.request(Request::Status).ok()
    });
    let selected = fixture.create().terminal;
    let Reply::GuiAttached { token, lease_ms } = fixture.call(Request::gui_attach(None)).reply
    else {
        panic!("attach GUI lease");
    };
    let focus = |terminal: &str| {
        assert!(matches!(
            fixture
                .call(Request::GraphicsFocus {
                    lease: token.clone(),
                    terminal: Some(terminal.into()),
                })
                .reply,
            Reply::Ok
        ));
    };
    focus(&selected);
    #[cfg(windows)]
    let program = vec![
        env::var("LOOMTERM_TEST_POWERSHELL").unwrap_or_else(|_| "powershell.exe".into()),
        "-NoProfile".into(), "-NonInteractive".into(), "-Command".into(),
        r#"[Console]::WriteLine('notification-ready'); [void][Console]::ReadLine(); $e=[char]27; [Console]::Write(('{0}]99;i=test:p=alive;{0}\' -f $e)); [void][Console]::ReadLine()"#.into(),
    ];
    #[cfg(unix)]
    let program = vec![
        "/bin/sh".into(),
        "-c".into(),
        r#"printf 'notification-ready\n'; read -r line; printf '\033]99;i=test:p=alive;\033\\'; read -r line"#.into(),
    ];
    let Reply::Terminal { status } = fixture
        .call(Request::Create(LaunchSpec {
            cwd: fixture.root.clone(),
            program,
            env: Vec::new(),
            size: GridSize::default(),
            shell_integration: Some(false),
            config: None,
            palette: None,
        }))
        .reply
    else {
        panic!("create notification source");
    };
    let source = status.terminal;
    let renewal = Duration::from_millis(u64::from(lease_ms / 3));
    let mut next_renewal = Instant::now() + renewal;
    let mut renew = || {
        if Instant::now() >= next_renewal {
            let Reply::GuiAttached { token: renewed, .. } =
                fixture.call(Request::gui_attach(Some(token.clone()))).reply
            else {
                panic!("renew notification test GUI lease");
            };
            assert_eq!(renewed, token);
            next_renewal = Instant::now() + renewal;
        }
    };
    until("notification producer readiness", || {
        renew();
        let Reply::Terminal { status } = fixture
            .call(Request::Inspect {
                terminal: source.clone(),
            })
            .reply
        else {
            panic!("inspect notification source");
        };
        assert!(matches!(status.state, TerminalState::Running), "{status:?}");
        status.screen?.contains("notification-ready").then_some(())
    });
    assert!(matches!(
        fixture
            .call(Request::Input {
                terminal: source.clone(),
                bytes: b"send\r".to_vec(),
                gui: None,
            })
            .reply,
        Reply::Ok
    ));
    let event = until("OSC 99 from a background Terminal", || {
        renew();
        match fixture
            .call(Request::DesktopEvent {
                lease: token.clone(),
                terminal: selected.clone(),
            })
            .reply
        {
            Reply::Desktop { event } => event,
            reply => panic!("read desktop event: {reply:?}"),
        }
    });
    assert_eq!(event.terminal, source);
    assert!(
        matches!(event.event, DesktopEvent::Notice { ask: Ask::Alive(ref id), .. } if id == "test")
    );
    focus(&source);
    focus(&selected);
    let reply = |lease: &str, terminal: &str| {
        fixture
            .call(Request::NotificationReply {
                lease: lease.into(),
                terminal: terminal.into(),
                response: NotificationReply::Alive {
                    id: "test".into(),
                    active: vec!["post".into()],
                },
            })
            .reply
    };
    assert!(matches!(reply("expired", &source), Reply::Error { .. }));
    assert!(matches!(reply(&token, &source), Reply::Ok));
    assert!(matches!(
        reply(&token, "retired-instance:1"),
        Reply::Error { .. }
    ));
}

#[test]
fn clipboard_write_commits_once_and_requires_its_active_lease() {
    let root = env::temp_dir().join(format!("ldt-{}", &identity().unwrap().id[..12]));
    let state = root.join("state");
    let mut fixture = Fixture {
        root,
        endpoint: Endpoint::new(&state).unwrap(),
        client: RpcClient::new(state).unwrap(),
        children: Vec::new(),
    };
    fixture.start();
    until("Daemon readiness", || {
        fixture.client.request(Request::Status).ok()
    });
    #[cfg(windows)]
    let program = vec![
        env::var("LOOMTERM_TEST_POWERSHELL").unwrap_or_else(|_| "powershell.exe".into()),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-Command".into(),
        r#"$e=[char]27; while ($null -ne ($line=[Console]::ReadLine())) { foreach ($part in @('type=write:id=sample','type=wdata:mime=dGV4dC9wbGFpbg==;dGVzdA==','type=wdata')) { [Console]::Write(('{0}]5522;{1}{0}\' -f $e,$part)) } }"#.into(),
    ];
    #[cfg(unix)]
    let program = vec![
        "/bin/sh".into(),
        "-c".into(),
        r#"while read -r line; do for part in 'type=write:id=sample' 'type=wdata:mime=dGV4dC9wbGFpbg==;dGVzdA==' 'type=wdata'; do printf '\033]5522;%s\033\\' "$part"; done; done"#.into(),
    ];
    let Reply::Terminal { status } = fixture
        .call(Request::Create(LaunchSpec {
            cwd: fixture.root.clone(),
            program,
            env: Vec::new(),
            size: GridSize::default(),
            shell_integration: Some(false),
            config: None,
            palette: None,
        }))
        .reply
    else {
        panic!("create clipboard probe");
    };
    let terminal = status.terminal;
    let attach = || {
        let Reply::GuiAttached { token, .. } = fixture.call(Request::gui_attach(None)).reply else {
            panic!("attach GUI lease");
        };
        assert!(matches!(
            fixture
                .call(Request::GraphicsFocus {
                    lease: token.clone(),
                    terminal: Some(terminal.clone()),
                })
                .reply,
            Reply::Ok
        ));
        token
    };
    let collect = |lease: &str| {
        assert!(matches!(
            fixture
                .call(Request::Input {
                    terminal: terminal.clone(),
                    bytes: if cfg!(windows) { b"next\r" } else { b"next\n" }.to_vec(),
                    gui: None,
                })
                .reply,
            Reply::Ok
        ));
        let mut write = None;
        until("complete clipboard transfer", || {
            let Reply::Desktop { event } = fixture
                .call(Request::DesktopEvent {
                    lease: lease.into(),
                    terminal: terminal.clone(),
                })
                .reply
            else {
                panic!("read clipboard queue");
            };
            let request = event?;
            assert_eq!(request.terminal, terminal);
            match request.event {
                DesktopEvent::Clipboard(Packet::Write { .. }) => write = Some(request.ticket),
                DesktopEvent::Clipboard(Packet::Data { mime: None, .. }) => {
                    assert_eq!(write, Some(request.ticket));
                    return write;
                }
                _ => {}
            }
            None
        })
    };
    let commit = |lease: &str, ticket| {
        fixture
            .call(Request::DesktopCommit {
                lease: lease.into(),
                terminal: terminal.clone(),
                ticket,
            })
            .reply
    };
    let lease = attach();
    let first = collect(&lease);
    assert!(matches!(commit("invalid", first), Reply::Error { .. }));
    assert!(matches!(
        commit(&lease, first),
        Reply::DesktopCommit { millis: 1..=250 }
    ));
    assert!(matches!(commit(&lease, first), Reply::Error { .. }));
    assert!(matches!(
        fixture
            .call(Request::GuiDetach {
                token: lease.clone()
            })
            .reply,
        Reply::Ok
    ));
    let replacement = attach();
    assert!(matches!(commit(&lease, first), Reply::Error { .. }));
    assert!(matches!(commit(&replacement, first), Reply::Error { .. }));
    let pending = collect(&replacement);
    assert!(matches!(
        fixture
            .call(Request::Close {
                terminal: terminal.clone()
            })
            .reply,
        Reply::Terminal { .. }
    ));
    assert!(matches!(commit(&replacement, pending), Reply::Error { .. }));
}
