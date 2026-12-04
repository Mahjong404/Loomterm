use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};

use alacritty_terminal::term::cell::Cell;
use anyhow::{Context as _, bail, ensure};
use futures::channel::{mpsc as updates, oneshot};
use loomterm_daemon::{
    Client,
    protocol::{
        DesktopRequest, GridSize, LaunchSpec, NotificationReply, Reply, Request, TerminalState,
        TerminalStatus,
    },
    surface::{SurfaceHeader, SurfacePoint},
    workspace::{Edit, WorkspacePage},
};

mod desktop;
mod images;
mod viewport;
mod workspace;

pub(super) enum Command {
    Input(Vec<u8>),
    MousePress(Vec<u8>),
    FocusReport(bool),
    Paste {
        text: String,
        bracketed: bool,
    },
    Resize(GridSize),
    Defaults(LaunchDefaults),
    HandoffDefaults(String),
    Scroll(i32),
    ScrollTo(usize),
    CopySelection {
        grid_epoch: u64,
        start: SurfacePoint,
        end: SurfacePoint,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Clear,
    JumpPrompt {
        up: bool,
    },
    ResetInputModes,
    Search {
        query: String,
        backwards: bool,
    },
    Select(String),
    Viewports {
        visible: Vec<String>,
        focused: Option<String>,
    },
    WorkspaceEdit {
        revision: u64,
        edit: Edit,
    },
    SshFilesRoute {
        host: String,
        cwd: String,
        reply: oneshot::Sender<Option<Vec<String>>>,
    },
    New,
    Close,
    DesktopReply {
        ticket: u64,
        bytes: String,
    },
    DesktopCommit(u64),
    NotificationReply {
        terminal: String,
        response: NotificationReply,
    },
    Changed,
}

#[derive(PartialEq, Eq)]
pub(super) struct LaunchDefaults {
    config: loomterm_daemon::protocol::Config,
    palette: loomterm_daemon::protocol::Palette,
}

impl LaunchDefaults {
    pub(super) fn new(
        settings: &crate::settings::Settings,
        theme: &crate::themes::TerminalTheme,
    ) -> Self {
        use crate::settings::CursorStyle;
        use loomterm_daemon::protocol::{Config, Cursor, Palette};
        let cursor = match settings.cursor_style {
            CursorStyle::Bar => Cursor::Beam,
            CursorStyle::Underline => Cursor::Underline,
            CursorStyle::Block => Cursor::Block,
            CursorStyle::Hollow => Cursor::Hollow,
        };
        let config = settings.runtime_config();
        let colors = theme.runtime_palette();
        let rgb = |value: alacritty_terminal::vte::ansi::Rgb| [value.r, value.g, value.b];
        Self {
            config: Config {
                cursor,
                scrollback: config.scrollback,
                blink: config.cursor.blinking,
            },
            palette: Palette {
                ansi: colors.ansi.map(rgb),
                foreground: rgb(colors.foreground),
                background: rgb(colors.background),
                cursor: rgb(colors.cursor),
            },
        }
    }
}

pub(super) enum Update {
    Surface {
        terminal: String,
        header: SurfaceHeader,
        cells: Vec<Cell>,
    },
    Images {
        terminal: String,
        pictures: BTreeMap<u64, Arc<gpui::RenderImage>>,
    },
    Active(String),
    Tabs(Vec<TerminalStatus>),
    Terminal(TerminalStatus),
    Workspace(Vec<WorkspacePage>),
    Handoff,
    Title(String, String),
    Notice(String),
    Disconnected,
    Desktop(DesktopRequest),
    DesktopCommit {
        terminal: String,
        ticket: u64,
        until: Instant,
    },
    DesktopCompleted {
        terminal: String,
        ticket: u64,
    },
    Finished {
        terminal: String,
        state: TerminalState,
        capture_error: Option<String>,
    },
}

#[derive(Clone)]
pub(super) struct Connection {
    sender: SyncSender<(Option<String>, Command)>,
    closed: Arc<AtomicBool>,
}

pub(super) struct Updates {
    wake: updates::Receiver<()>,
    pending: Arc<Mutex<Vec<Update>>>,
}

impl Updates {
    pub(super) async fn next(&mut self) -> Option<Vec<Update>> {
        use futures::StreamExt as _;
        self.wake.next().await?;
        Some(std::mem::take(&mut *self.pending.lock().unwrap()))
    }
}

#[derive(Clone)]
struct Publisher {
    wake: updates::Sender<()>,
    pending: Arc<Mutex<Vec<Update>>>,
    scope: Option<viewport::Scope>,
}

impl Publisher {
    fn publish(&mut self, update: Update) {
        let scope = self.scope.as_ref().filter(|_| !update.is_notification());
        let guard = scope.map(viewport::Scope::lock);
        if scope.zip(guard.as_deref()).is_some_and(|(scope, state)| {
            !scope.current(state, matches!(update, Update::Desktop(_)))
        }) {
            return;
        }
        let mut pending = self.pending.lock().unwrap();
        if !matches!(
            update,
            Update::Desktop(_) | Update::DesktopCommit { .. } | Update::DesktopCompleted { .. }
        ) {
            pending.retain(|prior| {
                std::mem::discriminant(prior) != std::mem::discriminant(&update)
                    || prior.terminal() != update.terminal()
            });
        }
        pending.push(update);
        let _ = self.wake.try_send(());
    }

    fn discard_hidden(&self, state: &viewport::State) {
        self.pending.lock().unwrap().retain(|update| {
            let focused = match update {
                Update::Desktop(event) if !update.is_notification() => {
                    Some(event.terminal.as_str())
                }
                Update::DesktopCommit { terminal, .. }
                | Update::DesktopCompleted { terminal, .. } => Some(terminal.as_str()),
                _ => None,
            };
            match update {
                Update::Terminal(_) => true,
                update if update.is_notification() => true,
                _ => {
                    update.terminal().is_none_or(|id| state.visible(id))
                        && focused.is_none_or(|id| state.focused.as_deref() == Some(id))
                }
            }
        });
    }

    fn desktop_ready(&self) -> bool {
        self.pending
            .lock()
            .unwrap()
            .iter()
            .filter(|update| matches!(update, Update::Desktop(_)))
            .count()
            < 32
    }
}

impl Update {
    fn is_notification(&self) -> bool {
        matches!(
            self,
            Self::Desktop(DesktopRequest {
                event: loomterm_runtime::term::pty::DesktopEvent::Notice { .. },
                ..
            })
        )
    }

    fn terminal(&self) -> Option<&str> {
        match self {
            Self::Surface { terminal, .. }
            | Self::Images { terminal, .. }
            | Self::Title(terminal, _)
            | Self::Finished { terminal, .. } => Some(terminal),
            Self::Terminal(status) => Some(&status.terminal),
            _ => None,
        }
    }
}

impl Connection {
    pub(super) fn open(
        root: PathBuf,
        defaults: LaunchDefaults,
    ) -> std::io::Result<(Self, Updates, oneshot::Receiver<()>)> {
        Self::start(root, defaults, false)
    }

    pub(super) fn open_workspace(
        root: PathBuf,
        defaults: LaunchDefaults,
    ) -> std::io::Result<(Self, Updates, oneshot::Receiver<()>)> {
        Self::start(root, defaults, true)
    }

    fn start(
        root: PathBuf,
        defaults: LaunchDefaults,
        managed: bool,
    ) -> std::io::Result<(Self, Updates, oneshot::Receiver<()>)> {
        let (sender, commands) = mpsc::sync_channel(64);
        let (wake, receive) = updates::channel(1);
        let pending = Arc::new(Mutex::new(Vec::new()));
        let mut publisher = Publisher {
            wake,
            pending: pending.clone(),
            scope: None,
        };
        let (finish, finished) = oneshot::channel();
        let connection = Self {
            sender,
            closed: Arc::new(AtomicBool::new(false)),
        };
        let worker = connection.clone();
        thread::Builder::new()
            .name("loomterm-remote".into())
            .spawn(move || {
                if let Err(error) = run(root, defaults, &worker, commands, &mut publisher, managed)
                {
                    publisher.publish(Update::Notice(format!("{error:#}")));
                }
                worker.close();
                publisher.publish(Update::Disconnected);
                let _ = finish.send(());
            })?;
        Ok((
            connection,
            Updates {
                wake: receive,
                pending,
            },
            finished,
        ))
    }

    pub(super) fn send(
        &self,
        target: Option<String>,
        command: Command,
    ) -> Result<(), &'static str> {
        if self.is_closed() {
            return Err("Daemon connection is closed");
        }
        self.sender
            .try_send((target, command))
            .map_err(|error| match error {
                TrySendError::Full(_) => "Daemon input queue is full",
                TrySendError::Disconnected(_) => "Daemon connection is closed",
            })
    }

    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.sender.try_send((None, Command::Changed));
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

struct Session {
    client: Arc<Client>,
    instance: String,
    token: String,
    renewal: Instant,
    graphics: bool,
    desktop: bool,
}

impl Session {
    fn attach(
        root: PathBuf,
        commands: &Receiver<(Option<String>, Command)>,
    ) -> anyhow::Result<Self> {
        let client = Arc::new(Client::new(root)?);
        let daemon = std::env::current_exe()?.with_file_name(if cfg!(windows) {
            "loomterm-daemon.exe"
        } else {
            "loomterm-daemon"
        });
        let instance = client.start(&daemon, Duration::from_secs(60))?.instance.id;
        let reply = client.request(Request::Hello)?;
        ensure!(
            reply.instance.id == instance,
            "Daemon restarted during GUI handshake"
        );
        let Reply::Hello { capabilities, .. } = reply.reply else {
            bail!("unexpected Daemon handshake");
        };
        let acquire = || -> anyhow::Result<Reply> {
            let response = client.request(Request::gui_attach(None))?;
            ensure!(
                response.instance.id == instance,
                "Daemon restarted during GUI attach"
            );
            Ok(response.reply)
        };
        let mut reply = acquire()?;
        if let Reply::GuiBusy { retry_ms } = reply {
            ensure!(
                (1..=10_000).contains(&retry_ms),
                "Invalid GUI lease retry interval"
            );
            // No terminal is selected before attach. Closing the GUI interrupts this wait.
            ensure!(
                matches!(
                    commands.recv_timeout(Duration::from_millis(u64::from(retry_ms))),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ),
                "GUI attach cancelled"
            );
            reply = acquire()?;
        }
        let (token, renewal) = lease(reply)?;
        Ok(Self {
            client,
            instance,
            token,
            renewal,
            graphics: capabilities
                .iter()
                .any(|capability| capability == "graphics.v1"),
            desktop: capabilities
                .iter()
                .any(|capability| capability == "desktop.v1"),
        })
    }

    fn renew(&mut self) -> anyhow::Result<()> {
        let (token, renewal) = lease(request(
            &self.client,
            Request::gui_attach(Some(self.token.clone())),
        )?)?;
        ensure!(self.token == token, "Daemon changed the active GUI lease");
        self.renewal = renewal;
        Ok(())
    }

    fn focus_graphics(&self, terminal: Option<&str>) -> anyhow::Result<()> {
        if !self.graphics {
            return Ok(());
        }
        ensure!(
            matches!(
                request(
                    &self.client,
                    Request::GraphicsFocus {
                        lease: self.token.clone(),
                        terminal: terminal.map(str::to_owned),
                    },
                )?,
                Reply::Ok
            ),
            "unexpected Daemon graphics focus response"
        );
        Ok(())
    }

    fn show_graphics(&self, terminals: Vec<String>) -> anyhow::Result<()> {
        ensure!(
            matches!(
                request(
                    &self.client,
                    Request::VisibleSurfaces {
                        lease: self.token.clone(),
                        terminals,
                    },
                )?,
                Reply::Ok
            ),
            "unexpected Daemon visible surfaces response"
        );
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.client.request(Request::GuiDetach {
            token: self.token.clone(),
        });
    }
}

fn lease(reply: Reply) -> anyhow::Result<(String, Instant)> {
    match reply {
        Reply::GuiBusy { .. } => bail!("Another Loomterm GUI is active"),
        Reply::Error { message, .. } => bail!("{message}"),
        Reply::GuiAttached { token, lease_ms } => {
            ensure!(lease_ms >= 3, "Daemon returned an invalid GUI lease");
            Ok((
                token,
                Instant::now() + Duration::from_millis(u64::from(lease_ms / 3)),
            ))
        }
        _ => bail!("unexpected Daemon lease response"),
    }
}

fn run(
    root: PathBuf,
    mut defaults: LaunchDefaults,
    connection: &Connection,
    commands: Receiver<(Option<String>, Command)>,
    updates: &mut Publisher,
    managed: bool,
) -> anyhow::Result<()> {
    let mut session = Session::attach(root, &commands)?;
    if connection.is_closed() {
        return Ok(());
    }
    let state = viewport::State::shared();
    if !managed {
        let mut tabs = list_terminals(&session.client)?;
        let terminal = match tabs
            .iter()
            .find(|item| matches!(item.state, TerminalState::Running))
        {
            Some(item) => item.clone(),
            None => {
                let item = create_terminal(&session.client, &defaults)?;
                tabs.push(item.clone());
                item
            }
        };
        updates.publish(Update::Tabs(tabs));
        select_legacy(&session, terminal, &state, updates)?;
    }
    let (desktop, desktop_worker) = desktop::start(
        session.client.clone(),
        session.token.clone(),
        connection.clone(),
        updates.clone(),
    )?;
    let watcher = viewport::watch(
        &session,
        state.clone(),
        connection.clone(),
        updates.clone(),
        managed,
    )?;
    let mut edits = workspace::Edits::default();
    let mut defaults_sync =
        managed.then(|| workspace::DefaultsSync::new(None, Some(defaults.palette)));
    let result = (|| {
        while !connection.is_closed() {
            if Instant::now() >= session.renewal {
                session.renew()?;
            }
            let (target, command) = if let Some(sync) = defaults_sync.as_mut() {
                match commands.try_recv() {
                    Ok(message) => message,
                    Err(mpsc::TryRecvError::Empty) => {
                        if !sync.step(&session.client) {
                            defaults_sync = None;
                        }
                        continue;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            } else {
                match commands
                    .recv_timeout(session.renewal.saturating_duration_since(Instant::now()))
                {
                    Ok(message) => message,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            };
            if connection.is_closed() {
                break;
            }
            let command = match command {
                Command::Changed => continue,
                Command::Defaults(next) if managed => {
                    if defaults != next {
                        let config = (defaults.config != next.config
                            || defaults_sync
                                .as_ref()
                                .is_some_and(|sync| sync.config.is_some()))
                        .then_some(next.config);
                        let palette = (defaults.palette != next.palette
                            || defaults_sync
                                .as_ref()
                                .is_some_and(|sync| sync.palette.is_some()))
                        .then_some(next.palette);
                        defaults = next;
                        defaults_sync = Some(workspace::DefaultsSync::new(config, palette));
                    }
                    continue;
                }
                Command::HandoffDefaults(terminal) => {
                    if managed
                        && let Err(error) = request(
                            &session.client,
                            Request::Configure {
                                terminal,
                                config: Some(defaults.config),
                                palette: Some(defaults.palette),
                            },
                        )
                    {
                        log::debug!("Handoff Terminal defaults: {error:#}");
                    }
                    continue;
                }
                Command::Viewports { visible, focused } if managed => {
                    if let Err(error) = set_viewports(&session, &state, updates, visible, focused) {
                        updates.publish(Update::Notice(format!("{error:#}")));
                    }
                    continue;
                }
                Command::WorkspaceEdit { revision, edit } if managed => {
                    let expected = edits.expected(revision);
                    let reply = request(
                        &session.client,
                        Request::WorkspaceEdit {
                            instance: session.instance.clone(),
                            revision: expected,
                            edit: Box::new(edit),
                            config: Some(defaults.config),
                            palette: Some(defaults.palette),
                        },
                    );
                    match reply {
                        Ok(Reply::WorkspaceEdited {
                            revision: applied, ..
                        }) => {
                            edits.applied(revision, expected, applied);
                        }
                        Ok(_) => bail!("unexpected Daemon workspace edit response"),
                        Err(error) => {
                            edits = workspace::Edits::default();
                            updates.publish(Update::Notice(format!("{error:#}")));
                        }
                    }
                    state.lock().unwrap().refresh_workspace = true;
                    continue;
                }
                Command::SshFilesRoute { host, cwd, reply } => {
                    let route = target.and_then(|terminal| {
                        match request(
                            &session.client,
                            Request::SshFilesRoute {
                                terminal,
                                lease: session.token.clone(),
                                host,
                                cwd,
                            },
                        ) {
                            Ok(Reply::SshFilesRoute { route }) => route,
                            _ => None,
                        }
                    });
                    let _ = reply.send(route);
                    continue;
                }
                Command::NotificationReply { terminal, response } => {
                    let result = request(
                        &session.client,
                        Request::NotificationReply {
                            lease: session.token.clone(),
                            terminal,
                            response,
                        },
                    );
                    if !matches!(result, Ok(Reply::Ok)) {
                        log::debug!("OSC 99 notification reply was not delivered");
                    }
                    continue;
                }
                Command::New if managed => {
                    if let Err(error) = create_terminal(&session.client, &defaults) {
                        updates.publish(Update::Notice(format!("{error:#}")));
                    }
                    state.lock().unwrap().refresh_workspace = true;
                    continue;
                }
                Command::New | Command::Select(_) if !managed => {
                    let selected = match command {
                        Command::Select(terminal) => inspect(&session.client, terminal),
                        _ => create_terminal(&session.client, &defaults),
                    };
                    match selected {
                        Ok(selected) => {
                            select_legacy(&session, selected, &state, updates)?;
                            updates.publish(Update::Tabs(list_terminals(&session.client)?));
                        }
                        Err(error) => updates.publish(Update::Notice(format!("{error:#}"))),
                    }
                    continue;
                }
                command => command,
            };
            let Some(id) = target else { continue };
            // GPUI delivers focus observers after mouse-down dispatch.
            if managed && matches!(&command, Command::MousePress(_)) {
                let visible = state.lock().unwrap().visible_for_focus_change(&id);
                if let Some(visible) = visible
                    && let Err(error) =
                        set_viewports(&session, &state, updates, visible, Some(id.clone()))
                {
                    updates.publish(Update::Notice(format!("{error:#}")));
                    continue;
                }
            }
            let accepted = state.lock().unwrap().accepts(&id, &command, managed);
            if !accepted {
                if !managed {
                    updates.publish(Update::Notice(
                        "Terminal changed before this operation was sent".into(),
                    ));
                }
                continue;
            }
            let call = match command {
                Command::Select(_)
                | Command::New
                | Command::Viewports { .. }
                | Command::WorkspaceEdit { .. }
                | Command::SshFilesRoute { .. }
                | Command::Defaults(_)
                | Command::HandoffDefaults(_)
                | Command::NotificationReply { .. }
                | Command::Changed => continue,
                Command::Search { query, backwards } => Request::Search {
                    terminal: id,
                    lease: session.token.clone(),
                    query,
                    backwards,
                },
                Command::Close => Request::Close { terminal: id },
                Command::DesktopReply { ticket, bytes } => {
                    if session.desktop {
                        let _ = desktop.try_send((id, ticket, desktop::Job::Reply(bytes)));
                    }
                    continue;
                }
                Command::DesktopCommit(ticket) => {
                    if session.desktop {
                        let _ = desktop.try_send((id, ticket, desktop::Job::Commit));
                    }
                    continue;
                }
                Command::Paste { text, bracketed } => Request::Paste {
                    terminal: id,
                    lease: session.token.clone(),
                    text,
                    bracketed,
                },
                Command::Input(bytes) | Command::MousePress(bytes) => Request::Input {
                    terminal: id,
                    bytes,
                    gui: Some(session.token.clone()),
                },
                Command::FocusReport(focused) => Request::Input {
                    terminal: id,
                    bytes: if focused { b"\x1b[I" } else { b"\x1b[O" }.to_vec(),
                    gui: Some(session.token.clone()),
                },
                Command::Resize(size) => Request::Resize {
                    terminal: id,
                    size,
                    gui: Some(session.token.clone()),
                },
                Command::Scroll(lines) => Request::Scroll {
                    terminal: id,
                    lines,
                    gui: Some(session.token.clone()),
                },
                Command::ScrollTo(offset) => Request::ScrollTo {
                    terminal: id,
                    offset,
                    gui: Some(session.token.clone()),
                },
                Command::CopySelection {
                    grid_epoch,
                    start,
                    end,
                    reply,
                } => {
                    let result = request(
                        &session.client,
                        Request::ReadSelection {
                            terminal: id,
                            grid_epoch,
                            start,
                            end,
                        },
                    )
                    .and_then(|response| match response {
                        Reply::Text { text } => Ok(text),
                        _ => bail!("Unexpected Terminal selection response"),
                    });
                    let _ = reply.send(result);
                    continue;
                }
                Command::ResetInputModes => Request::ResetInputModes {
                    terminal: id,
                    gui: Some(session.token.clone()),
                },
                Command::Clear => Request::Clear {
                    terminal: id,
                    gui: Some(session.token.clone()),
                },
                Command::JumpPrompt { up } => Request::JumpPrompt {
                    terminal: id,
                    up,
                    gui: Some(session.token.clone()),
                },
            };
            match session.client.request(call) {
                Ok(response) => match response.reply {
                    Reply::Ok | Reply::Search { matched: true } | Reply::Terminal { .. } => (),
                    Reply::Search { matched: false } => {
                        updates.publish(Update::Notice("No matches".into()))
                    }
                    Reply::Error { message, .. } => updates.publish(Update::Notice(message)),
                    _ => bail!("unexpected Daemon control response"),
                },
                Err(error) => {
                    updates.publish(Update::Notice(format!(
                        "Terminal operation failed: {error}"
                    )));
                }
            }
        }
        Ok(())
    })();
    connection.close();
    drop(commands);
    drop(desktop);
    drop(session);
    let _ = watcher.join();
    let _ = desktop_worker.join();
    result
}

fn select_legacy(
    session: &Session,
    terminal: TerminalStatus,
    state: &viewport::Shared,
    updates: &mut Publisher,
) -> anyhow::Result<()> {
    let prior = state.lock().unwrap().focused.clone();
    if prior.as_ref() == Some(&terminal.terminal) {
        return Ok(());
    }
    if let Some(prior) = prior {
        let _ = request(
            &session.client,
            Request::Search {
                terminal: prior,
                lease: session.token.clone(),
                query: String::new(),
                backwards: false,
            },
        );
    }
    let id = terminal.terminal;
    session.focus_graphics(Some(&id))?;
    let mut state = state.lock().unwrap();
    state.set(vec![id.clone()], Some(id.clone()))?;
    updates.discard_hidden(&state);
    updates.publish(Update::Active(id.clone()));
    updates.publish(Update::Title(id, terminal.title));
    Ok(())
}

fn set_viewports(
    session: &Session,
    state: &viewport::Shared,
    updates: &Publisher,
    visible: Vec<String>,
    focused: Option<String>,
) -> anyhow::Result<()> {
    let visible = viewport::validate(visible, focused.as_deref(), &session.instance)?;
    let (prior_visibility, prior_focus) = {
        let state = state.lock().unwrap();
        (state.changed_visibility(&visible), state.focused.clone())
    };
    if prior_visibility.is_some() {
        session.show_graphics(visible.clone())?;
    }
    if prior_focus != focused
        && let Err(error) = session.focus_graphics(focused.as_deref())
    {
        if let Some(prior) = prior_visibility {
            session.show_graphics(prior).with_context(|| {
                format!("Restore visible terminals after updating focus failed: {error:#}")
            })?;
        }
        return Err(error);
    }
    let mut state = state.lock().unwrap();
    state.set(visible, focused)?;
    updates.discard_hidden(&state);
    Ok(())
}

fn inspect(client: &Client, terminal: String) -> anyhow::Result<TerminalStatus> {
    terminal_status(client, Request::Inspect { terminal })
}

fn terminal_status(client: &Client, query: Request) -> anyhow::Result<TerminalStatus> {
    match request(client, query)? {
        Reply::Terminal { status } => Ok(status),
        _ => bail!("unexpected Terminal inspect response"),
    }
}

fn list_terminals(client: &Client) -> anyhow::Result<Vec<TerminalStatus>> {
    let mut after = 0;
    let mut list = Vec::new();
    loop {
        let (terminals, next) = list_terminal_page(client, after)?;
        list.extend(terminals);
        let Some(next) = next else { break };
        after = next;
    }
    Ok(list)
}

fn list_terminal_page(
    client: &Client,
    after: u64,
) -> anyhow::Result<(Vec<TerminalStatus>, Option<u64>)> {
    let Reply::Terminals { terminals, next } = request(client, Request::List { after, limit: 8 })?
    else {
        bail!("unexpected Daemon Terminal list response");
    };
    ensure!(
        next.is_none_or(|next| next > after),
        "Daemon Terminal page did not advance"
    );
    Ok((terminals, next))
}

fn create_terminal(client: &Client, defaults: &LaunchDefaults) -> anyhow::Result<TerminalStatus> {
    let cwd = dirs::home_dir()
        .filter(|path| path.is_dir())
        .context("no Home directory for the new Terminal")?;
    match request(
        client,
        Request::Create(LaunchSpec {
            cwd,
            program: Vec::new(),
            env: Vec::new(),
            shell_integration: None,
            size: GridSize::default(),
            config: Some(defaults.config),
            palette: Some(defaults.palette),
        }),
    )? {
        Reply::Terminal { status } => Ok(status),
        _ => bail!("unexpected Daemon Terminal create response"),
    }
}

fn request(client: &Client, call: Request) -> anyhow::Result<Reply> {
    match client.request(call)?.reply {
        Reply::Error { message, .. } => bail!("{message}"),
        reply => Ok(reply),
    }
}
