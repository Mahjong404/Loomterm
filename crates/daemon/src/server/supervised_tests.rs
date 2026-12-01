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

#[test]
fn supervised_daemon_child() {
    let Some(root) = env::var_os(ROOT).map(PathBuf::from) else {
        return;
    };
    let endpoint = Endpoint::new(&root.join("state")).unwrap();
    run(&endpoint, root.join("shell-integration"), IDLE).unwrap();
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

struct Fixture {
    root: PathBuf,
    endpoint: Endpoint,
    client: RpcClient,
    children: Vec<Child>,
}

impl Fixture {
    fn start(&mut self) {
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
