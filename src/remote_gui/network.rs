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
        DesktopRequest, EventKind, GridSize, LaunchSpec, NotificationReply, Reply, Request,
        TerminalState, TerminalStatus,
    },
    remote_surface::RemoteSurface,
    surface::SurfaceHeader,
};

mod desktop;
mod images;

pub(super) enum Command {
    Input(Vec<u8>),
    Paste {
        text: String,
        bracketed: bool,
    },
    Resize(GridSize),
    Scroll(i32),
    Search {
        query: String,
        backwards: bool,
    },
    Select(String),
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
    selection: Option<(Selection, u64)>,
}

type Selection = Arc<Mutex<(u64, String)>>;

impl Publisher {
    fn publish(&mut self, update: Update) {
        let notification = matches!(
            &update,
            Update::Desktop(DesktopRequest {
                event: loomterm_runtime::term::pty::DesktopEvent::Notice { .. },
                ..
            })
        );
        let selection =
            self.selection
                .as_ref()
                .filter(|_| !notification)
                .map(|(state, generation)| {
                    let guard = state.lock().unwrap();
                    (*generation == guard.0, guard)
                });
        if selection.as_ref().is_some_and(|(current, _)| !current) {
            return;
        }
        let mut pending = self.pending.lock().unwrap();
        if matches!(update, Update::Active(_)) {
            pending.retain(|prior| {
                !matches!(
                    prior,
                    Update::Surface { .. }
                        | Update::Images { .. }
                        | Update::Finished { .. }
                        | Update::Title(..)
                )
            });
        }
        if !matches!(
            update,
            Update::Desktop(_) | Update::DesktopCommit { .. } | Update::DesktopCompleted { .. }
        ) {
            pending
                .retain(|prior| std::mem::discriminant(prior) != std::mem::discriminant(&update));
        }
        pending.push(update);
        let _ = self.wake.try_send(());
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

impl Connection {
    pub(super) fn open(
        root: PathBuf,
        defaults: LaunchDefaults,
    ) -> std::io::Result<(Self, Updates, oneshot::Receiver<()>)> {
        let (sender, commands) = mpsc::sync_channel(64);
        let (wake, receive) = updates::channel(1);
        let pending = Arc::new(Mutex::new(Vec::new()));
        let mut publisher = Publisher {
            wake,
            pending: pending.clone(),
            selection: None,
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
                if let Err(error) = run(root, defaults, &worker, commands, &mut publisher) {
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
            let response = client.request(Request::GuiAttach { token: None })?;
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
            Request::GuiAttach {
                token: Some(self.token.clone()),
            },
        )?)?;
        ensure!(self.token == token, "Daemon changed the active GUI lease");
        self.renewal = renewal;
        Ok(())
    }

    fn focus_graphics(&self, terminal: &str) -> anyhow::Result<()> {
        if !self.graphics {
            return Ok(());
        }
        ensure!(
            matches!(
                request(
                    &self.client,
                    Request::GraphicsFocus {
                        lease: self.token.clone(),
                        terminal: terminal.into(),
                    },
                )?,
                Reply::Ok
            ),
            "unexpected Daemon graphics focus response"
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
    defaults: LaunchDefaults,
    connection: &Connection,
    commands: Receiver<(Option<String>, Command)>,
    updates: &mut Publisher,
) -> anyhow::Result<()> {
    let mut session = Session::attach(root, &commands)?;
    if connection.is_closed() {
        return Ok(());
    }
    let mut tabs = list_terminals(&session.client)?;
    let mut terminal = match tabs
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
    session.focus_graphics(&terminal.terminal)?;
    updates.publish(Update::Tabs(tabs));
    updates.publish(Update::Active(terminal.terminal.clone()));
    updates.publish(Update::Title(
        terminal.terminal.clone(),
        terminal.title.clone(),
    ));
    let selection = Arc::new(Mutex::new((0_u64, terminal.terminal.clone())));
    let watcher = watch(
        session.client.clone(),
        selection.clone(),
        connection.clone(),
        updates.clone(),
        session.desktop.then(|| session.token.clone()),
    )?;
    let (desktop, desktop_worker) = desktop::start(
        session.client.clone(),
        session.token.clone(),
        connection.clone(),
        updates.clone(),
    )?;
    let result = (|| {
        while !connection.is_closed() {
            if Instant::now() >= session.renewal {
                session.renew()?;
            }
            let Ok((target, command)) =
                commands.recv_timeout(session.renewal.saturating_duration_since(Instant::now()))
            else {
                continue;
            };
            if connection.is_closed() {
                break;
            }
            let command = match command {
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
                command => command,
            };
            if matches!(command, Command::Changed) {
                continue;
            }
            if matches!(command, Command::Select(_) | Command::New) {
                let selected = match command {
                    Command::Select(id) => {
                        request(&session.client, Request::Inspect { terminal: id }).and_then(
                            |reply| match reply {
                                Reply::Terminal { status } => Ok(status),
                                _ => bail!("unexpected Terminal inspect response"),
                            },
                        )
                    }
                    _ => create_terminal(&session.client, &defaults),
                };
                match selected {
                    Ok(selected) => {
                        if terminal.terminal == selected.terminal {
                            continue;
                        }
                        let _ = request(
                            &session.client,
                            Request::Search {
                                terminal: terminal.terminal.clone(),
                                lease: session.token.clone(),
                                query: String::new(),
                                backwards: false,
                            },
                        );
                        session.focus_graphics(&selected.terminal)?;
                        terminal = selected;
                        {
                            let mut current = selection.lock().unwrap();
                            current.0 = current
                                .0
                                .checked_add(1)
                                .context("view generation exhausted")?;
                            current.1.clone_from(&terminal.terminal);
                            updates.publish(Update::Active(terminal.terminal.clone()));
                        }
                        updates.publish(Update::Title(
                            terminal.terminal.clone(),
                            terminal.title.clone(),
                        ));
                        updates.publish(Update::Tabs(list_terminals(&session.client)?));
                    }
                    Err(error) => updates.publish(Update::Notice(format!("{error:#}"))),
                }
                continue;
            }
            // The presentation and control paths run independently. Input never
            // follows a selection change which the GUI hasn't displayed yet.
            if target.as_deref() != Some(&terminal.terminal) {
                updates.publish(Update::Notice(
                    "Terminal changed before this operation was sent".into(),
                ));
                continue;
            }
            let id = &terminal.terminal;
            let call = match command {
                Command::Select(_)
                | Command::New
                | Command::NotificationReply { .. }
                | Command::Changed => continue,
                Command::Search { query, backwards } => Request::Search {
                    terminal: id.clone(),
                    lease: session.token.clone(),
                    query,
                    backwards,
                },
                Command::Close => Request::Close {
                    terminal: id.clone(),
                },
                Command::DesktopReply { ticket, bytes } => {
                    if session.desktop {
                        let _ = desktop.try_send((id.clone(), ticket, desktop::Job::Reply(bytes)));
                    }
                    continue;
                }
                Command::DesktopCommit(ticket) => {
                    if session.desktop {
                        let _ = desktop.try_send((id.clone(), ticket, desktop::Job::Commit));
                    }
                    continue;
                }
                Command::Paste { text, bracketed } => Request::Paste {
                    terminal: id.clone(),
                    lease: session.token.clone(),
                    text,
                    bracketed,
                },
                Command::Input(bytes) => Request::Input {
                    terminal: id.clone(),
                    bytes,
                    gui: Some(session.token.clone()),
                },
                Command::Resize(size) => Request::Resize {
                    terminal: id.clone(),
                    size,
                    gui: Some(session.token.clone()),
                },
                Command::Scroll(lines) => Request::Scroll {
                    terminal: id.clone(),
                    lines,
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

fn publish_surface(
    surface: &mut RemoteSurface,
    client: &Client,
    terminal: &str,
    active: impl Fn() -> bool,
    updates: &mut Publisher,
    images: &images::Loader,
) -> anyhow::Result<()> {
    if surface.refresh_while(client, terminal, active)? {
        let header = surface
            .header()
            .context("surface revision has no header")?
            .clone();
        let cells = surface
            .cells()
            .context("surface revision has no cells")?
            .to_vec();
        updates.publish(Update::Surface {
            terminal: terminal.into(),
            header: header.clone(),
            cells,
        });
        images.load(
            terminal,
            header.revision,
            header.images.iter().map(|placement| placement.image),
            updates.clone(),
        );
    }
    Ok(())
}

fn watch(
    client: Arc<Client>,
    selection: Selection,
    connection: Connection,
    mut updates: Publisher,
    desktop: Option<String>,
) -> std::io::Result<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("loomterm-remote-events".into())
        .spawn(move || {
            let result = (|| {
                let (images, image_worker) = images::Loader::start(client.clone())?;
                let result = (|| {
                    while !connection.is_closed() {
                        let (generation, terminal) = selection.lock().unwrap().clone();
                        let active =
                            || !connection.is_closed() && selection.lock().unwrap().0 == generation;
                        let mut visible = updates.clone();
                        visible.selection = Some((selection.clone(), generation));
                        images.activate(&terminal, visible.clone());
                        let result = present(
                            &client,
                            &terminal,
                            active,
                            &mut visible,
                            &images,
                            desktop.as_deref(),
                        );
                        if active() {
                            result?;
                        }
                    }
                    Ok::<_, anyhow::Error>(())
                })();
                drop(images);
                let _ = image_worker.join();
                result
            })();
            if let Err(error) = result
                && !connection.is_closed()
            {
                updates.publish(Update::Notice(format!("{error:#}")));
                connection.close();
            }
        })
}

// Event cursors allow this worker to resume after a paged refresh. Control and
// lease renewal keep using independent short connections while pages arrive.
fn present(
    client: &Client,
    terminal: &str,
    active: impl Fn() -> bool,
    updates: &mut Publisher,
    images: &images::Loader,
    desktop: Option<&str>,
) -> anyhow::Result<()> {
    let instance = terminal.split_once(':').context("invalid Terminal ID")?.0;
    let mut surface = RemoteSurface::default();
    let mut after = 0;
    let mut dirty = true;
    let mut retry = None;
    let mut delay = Duration::from_millis(100);
    let mut completed = false;
    let mut inspect_at = None;
    let mut finished = None;
    let mut desktop_pending = true;
    while active() {
        if let Some(lease) = desktop.filter(|_| desktop_pending) {
            desktop_pending = desktop::receive(client, lease, terminal, updates)?;
        }
        if !completed
            && ((dirty && retry.is_none_or(|t| t <= Instant::now())) || finished.is_some())
        {
            dirty = false;
            let result = publish_surface(&mut surface, client, terminal, &active, updates, images);
            if !active() {
                break;
            }
            if let Some(state) = finished.take() {
                updates.publish(Update::Finished {
                    terminal: terminal.into(),
                    state,
                    capture_error: result.err().map(|error| format!("{error:#}")),
                });
                completed = true;
                retry = None;
            } else if let Err(error) = result
                && active()
            {
                updates.publish(Update::Notice(format!("{error:#}")));
                dirty = true;
                retry = Some(Instant::now() + delay);
                delay = (delay * 2).min(Duration::from_secs(2));
            } else {
                retry = None;
                delay = Duration::from_millis(100);
            }
        }
        if inspect_at.is_some_and(|due| due <= Instant::now()) {
            inspect_at = None;
            if let Reply::Terminal { status } = request(
                client,
                Request::Inspect {
                    terminal: terminal.to_owned(),
                },
            )? {
                updates.publish(Update::Title(terminal.into(), status.title));
                if !matches!(
                    status.state,
                    TerminalState::Running | TerminalState::Stopping
                ) {
                    finished = Some(status.state);
                    continue;
                }
            }
        }
        let wait_ms = inspect_at
            .into_iter()
            .chain(retry)
            .min()
            .map_or(750, |due: Instant| {
                due.saturating_duration_since(Instant::now())
                    .as_millis()
                    .clamp(1, 750) as u32
            });
        let wait_ms = if desktop.is_some() && desktop_pending {
            wait_ms.min(25)
        } else {
            wait_ms
        };
        let reply = client.request(Request::Events { after, wait_ms })?;
        ensure!(reply.instance.id == instance, "Loomterm Daemon restarted");
        let (events, next, resync) = match reply.reply {
            Reply::Events {
                events,
                next,
                resync,
            } => (events, next, resync),
            Reply::Error { code: -32001, .. } => {
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            Reply::Error { message, .. } => bail!("{message}"),
            _ => bail!("unexpected Daemon Events response"),
        };
        after = next;
        desktop_pending |= resync
            || events
                .iter()
                .any(|event| matches!(event.kind, EventKind::Desktop));
        dirty |= resync;
        let mut metadata = resync;
        if resync
            || events
                .iter()
                .any(|event| matches!(event.kind, EventKind::Created | EventKind::Exited))
        {
            updates.publish(Update::Tabs(list_terminals(client)?));
        }
        for event in events
            .into_iter()
            .filter(|e| e.terminal.as_deref() == Some(terminal))
        {
            match event.kind {
                EventKind::Exited => {
                    finished = Some(event.state.unwrap_or(TerminalState::Exited { code: None }))
                }
                EventKind::Surface => dirty = true,
                EventKind::Metadata => metadata = true,
                _ => (),
            }
        }
        if metadata && !completed {
            inspect_at.get_or_insert_with(|| Instant::now() + Duration::from_millis(250));
        }
    }
    Ok(())
}

fn list_terminals(client: &Client) -> anyhow::Result<Vec<TerminalStatus>> {
    let mut after = 0;
    let mut list = Vec::new();
    loop {
        let Reply::Terminals { terminals, next } =
            request(client, Request::List { after, limit: 8 })?
        else {
            bail!("unexpected Daemon Terminal list response");
        };
        list.extend(terminals);
        let Some(next) = next else { break };
        ensure!(next > after, "Daemon Terminal page did not advance");
        after = next;
    }
    Ok(list)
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
