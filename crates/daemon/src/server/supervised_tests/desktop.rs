use super::*;
use loomterm_runtime::term::{clipboard::Packet, pty::DesktopEvent};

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
        let Reply::GuiAttached { token, .. } =
            fixture.call(Request::GuiAttach { token: None }).reply
        else {
            panic!("attach GUI lease");
        };
        assert!(matches!(
            fixture
                .call(Request::GraphicsFocus {
                    lease: token.clone(),
                    terminal: terminal.clone(),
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
