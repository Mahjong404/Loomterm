//! User-level owner of Loomterm terminal runtimes.

mod platform;
mod protocol;
mod registry;
mod server;

use std::{
    env,
    ffi::OsString,
    io,
    path::PathBuf,
    process::{Command, ExitCode, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, bail, ensure};

use crate::{
    platform::Endpoint,
    protocol::{Phase, Reply, Request, Response},
};

const REQUEST_TIME: Duration = Duration::from_secs(2);
const READY_TIME: Duration = Duration::from_secs(12);
const EXIT_TIME: Duration = REQUEST_TIME.saturating_mul(2);
const IDLE_TIME: Duration = Duration::from_secs(60);
const RETRY_INTERVAL: Duration = Duration::from_millis(25);
const USAGE: &str = "loomterm-daemon [--state-dir DIR] [--idle-seconds SECONDS] \
                     <start [--require-independent]|status|stop|new [--cwd DIR] [-- PROGRAM ARGS...]|inspect ID|close ID>";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("loomterm-daemon: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> anyhow::Result<()> {
    let cli = Cli::parse()?;
    let endpoint = Endpoint::new(&cli.root).context("prepare Daemon endpoint")?;
    if matches!(cli.command, CliCommand::Serve) {
        if cli.require_independent {
            platform::lifecycle(true).context("verify Daemon lifecycle")?;
        }
        return server::run(&endpoint, cli.root.join("shell-integration"), cli.idle);
    }

    let response = match &cli.command {
        CliCommand::Serve => unreachable!(),
        CliCommand::Start => cli.start(&endpoint)?,
        CliCommand::Request(request) => {
            if matches!(request, Request::Create { .. }) {
                cli.start(&endpoint)?;
            }
            let wait = if matches!(request, Request::Stop) {
                server::STOP_TIME + EXIT_TIME
            } else {
                REQUEST_TIME
            };
            let response = exchange(&endpoint, request, Instant::now() + wait)
                .context("contact Loomterm Daemon")?;
            if matches!(
                response.reply,
                Reply::Status {
                    phase: Phase::Stopped,
                    ..
                }
            ) {
                await_exit(&endpoint, &response)?;
            }
            response
        }
    };
    if let Reply::Error { message } = &response.reply {
        bail!("{message}");
    }
    println!("{}", serde_json::to_string(&response)?);
    Ok(())
}

enum CliCommand {
    Serve,
    Start,
    Request(Request),
}

struct Cli {
    root: PathBuf,
    idle: Duration,
    require_independent: bool,
    command: CliCommand,
}

impl Cli {
    fn parse() -> anyhow::Result<Self> {
        let mut root = None;
        let mut idle = IDLE_TIME;
        let mut arguments = env::args_os().skip(1);
        let command = loop {
            match arguments.next().as_deref().and_then(|arg| arg.to_str()) {
                Some("--state-dir") => {
                    root = Some(std::path::absolute(
                        arguments.next().context("missing state directory")?,
                    )?);
                }
                Some("--idle-seconds") => {
                    let seconds: u64 = utf8(arguments.next().context("missing idle duration")?)?
                        .parse()
                        .context("invalid idle duration")?;
                    ensure!(
                        (1..=3600).contains(&seconds),
                        "idle duration must be between 1 and 3600 seconds"
                    );
                    idle = Duration::from_secs(seconds);
                }
                Some("serve") => break CliCommand::Serve,
                Some("start") => break CliCommand::Start,
                Some("status") => break CliCommand::Request(Request::Status),
                Some("stop") => break CliCommand::Request(Request::Stop),
                Some("inspect") => {
                    let terminal = utf8(arguments.next().context("missing Terminal ID")?)?;
                    break CliCommand::Request(Request::Inspect { terminal });
                }
                Some("close") => {
                    let terminal = utf8(arguments.next().context("missing Terminal ID")?)?;
                    break CliCommand::Request(Request::Close { terminal });
                }
                Some("new") => {
                    let mut cwd = env::current_dir()?;
                    let mut program = Vec::new();
                    while let Some(option) = arguments.next() {
                        match option.to_str() {
                            Some("--cwd") => {
                                cwd = std::path::absolute(
                                    arguments.next().context("missing working directory")?,
                                )?
                            }
                            Some("--") => {
                                program = arguments
                                    .by_ref()
                                    .map(utf8)
                                    .collect::<anyhow::Result<_>>()?;
                                ensure!(!program.is_empty(), "missing program after --");
                                break;
                            }
                            _ => bail!("use `new [--cwd DIR] [-- PROGRAM ARGS...]`"),
                        }
                    }
                    break CliCommand::Request(Request::Create { cwd, program });
                }
                _ => bail!("{USAGE}"),
            }
        };
        let require_independent = match arguments.next() {
            Some(arg)
                if arg == "--require-independent"
                    && matches!(command, CliCommand::Start | CliCommand::Serve) =>
            {
                true
            }
            None => false,
            _ => bail!("{USAGE}"),
        };
        ensure!(arguments.next().is_none(), "unexpected argument; {USAGE}");
        let root = match root {
            Some(root) => root,
            None => default_root()?,
        };
        Ok(Self {
            root,
            idle,
            require_independent,
            command,
        })
    }

    fn start(&self, endpoint: &Endpoint) -> anyhow::Result<Response> {
        let deadline = Instant::now() + READY_TIME;
        let mut child = None;
        loop {
            match exchange(endpoint, &Request::Status, attempt(deadline)) {
                Ok(response) => match response.reply {
                    Reply::Status {
                        phase: Phase::Ready,
                        ..
                    } => {
                        ensure!(
                            !self.require_independent
                                || response.instance.lifecycle == protocol::Lifecycle::Independent,
                            "running Daemon lifecycle is {:?}; an independent instance was required",
                            response.instance.lifecycle
                        );
                        return Ok(response);
                    }
                    Reply::Status {
                        phase: Phase::Stopping,
                        ..
                    } => (),
                    _ => bail!("unexpected Daemon startup response"),
                },
                Err(error) if unavailable(&error) => {
                    if child.is_none() {
                        let mut command = Command::new(env::current_exe()?);
                        command
                            .arg("--state-dir")
                            .arg(&self.root)
                            .arg("--idle-seconds")
                            .arg(self.idle.as_secs().to_string())
                            .arg("serve")
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null());
                        if self.require_independent {
                            command.arg("--require-independent");
                        }
                        child = Some(
                            platform::spawn_detached(&mut command, self.require_independent)
                                .context(if self.require_independent {
                                    "start independent Daemon process"
                                } else {
                                    "start Daemon process"
                                })?,
                        );
                    }
                }
                Err(error) => return Err(error).context("identify the existing Daemon"),
            }
            if let Some(launcher) = child.as_mut()
                && let Some(status) = launcher.try_wait()?
            {
                ensure!(
                    status.success(),
                    "Daemon failed before reporting readiness ({status})"
                );
                // A successful contender can have lost the endpoint to a Daemon that
                // went idle before we observed its readiness. Allow another election.
                child = None;
            }
            retry(deadline).context("Daemon did not become ready")?;
        }
    }
}

fn default_root() -> anyhow::Result<PathBuf> {
    let base = if let Some(root) = env::var_os("LOOMTERM_ROOT") {
        let root = PathBuf::from(root);
        ensure!(root.is_absolute(), "LOOMTERM_ROOT must be an absolute path");
        root.join("data")
    } else {
        dirs::data_local_dir().context("platform has no local data directory")?
    };
    Ok(base.join("Loomterm").join("daemon"))
}

fn utf8(argument: OsString) -> anyhow::Result<String> {
    argument
        .into_string()
        .map_err(|_| anyhow::anyhow!("argument is not valid Unicode"))
}

fn exchange(endpoint: &Endpoint, request: &Request, deadline: Instant) -> io::Result<Response> {
    let mut connection = endpoint.connect(deadline)?;
    connection.set_deadline(deadline);
    protocol::write(&mut connection, request)?;
    protocol::read(&mut connection)
}

fn unavailable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::UnexpectedEof
            | io::ErrorKind::TimedOut
            | io::ErrorKind::WouldBlock
    )
}

fn await_exit(endpoint: &Endpoint, stopped: &Response) -> anyhow::Result<()> {
    let deadline = Instant::now() + EXIT_TIME;
    loop {
        match exchange(endpoint, &Request::Status, attempt(deadline)) {
            Ok(response) if response.instance.id != stopped.instance.id => return Ok(()),
            Ok(_) => (),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(());
            }
            Err(error) if unavailable(&error) => (),
            Err(error) => return Err(error).context("confirm Daemon endpoint closure"),
        }
        retry(deadline)
            .context("Daemon released Terminals but endpoint closure was not confirmed")?;
    }
}

fn attempt(deadline: Instant) -> Instant {
    deadline.min(Instant::now() + Duration::from_millis(400))
}

fn retry(deadline: Instant) -> io::Result<()> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    thread::sleep(left.min(RETRY_INTERVAL));
    Ok(())
}
