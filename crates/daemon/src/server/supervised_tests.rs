use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    process::{Child, Command, Stdio},
};

use super::*;
use crate::client::{Client as RpcClient, unavailable};
use crate::protocol::{Config, Cursor, GridSize, LaunchSpec, Palette, Response, TerminalState};

const ROOT: &str = "LOOMTERM_TEST_SUPERVISED_DAEMON_ROOT";
const IDLE: Duration = Duration::from_secs(4);
const TIMEOUT: Duration = Duration::from_secs(15);

mod desktop;
mod graphics;

#[cfg(windows)]
#[test]
fn gui_lease_client_child() {
    let Some(root) = env::var_os("LOOMTERM_TEST_GUI_LEASE_ROOT").map(PathBuf::from) else {
        return;
    };
    let client = RpcClient::new(root.join("state")).unwrap();
    let Reply::GuiAttached { token, .. } = client.request(Request::gui_attach(None)).unwrap().reply
    else {
        panic!("child acquires GUI lease");
    };
    fs::write(root.join("gui-token"), token).unwrap();
    let mut input = String::new();
    let _ = io::stdin().read_line(&mut input);
}

#[cfg(windows)]
#[test]
fn fresh_attach_reclaims_only_the_exited_gui_lease() {
    let root = env::temp_dir().join(format!("lg-{}", &identity().unwrap().id[..12]));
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
    fixture.children.push(
        Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "server::supervised_tests::gui_lease_client_child",
            ])
            .env("LOOMTERM_TEST_GUI_LEASE_ROOT", &fixture.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let stale = until("child lease token", || {
        fs::read_to_string(fixture.root.join("gui-token"))
            .ok()
            .filter(|token| token.len() == 32)
    });
    assert!(matches!(
        fixture.call(Request::gui_attach(None)).reply,
        Reply::GuiBusy { .. }
    ));
    fixture.children[1].kill().unwrap();
    fixture.children[1].wait().unwrap();

    let Reply::GuiAttached { token, .. } = fixture.call(Request::gui_attach(None)).reply else {
        panic!("new client acquires the lease after the child has exited");
    };
    assert_ne!(token, stale);
    assert!(matches!(
        fixture.call(Request::gui_attach(Some(stale))).reply,
        Reply::Error { .. }
    ));
    assert!(matches!(
        fixture.call(Request::GuiDetach { token }).reply,
        Reply::Ok
    ));
}

#[test]
fn supervised_daemon_child() {
    let Some(root) = env::var_os(ROOT).map(PathBuf::from) else {
        return;
    };
    let endpoint = Endpoint::new(&root.join("state")).unwrap();
    run(&endpoint, &root, IDLE).unwrap();
}

#[test]
fn supervised_daemon_serves_real_terminals_and_reclaims_them() {
    let root = env::temp_dir().join(format!("lds-{}", &identity().unwrap().id[..12]));
    let state = root.join("state");
    let endpoint = Endpoint::new(&state).unwrap();
    let mut fixture = Fixture {
        client: RpcClient::new(state).unwrap(),
        root,
        endpoint,
        children: Vec::new(),
    };

    fixture.start();
    fixture.start();
    let ready = until("supervised Daemon readiness", || {
        match fixture.client.request(Request::Status) {
            Ok(reply) => Some(reply),
            Err(error) if unavailable(&error) => None,
            Err(error) => panic!("connect to supervised Daemon: {error}"),
        }
    });
    assert!(matches!(
        ready.reply,
        Reply::Status {
            phase: Phase::Ready,
            terminals: 0
        }
    ));

    let winner = fixture
        .children
        .iter()
        .position(|child| child.id() == ready.instance.pid)
        .unwrap();
    let contender = 1 - winner;
    assert!(
        until("duplicate process to exit", || fixture.children[contender]
            .try_wait()
            .unwrap())
        .success()
    );
    let mut invalid = fixture
        .endpoint
        .connect(Instant::now() + REQUEST_TIME)
        .unwrap();
    invalid.write_all(&u32::MAX.to_be_bytes()).unwrap();
    drop(invalid);

    let first = fixture.create();
    let second = fixture.create();
    assert_ne!(first.terminal, second.terminal);
    assert_ne!(first.pid, second.pid);
    for terminal in [&first.terminal, &second.terminal] {
        until("real ConPTY Shell output", || {
            let status = fixture.inspect(terminal);
            status
                .screen
                .as_ref()?
                .contains("SUPERVISED_READY")
                .then_some(())
        });
    }
    let active = fixture.call(Request::Status);
    assert_eq!(ready.instance.id, active.instance.id);
    assert!(matches!(
        active.reply,
        Reply::Status {
            phase: Phase::Ready,
            terminals: 2
        }
    ));
    let changed = fixture.call(Request::Configure {
        terminal: first.terminal.clone(),
        config: Some(Config {
            scrollback: 1500,
            cursor: Cursor::Beam,
            blink: false,
        }),
        palette: Some(Palette {
            ansi: [[17, 18, 19]; 16],
            foreground: [22, 33, 44],
            background: [0, 0, 0],
            cursor: [200, 210, 220],
        }),
    });
    assert!(matches!(changed.reply, Reply::Ok));
    let resized = fixture.call(Request::Resize {
        gui: None,
        terminal: first.terminal.clone(),
        size: GridSize {
            columns: 99,
            ..GridSize::default()
        },
    });
    assert!(matches!(resized.reply, Reply::Ok));
    let sent = fixture.call(Request::Input {
        gui: None,
        terminal: first.terminal.clone(),
        bytes: if cfg!(windows) {
            b"received\r".to_vec()
        } else {
            b"received\n".to_vec()
        },
    });
    assert!(matches!(sent.reply, Reply::Ok));
    until("scoped environment and input via the PTY", || {
        let Reply::Text { text } = fixture
            .call(Request::Read {
                terminal: first.terminal.clone(),
                offset: 0,
                lines: 24,
            })
            .reply
        else {
            panic!("read first terminal")
        };
        text.contains("supervised-received").then_some(())
    });
    fixture.call(Request::Close {
        terminal: second.terminal.clone(),
    });
    until("one Shell to finish cancellation", || {
        matches!(
            fixture.inspect(&second.terminal).state,
            TerminalState::Stopped
        )
        .then_some(())
    });
    assert!(matches!(
        fixture.inspect(&first.terminal).state,
        TerminalState::Running
    ));
    fs::write(fixture.root.join("release"), b"exit").unwrap();
    let exited = until("preserved Shell state and natural exit", || {
        let status = fixture.inspect(&first.terminal);
        matches!(status.state, TerminalState::Exited { .. }).then_some(status)
    });
    assert!(matches!(
        exited.state,
        TerminalState::Exited { code: Some(37) }
    ));
    assert!(exited.screen.unwrap().contains("supervised-retained"));
    assert!(
        until("Daemon idle exit", || fixture.children[winner]
            .try_wait()
            .unwrap())
        .success()
    );

    fixture.start();
    let stopped = until("replacement Daemon stop", || {
        match fixture.client.request(Request::Stop) {
            Ok(reply) => Some(reply),
            Err(error) if unavailable(&error) => None,
            Err(error) => panic!("stop replacement Daemon: {error}"),
        }
    });
    assert_ne!(stopped.instance.id, ready.instance.id);
    assert!(matches!(
        stopped.reply,
        Reply::Status {
            phase: Phase::Stopped,
            terminals: 0
        }
    ));
    assert!(
        until("explicit Daemon exit", || fixture.children[2]
            .try_wait()
            .unwrap())
        .success()
    );
}

#[test]
fn workspace_duplicate_uses_live_local_directory_without_waiting_for_save() {
    use crate::{
        layout::Axis,
        workspace::{Edit, Workspace},
    };

    let instance = identity().unwrap();
    let root = env::temp_dir().join(format!("lwf-{}", &instance.id[..12]));
    let state = root.join("state");
    let fixture = Fixture {
        root,
        endpoint: Endpoint::new(&state).unwrap(),
        client: RpcClient::new(state).unwrap(),
        children: Vec::new(),
    };
    let local = fixture.root.join("live");
    fs::create_dir(&local).unwrap();
    let listener = fixture.endpoint.bind().unwrap();
    let mut registry = Registry::new(
        instance.id,
        listener.wake_handle(),
        fixture.root.join(loomterm_runtime::term::shell::DIRECTORY),
    );
    let desktop = Arc::new(super::desktop::Desktop::new(listener.wake_handle()));
    let mut workspace = Workspace::load(&fixture.root);
    #[cfg(windows)]
    let program = vec![
        env::var("LOOMTERM_TEST_POWERSHELL").unwrap_or_else(|_| "powershell.exe".into()),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-Command".into(),
        r#"if ((Get-Item -LiteralPath '.').Name -ne 'live') { [Console]::Write(([char]27).ToString() + ']9;9;' + (Join-Path (Get-Location).Path 'live') + [char]7 + [char]27 + ']7;file://metadata.example/home/remote' + [char]7) }; [Console]::ReadLine() > $null"#.into(),
    ];
    #[cfg(unix)]
    let program = vec![
        "/bin/sh".into(),
        "-c".into(),
        r#"if [ "${PWD##*/}" != live ]; then printf '\033]7;file://localhost%s/live\007\033]7;file://metadata.example/home/remote\007' "$PWD"; fi; IFS= read -r line"#.into(),
    ];
    let first = workspace
        .create(
            LaunchSpec {
                cwd: fixture.root.clone(),
                program,
                env: Vec::new(),
                size: GridSize::default(),
                shell_integration: Some(false),
                config: None,
                palette: None,
            },
            &mut registry,
            &desktop,
        )
        .unwrap();
    let remote = until("local and remote directory reports", || {
        let status = registry.inspect(&first.terminal, false).unwrap();
        status.remote.is_some().then_some(status)
    });
    assert_eq!(remote.cwd, "/home/remote");
    assert_eq!(remote.remote.as_ref().unwrap().host, "metadata.example");
    let local = local.canonicalize().unwrap();
    assert_eq!(
        PathBuf::from(remote.local_cwd()).canonicalize().unwrap(),
        local
    );
    let page = workspace.page(0, None).unwrap();
    let tab = page.tab.unwrap();
    let change = workspace
        .edit(
            page.revision,
            Edit::Duplicate {
                tab: tab.id,
                pane: tab.focused,
                axis: Axis::Horizontal,
            },
            &mut registry,
            &desktop,
            (None, None),
        )
        .unwrap();
    let duplicate = change.created.unwrap();
    assert_eq!(
        PathBuf::from(duplicate.local_cwd()).canonicalize().unwrap(),
        local
    );
    assert!(duplicate.remote.is_none());
    registry.stop_all();
    // Reap without draining the activity queue to exercise a coalesced folder report and exit.
    until("terminal shutdowns", || {
        let failure = registry.finish_completed(
            |status, folder| {
                if let Some(folder) = folder {
                    workspace.note_folder(&status.terminal, folder);
                }
            },
            |_| {},
        );
        assert!(failure.is_none(), "{failure:?}");
        (registry.len() == 0).then_some(())
    });
    workspace.save_folders().unwrap();
    let saved: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.root.join("workspace.json")).unwrap()).unwrap();
    let pane = tab.focused.0.to_string();
    let saved_folder = saved["layout"]["launches"][pane]["cwd"].as_str().unwrap();
    assert_eq!(PathBuf::from(saved_folder).canonicalize().unwrap(), local);
}

struct Fixture {
    root: PathBuf,
    endpoint: Endpoint,
    client: RpcClient,
    children: Vec<Child>,
}

impl Fixture {
    fn start(&mut self) {
        #[cfg(windows)]
        loomterm_runtime::term::pty::beside_test().expect("stage ConPTY before spawning the daemon");
        self.children.push(
            Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "server::supervised_tests::supervised_daemon_child",
                    "--nocapture",
                ])
                .env(ROOT, &self.root)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
    }

    fn call(&self, request: Request) -> Response {
        self.client.request(request).unwrap()
    }

    fn create(&self) -> crate::protocol::TerminalStatus {
        #[cfg(windows)]
        let program = vec![
            env::var("LOOMTERM_TEST_POWERSHELL").unwrap_or_else(|_| "powershell.exe".into()),
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-Command".into(),
            "$value='supervised-retained'; [Console]::WriteLine('SUPERVISED_READY'); $line=[Console]::ReadLine(); [Console]::WriteLine($env:LOOMTERM_PROBE + '-' + $line); $end=[DateTime]::UtcNow.AddSeconds(30); while (!(Test-Path -LiteralPath 'release') -and [DateTime]::UtcNow -lt $end) { Start-Sleep -Milliseconds 50 }; [Console]::WriteLine($value); exit 37".into(),
        ];
        #[cfg(unix)]
        let program = vec![
            "/bin/sh".into(),
            "-c".into(),
            r#"value=supervised-retained; echo SUPERVISED_READY; IFS= read -r line; echo "$LOOMTERM_PROBE-$line"; while [ ! -e release ]; do sleep 0.1; done; echo "$value"; exit 37"#.into(),
        ];
        match self
            .call(Request::Create(LaunchSpec {
                cwd: self.root.clone(),
                program,
                env: vec![("LOOMTERM_PROBE".into(), "supervised".into())],
                size: GridSize::default(),
                shell_integration: Some(false),
                config: None,
                palette: None,
            }))
            .reply
        {
            Reply::Terminal { status } => status,
            reply => panic!("create Shell: {reply:?}"),
        }
    }

    fn inspect(&self, terminal: &str) -> crate::protocol::TerminalStatus {
        match self
            .call(Request::Inspect {
                terminal: terminal.into(),
            })
            .reply
        {
            Reply::Terminal { status } => status,
            reply => panic!("inspect Shell: {reply:?}"),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::write(self.root.join("release"), b"cleanup");
        let _ = self.client.request(Request::Stop);
        for child in &mut self.children {
            if child.try_wait().ok().flatten().is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn until<T>(expectation: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "waiting for {expectation}");
        thread::sleep(Duration::from_millis(25));
    }
}
