use std::{
    env, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, bail, ensure};

use crate::{
    REQUEST_TIME, STOP_TIME,
    platform::{self, Endpoint},
    protocol::{self, Answer, Call, Lifecycle, Outcome, Phase, Reply, Request, Response},
};

pub struct Client {
    root: PathBuf,
    endpoint: Endpoint,
    next: AtomicU64,
}

impl Client {
    pub fn new(root: PathBuf) -> io::Result<Self> {
        let endpoint = Endpoint::new(&root)?;
        Ok(Self {
            root,
            endpoint,
            next: AtomicU64::new(1),
        })
    }

    pub fn request(&self, request: Request) -> io::Result<Response> {
        let stop = matches!(request, Request::Stop);
        let limit = if stop {
            STOP_TIME + 2 * REQUEST_TIME
        } else {
            REQUEST_TIME
        };
        let response = self.exchange(request, Instant::now() + limit)?;
        if stop
            && matches!(
                response.reply,
                Reply::Status {
                    phase: Phase::Stopped,
                    ..
                }
            )
        {
            self.await_exit(&response.instance.id)?;
        }
        Ok(response)
    }

    pub fn start(&self, executable: &Path, idle: Duration) -> anyhow::Result<Response> {
        self.start_with_policy(executable, idle, false)
    }

    pub fn start_independent(&self, executable: &Path, idle: Duration) -> anyhow::Result<Response> {
        self.start_with_policy(executable, idle, true)
    }

    fn start_with_policy(
        &self,
        executable: &Path,
        idle: Duration,
        require_independent: bool,
    ) -> anyhow::Result<Response> {
        let deadline = Instant::now() + Duration::from_secs(12);
        let mut child = None;
        loop {
            match self.exchange(Request::Status, attempt(deadline)) {
                Ok(response) => match response.reply {
                    Reply::Status {
                        phase: Phase::Ready,
                        ..
                    } => {
                        ensure!(
                            !require_independent
                                || response.instance.lifecycle == Lifecycle::Independent,
                            "running Daemon reports lifecycle {:?}; an independent instance was required",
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
                        let mut command = Command::new(executable);
                        command
                            .arg("--state-dir")
                            .arg(&self.root)
                            .arg("--idle-seconds")
                            .arg(idle.as_secs().to_string())
                            .arg("serve")
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null());
                        if require_independent {
                            command.arg("--require-independent");
                        }
                        child = Some(
                            platform::spawn_detached(&mut command, require_independent).context(
                                if require_independent {
                                    "start independent Daemon process"
                                } else {
                                    "start Daemon process"
                                },
                            )?,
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
                child = None;
            }
            retry(deadline).context("Daemon did not become ready")?;
        }
    }

    pub(crate) fn exchange(&self, request: Request, deadline: Instant) -> io::Result<Response> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut connection = self.endpoint.connect(deadline)?;
        connection.set_deadline(deadline);
        protocol::write(
            &mut connection,
            &Call {
                jsonrpc: "2.0".into(),
                id,
                request,
            },
        )?;
        let answer: Answer = protocol::read(&mut connection)?;
        if answer.jsonrpc != "2.0" || answer.id != id {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unmatched JSON RPC response",
            ));
        }
        Ok(Response {
            instance: answer.instance,
            reply: match answer.outcome {
                Outcome::Result(reply) => reply,
                Outcome::Error { code, message } => Reply::Error { code, message },
            },
        })
    }

    fn await_exit(&self, stopped: &str) -> io::Result<()> {
        let deadline = Instant::now() + 2 * REQUEST_TIME;
        loop {
            match self.exchange(Request::Status, attempt(deadline)) {
                Ok(response) if response.instance.id != stopped => return Ok(()),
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
                Err(error) => return Err(error),
            }
            retry(deadline)?;
        }
    }
}

pub fn default_root() -> anyhow::Result<PathBuf> {
    let base = if let Some(root) = env::var_os("LOOMTERM_ROOT") {
        let root = PathBuf::from(root);
        ensure!(root.is_absolute(), "LOOMTERM_ROOT must be an absolute path");
        root.join("data")
    } else {
        dirs::data_local_dir().context("platform has no local data directory")?
    };
    Ok(base.join("Loomterm").join("daemon"))
}

pub(crate) fn unavailable(error: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        error.kind(),
        NotFound
            | ConnectionRefused
            | ConnectionReset
            | BrokenPipe
            | UnexpectedEof
            | TimedOut
            | WouldBlock
    )
}

fn attempt(deadline: Instant) -> Instant {
    deadline.min(Instant::now() + Duration::from_millis(250))
}

pub(crate) fn retry(deadline: Instant) -> io::Result<()> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Daemon deadline expired",
        ));
    }
    thread::sleep(remaining.min(Duration::from_millis(25)));
    Ok(())
}
