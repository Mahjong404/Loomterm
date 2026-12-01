use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    task::{Wake, Waker},
    time::{Duration, Instant},
};

use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Line, Point},
};
use anyhow::{Context, ensure};
use loomterm_runtime::term::{Pty, RuntimeConfig, ShutdownOutcome, TerminalPalette, shell, spawn};

use crate::{
    platform::WakeHandle,
    protocol::{TerminalState, TerminalStatus},
};

const COLUMNS: usize = 80;
const ROWS: usize = 24;
const RECENT_EXITS: usize = 32;

struct Terminal {
    pty: Pty,
    stopping: bool,
}

struct Completion {
    terminal: u64,
    sender: Sender<u64>,
    wake: WakeHandle,
}

impl Wake for Completion {
    fn wake(self: Arc<Self>) {
        if self.sender.send(self.terminal).is_ok() {
            self.wake.wake();
        }
    }
}

pub(crate) struct Registry {
    instance: String,
    terminals: HashMap<u64, Terminal>,
    recent: VecDeque<(u64, TerminalStatus)>,
    next_terminal: u64,
    completed: Receiver<u64>,
    completion: Sender<u64>,
    wake: WakeHandle,
    integration_dir: PathBuf,
    integrated: bool,
}

impl Registry {
    pub(crate) fn new(instance: String, wake: WakeHandle, integration_dir: PathBuf) -> Self {
        let (completion, completed) = mpsc::channel();
        Self {
            instance,
            terminals: HashMap::new(),
            recent: VecDeque::new(),
            next_terminal: 1,
            completed,
            completion,
            wake,
            integration_dir,
            integrated: false,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.terminals.len()
    }

    pub(crate) fn create(
        &mut self,
        cwd: PathBuf,
        program: &[String],
    ) -> anyhow::Result<TerminalStatus> {
        ensure!(
            cwd.is_absolute(),
            "Terminal working directory must be absolute"
        );
        ensure!(cwd.is_dir(), "Terminal working directory does not exist");
        let terminal = self.next_terminal;
        self.next_terminal = terminal.checked_add(1).context("Terminal IDs exhausted")?;
        let launch = if let Some((program, arguments)) = program.split_first() {
            shell::command(program, arguments, cwd)?
        } else {
            if !self.integrated {
                shell::install(&self.integration_dir)?;
                self.integrated = true;
            }
            shell::launch("", &[], cwd, &self.integration_dir)?
        };
        let (pty, events) = spawn(
            &launch,
            (COLUMNS, ROWS),
            (8, 16),
            RuntimeConfig::default(),
            TerminalPalette::default(),
        )?;
        drop(events);
        pty.wake_on_shutdown(Waker::from(Arc::new(Completion {
            terminal,
            sender: self.completion.clone(),
            wake: self.wake.clone(),
        })));
        let status = self.status(terminal, &pty, TerminalState::Running, false);
        self.terminals.insert(
            terminal,
            Terminal {
                pty,
                stopping: false,
            },
        );
        Ok(status)
    }

    pub(crate) fn inspect(&self, id: &str) -> anyhow::Result<TerminalStatus> {
        let id = self.terminal_id(id)?;
        if let Some((_, status)) = self.recent.iter().find(|entry| entry.0 == id) {
            return Ok(status.clone());
        }
        let terminal = self.terminals.get(&id).context("Unknown Terminal ID")?;
        Ok(self.status(id, &terminal.pty, terminal.state(), true))
    }

    pub(crate) fn close(&mut self, id: &str) -> anyhow::Result<TerminalStatus> {
        let number = self.terminal_id(id)?;
        if let Some(terminal) = self.terminals.get_mut(&number) {
            terminal.stop();
        }
        self.inspect(id)
    }

    pub(crate) fn stop_all(&mut self) {
        for terminal in self.terminals.values_mut() {
            terminal.stop();
        }
    }

    pub(crate) fn wait_after_endpoint_loss(&mut self, timeout: Duration) -> anyhow::Result<()> {
        let deadline = Instant::now() + timeout;
        let mut warned = false;
        let mut failure = None;
        while !self.terminals.is_empty() {
            let id = if warned {
                self.completed
                    .recv()
                    .expect("Registry owns a completion sender")
            } else {
                match self
                    .completed
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                {
                    Ok(id) => id,
                    Err(RecvTimeoutError::Timeout) => {
                        eprintln!(
                            "loomterm-daemon: endpoint lost, still reclaiming Terminal resources"
                        );
                        warned = true;
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        unreachable!("Registry owns a completion sender")
                    }
                }
            };
            let terminal = self
                .terminals
                .remove(&id)
                .expect("registered Terminal completion");
            if let Some(ShutdownOutcome::Failed(message)) =
                terminal.pty.wait_for_shutdown(Duration::ZERO)
            {
                failure
                    .get_or_insert_with(|| anyhow::anyhow!("Terminal shutdown failed: {message}"));
            }
        }
        failure.map_or(Ok(()), Err)
    }

    pub(crate) fn finish_completed(&mut self) -> Option<String> {
        let mut failure = None;
        while let Ok(id) = self.completed.try_recv() {
            let terminal = self
                .terminals
                .remove(&id)
                .expect("registered Terminal completion");
            let state = match terminal.pty.wait_for_shutdown(Duration::ZERO) {
                Some(ShutdownOutcome::Exited(status)) => TerminalState::Exited {
                    code: status.and_then(|status| status.code()),
                },
                Some(ShutdownOutcome::Stopped) => TerminalState::Stopped,
                Some(ShutdownOutcome::Failed(message)) => {
                    failure = Some(bounded(message.clone(), 1024));
                    TerminalState::Failed {
                        message: bounded(message, 1024),
                    }
                }
                None => unreachable!("completion arrived before Runtime shutdown"),
            };
            let status = self.status(id, &terminal.pty, state, true);
            if self.recent.len() == RECENT_EXITS {
                self.recent.pop_front();
            }
            self.recent.push_back((id, status));
        }
        failure
    }

    fn terminal_id(&self, id: &str) -> anyhow::Result<u64> {
        let (instance, terminal) = id.split_once(':').context("Invalid Terminal ID")?;
        ensure!(
            instance == self.instance,
            "Terminal belongs to a different Daemon instance"
        );
        terminal.parse().context("Invalid Terminal ID")
    }

    fn status(&self, id: u64, pty: &Pty, state: TerminalState, screen: bool) -> TerminalStatus {
        let (title, cwd) = pty.with_metadata(|metadata| {
            let (local, remote) = metadata.effective_folder();
            let cwd = remote.map(|(_, path)| path).unwrap_or(local);
            (
                bounded(metadata.title.to_string(), 256),
                bounded(cwd.to_string_lossy().into_owned(), 2048),
            )
        });
        let screen = screen.then(|| {
            let term = pty.term.lock();
            let text = term.bounds_to_string(
                Point::new(Line(0), Column(0)),
                Point::new(term.bottommost_line(), Column(term.columns() - 1)),
            );
            bounded(text, 6144)
        });
        TerminalStatus {
            terminal: format!("{}:{id}", self.instance),
            pid: pty.pid,
            state,
            title,
            cwd,
            screen,
        }
    }
}

impl Terminal {
    fn state(&self) -> TerminalState {
        if self.stopping {
            TerminalState::Stopping
        } else {
            TerminalState::Running
        }
    }

    fn stop(&mut self) {
        if !self.stopping {
            self.pty.stop();
            self.stopping = true;
        }
    }
}

pub(crate) fn bounded(mut value: String, limit: usize) -> String {
    value.truncate(value.floor_char_boundary(limit));
    value
}
