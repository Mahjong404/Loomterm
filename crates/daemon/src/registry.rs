use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    task::{Wake, Waker},
    time::{Duration, Instant},
};

use alacritty_terminal::{
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point},
};
use anyhow::{Context, ensure};
use loomterm_runtime::term::{Pty, Shell, ShutdownOutcome, State, pty::spawn_with_desktop};

use crate::{
    platform::WakeHandle,
    protocol::{AgentPhase, LaunchSpec, RemoteFolder, ShellPhase, TerminalState, TerminalStatus},
    server::desktop::Desktop,
    surface::{ImagePage, Publisher, Surface, SurfaceChunk, SurfaceUpdate},
};

mod controls;
mod herdr;
pub(crate) mod search;

const RECENT_EXITS: usize = 32;
const MAX_STATUS_TITLE: usize = 256;
const MAX_STATUS_PATH: usize = 2048;
const MAX_STATUS_HOST: usize = 256;

struct Terminal {
    pty: Pty,
    search: Option<search::Search>,
    search_epoch: u64,
    stopping: bool,
    activity: Arc<Activity>,
    metadata_revision: u64,
}

pub(crate) struct TerminalActivity {
    pub terminal: String,
    pub metadata_changed: bool,
    pub folder: Option<PathBuf>,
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

struct Activity {
    terminal: u64,
    pending: AtomicBool,
    grid_epoch: AtomicU64,
    sender: Sender<u64>,
    wake: WakeHandle,
}

impl Activity {
    fn grid_changed(&self) {
        self.grid_epoch.fetch_add(1, Ordering::Relaxed);
        self.mark();
    }

    fn grid_epoch(&self) -> u64 {
        self.grid_epoch.load(Ordering::Relaxed)
    }

    fn mark(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) && self.sender.send(self.terminal).is_ok() {
            self.wake.wake();
        }
    }
}

impl Wake for Activity {
    fn wake(self: Arc<Self>) {
        self.grid_changed();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.grid_changed();
    }
}

pub(crate) struct Registry {
    instance: String,
    terminals: BTreeMap<u64, Terminal>,
    recent: VecDeque<(u64, TerminalStatus)>,
    surfaces: Publisher,
    next_terminal: u64,
    completed: Receiver<u64>,
    completion: Sender<u64>,
    changed: Receiver<u64>,
    activity: Sender<u64>,
    wake: WakeHandle,
    integration_dir: PathBuf,
    integrated: bool,
    herdr: Option<herdr::Monitor>,
}

impl Registry {
    pub(crate) fn new(instance: String, wake: WakeHandle, integration_dir: PathBuf) -> Self {
        let (completion, completed) = mpsc::channel();
        let (activity, changed) = mpsc::channel();
        Self {
            instance,
            terminals: BTreeMap::new(),
            recent: VecDeque::new(),
            surfaces: Publisher::default(),
            next_terminal: 1,
            completed,
            completion,
            changed,
            activity,
            wake,
            integration_dir,
            integrated: false,
            herdr: None,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.terminals.len()
    }

    pub(crate) fn graphics_tick(&self, id: &str, now: Instant) -> (bool, Option<Duration>) {
        self.terminal_id(id)
            .ok()
            .and_then(|id| self.terminals.get(&id))
            .map_or((false, None), |terminal| {
                terminal.pty.graphics().tick_visible(now)
            })
    }

    pub(crate) fn graphics_focus(&mut self, id: Option<&str>) -> anyhow::Result<()> {
        if let Some(id) = id {
            self.terminal_id(id)?;
        }
        self.surfaces.focus(id.map(str::to_owned));
        Ok(())
    }

    pub(crate) fn visible_surfaces(&mut self, terminals: Vec<String>) -> anyhow::Result<()> {
        ensure!(
            terminals.len() <= crate::workspace::MAX_PANES,
            "Too many visible Terminals"
        );
        for terminal in &terminals {
            self.terminal_id(terminal)?;
        }
        self.surfaces.set_visible(terminals);
        Ok(())
    }

    pub(crate) fn surface(
        &mut self,
        id: &str,
        since: Option<u64>,
    ) -> anyhow::Result<SurfaceUpdate> {
        let number = self.terminal_id(id)?;
        let Some(terminal) = self.terminals.get_mut(&number) else {
            return self.surfaces.cached(id, since);
        };
        terminal.pty.graphics().tick_visible(Instant::now());
        let surface = Surface::capture_pty_with(&terminal.pty, |term, header| {
            header.grid_epoch = terminal.activity.grid_epoch();
            header.search = terminal
                .search
                .as_mut()
                .map(|search| Box::new(search.visible(term, header.grid_epoch)));
        })?;
        self.surfaces.publish(id, since, surface)
    }

    pub(crate) fn surface_page(
        &mut self,
        id: &str,
        revision: u64,
        start: usize,
        row: Option<usize>,
    ) -> anyhow::Result<SurfaceChunk> {
        self.terminal_id(id)?;
        self.surfaces.page(id, revision, start, row)
    }

    pub(crate) fn image_page(
        &self,
        id: &str,
        revision: u64,
        version: u64,
        offset: usize,
    ) -> anyhow::Result<ImagePage> {
        self.terminal_id(id)?;
        self.surfaces.image_page(id, revision, version, offset)
    }

    pub(crate) fn scroll(&self, id: &str, lines: i32) -> anyhow::Result<()> {
        let number = self.terminal_id(id)?;
        let terminal = self
            .terminals
            .get(&number)
            .context("Unknown active Terminal ID")?;
        ensure!(!terminal.stopping, "Terminal is stopping");
        terminal
            .pty
            .term
            .lock()
            .scroll_display(Scroll::Delta(lines.clamp(-100_000, 100_000)));
        terminal.activity.mark();
        Ok(())
    }

    pub(crate) fn reset_input_modes(&self, id: &str) -> anyhow::Result<()> {
        let terminal = self
            .terminals
            .get(&self.terminal_id(id)?)
            .context("Unknown active Terminal ID")?;
        ensure!(!terminal.stopping, "Terminal is stopping");
        terminal
            .pty
            .reset_input_modes()
            .context("Reset Terminal input modes")
    }

    pub(crate) fn scroll_to(&self, id: &str, offset: usize) -> anyhow::Result<()> {
        let terminal = self
            .terminals
            .get(&self.terminal_id(id)?)
            .context("Unknown active Terminal ID")?;
        ensure!(!terminal.stopping, "Terminal is stopping");
        let mut term = terminal.pty.term.lock();
        let grid = term.grid();
        let delta = offset.min(grid.history_size()) as i32 - grid.display_offset() as i32;
        term.scroll_display(Scroll::Delta(delta));
        terminal.activity.mark();
        Ok(())
    }

    pub(crate) fn clear(&self, id: &str) -> anyhow::Result<()> {
        let terminal = self
            .terminals
            .get(&self.terminal_id(id)?)
            .context("Unknown active Terminal ID")?;
        ensure!(!terminal.stopping, "Terminal is stopping");
        let reading = terminal
            .pty
            .with_metadata(|metadata| metadata.shell != loomterm_runtime::term::pty::Shell::Busy);
        let mut term = terminal.pty.term.lock();
        if loomterm_runtime::term::clear::history(&mut term, reading).is_some() {
            terminal.activity.grid_changed();
        }
        Ok(())
    }

    pub(crate) fn jump_prompt(&self, id: &str, up: bool) -> anyhow::Result<()> {
        let terminal = self
            .terminals
            .get(&self.terminal_id(id)?)
            .context("Unknown active Terminal ID")?;
        ensure!(!terminal.stopping, "Terminal is stopping");
        let mut term = terminal.pty.term.lock();
        if let Some(offset) = loomterm_runtime::term::prompts::jump(&term, up) {
            let current = term.grid().display_offset();
            term.scroll_display(Scroll::Delta(offset as i32 - current as i32));
            terminal.activity.mark();
        }
        Ok(())
    }

    pub(crate) fn create_launch(
        &mut self,
        spec: LaunchSpec,
        desktop: &Arc<Desktop>,
    ) -> anyhow::Result<TerminalStatus> {
        let (size, cell) = controls::dimensions(spec.size)?;
        let config = spec
            .config
            .map(controls::config)
            .transpose()?
            .unwrap_or_default();
        let palette = spec.palette.map(controls::palette).unwrap_or_default();
        let launch =
            self.prepare_launch(spec.cwd, &spec.program, spec.env, spec.shell_integration)?;
        let identity = self.next_identity()?;
        let (terminal, _) = identity;
        let sink = desktop.sink(self.make_id(terminal));
        let (pty, events) = spawn_with_desktop(&launch, size, cell, config, palette, Some(sink))?;
        drop(events);
        Ok(self.track(identity, pty))
    }

    pub(super) fn next_identity(&self) -> anyhow::Result<(u64, u64)> {
        let terminal = self.next_terminal;
        let next = terminal.checked_add(1).context("Terminal IDs exhausted")?;
        Ok((terminal, next))
    }

    pub(super) fn track(&mut self, (terminal, next): (u64, u64), pty: Pty) -> TerminalStatus {
        self.next_terminal = next;
        pty.wake_on_shutdown(Waker::from(Arc::new(Completion {
            terminal,
            sender: self.completion.clone(),
            wake: self.wake.clone(),
        })));
        let activity = Arc::new(Activity {
            terminal,
            pending: AtomicBool::new(false),
            grid_epoch: AtomicU64::new(0),
            sender: self.activity.clone(),
            wake: self.wake.clone(),
        });
        pty.wake_on_activity(Waker::from(activity.clone()));
        if self.herdr.is_none() {
            match herdr::Monitor::start() {
                Ok(monitor) => self.herdr = Some(monitor),
                Err(error) => eprintln!("loomterm-daemon: cannot start Herdr monitor: {error}"),
            }
        }
        if let Some(herdr) = &self.herdr {
            herdr.follow(pty.herdr_target(), &activity);
        }
        let status = self.status(terminal, &pty, TerminalState::Running, false);
        self.terminals.insert(
            terminal,
            Terminal {
                pty,
                search: None,
                search_epoch: 0,
                stopping: false,
                activity: activity.clone(),
                metadata_revision: 0,
            },
        );
        activity.mark();
        status
    }

    pub(crate) fn inspect(&self, id: &str, screen: bool) -> anyhow::Result<TerminalStatus> {
        let id = self.terminal_id(id)?;
        if let Some((_, status)) = self.recent.iter().find(|entry| entry.0 == id) {
            let mut status = status.clone();
            if !screen {
                status.screen = None;
            }
            return Ok(status);
        }
        let terminal = self.terminals.get(&id).context("Unknown Terminal ID")?;
        Ok(self.status(id, &terminal.pty, terminal.state(), screen))
    }

    pub(crate) fn ssh_files_source(
        &self,
        id: &str,
        host: &str,
        cwd: &str,
    ) -> anyhow::Result<Option<(loomterm_runtime::term::ssh::Probe, u64)>> {
        let Some(terminal) = self.desktop_terminal(id) else {
            return Ok(None);
        };
        let report = terminal.pty.with_metadata(|metadata| {
            let (_, remote) = metadata.effective_folder();
            remote
                .filter(|(name, path)| *name == host && path.to_str() == Some(cwd))
                .map(|_| metadata.folder_reports)
        });
        report
            .map(|report| {
                Ok((
                    loomterm_runtime::term::ssh::Probe::new(&terminal.pty)?,
                    report,
                ))
            })
            .transpose()
    }

    fn desktop_terminal(&self, id: &str) -> Option<&Terminal> {
        self.terminals
            .get(&self.terminal_id(id).ok()?)
            .filter(|terminal| !terminal.stopping)
    }

    pub(crate) fn desktop_active(&self, id: &str) -> bool {
        self.desktop_terminal(id).is_some()
    }

    pub(crate) fn owns_runtime(&self, id: &str) -> bool {
        self.terminal_id(id)
            .is_ok_and(|number| self.terminals.contains_key(&number))
    }

    pub(crate) fn local_folder(&self, id: &str) -> Option<PathBuf> {
        let terminal = self.terminals.get(&self.terminal_id(id).ok()?)?;
        reported_local_folder(&terminal.pty)
    }

    pub(crate) fn desktop_reply(&self, id: &str, bytes: Vec<u8>) -> anyhow::Result<()> {
        let terminal = self
            .desktop_terminal(id)
            .context("Unknown active Terminal ID")?;
        terminal.pty.try_protocol_reply(bytes, 64 * 1024)?;
        Ok(())
    }

    pub(crate) fn close(&mut self, id: &str) -> anyhow::Result<(TerminalStatus, bool)> {
        let number = self.terminal_id(id)?;
        let first = self.terminals.get_mut(&number).is_some_and(|terminal| {
            let first = !terminal.stopping;
            terminal.stop();
            first
        });
        self.inspect(id, true).map(|status| (status, first))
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

    pub(crate) fn finish_completed(
        &mut self,
        mut exited: impl FnMut(TerminalStatus, Option<PathBuf>),
        mut expired: impl FnMut(String),
    ) -> Option<String> {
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
            let final_surface = Surface::capture_pty(&terminal.pty);
            if let Ok(surface) = final_surface {
                let _ = self.surfaces.publish(&status.terminal, None, surface);
            }
            if self.recent.len() == RECENT_EXITS
                && let Some((_, status)) = self.recent.pop_front()
            {
                expired(status.terminal);
            }
            exited(status.clone(), reported_local_folder(&terminal.pty));
            self.recent.push_back((id, status));
        }
        failure
    }

    pub(crate) fn take_changes(&mut self) -> Vec<TerminalActivity> {
        // Keep markers set while draining. An emitting PTY can contribute only one
        // entry to this batch, including when output arrives faster than requests.
        let changed: Vec<_> = self.changed.try_iter().collect();
        changed
            .into_iter()
            .filter_map(|id| {
                let entry = self.terminals.get_mut(&id)?;
                entry.activity.pending.store(false, Ordering::Release);
                let (revision, folder) = entry.pty.with_metadata(|metadata| {
                    let revision = metadata.revision();
                    let folder = (revision != entry.metadata_revision
                        && metadata.folder_reports > 0)
                        .then(|| metadata.effective_folder().0.to_owned());
                    (revision, folder)
                });
                let metadata_changed = entry.metadata_revision != revision;
                entry.metadata_revision = revision;
                Some(TerminalActivity {
                    terminal: self.make_id(id),
                    metadata_changed,
                    folder,
                })
            })
            .collect()
    }

    fn terminal_id(&self, id: &str) -> anyhow::Result<u64> {
        let (instance, terminal) = id.split_once(':').context("Invalid Terminal ID")?;
        ensure!(
            instance == self.instance,
            "Terminal belongs to a different Daemon instance"
        );
        terminal.parse().context("Invalid Terminal ID")
    }

    pub(super) fn make_id(&self, id: u64) -> String {
        format!("{}:{id}", self.instance)
    }

    fn status(&self, id: u64, pty: &Pty, state: TerminalState, screen: bool) -> TerminalStatus {
        let (title, cwd, remote, shell, command_status, agent) = pty.with_metadata(|metadata| {
            let (local, remote) = metadata.effective_folder();
            let (cwd, remote) = match remote {
                Some((host, path)) => (
                    path,
                    Some(RemoteFolder {
                        host: bounded(host.to_owned(), MAX_STATUS_HOST),
                        local_cwd: bounded(local.to_string_lossy().into_owned(), MAX_STATUS_PATH),
                    }),
                ),
                None => (local, None),
            };
            (
                bounded(metadata.title.to_string(), MAX_STATUS_TITLE),
                bounded(cwd.to_string_lossy().into_owned(), MAX_STATUS_PATH),
                remote,
                match metadata.shell {
                    Shell::Busy => ShellPhase::Busy,
                    Shell::Prompting(_) => ShellPhase::Prompting,
                    Shell::Reading(_) => ShellPhase::Reading,
                },
                metadata.ended,
                metadata.records.shows().map(|state| match state {
                    State::Idle => AgentPhase::Idle,
                    State::Working => AgentPhase::Working,
                    State::Done => AgentPhase::Done,
                    State::Blocked => AgentPhase::Blocked,
                    State::Error => AgentPhase::Error,
                }),
            )
        });
        let screen = screen.then(|| {
            let mut limit = controls::MAX_TEXT_BYTES;
            // A failed remote Terminal shares the frame budget between its screen and error.
            if let (Some(_), TerminalState::Failed { message }) = (&remote, &state) {
                limit = limit.saturating_sub(message.len());
            }
            let term = pty.term.lock();
            term.bounds_to_string_limited(
                Point::new(Line(0), Column(0)),
                Point::new(term.bottommost_line(), term.last_column()),
                limit,
            )
        });
        TerminalStatus {
            terminal: self.make_id(id),
            pid: pty.pid,
            state,
            title,
            cwd,
            remote,
            shell,
            command_status,
            agent,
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

fn reported_local_folder(pty: &Pty) -> Option<PathBuf> {
    pty.with_metadata(|metadata| {
        (metadata.folder_reports > 0).then(|| metadata.effective_folder().0.to_owned())
    })
}

pub(crate) fn bounded(mut value: String, limit: usize) -> String {
    value.truncate(value.floor_char_boundary(limit));
    value
}
