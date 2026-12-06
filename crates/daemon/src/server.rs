use std::{
    collections::BTreeMap,
    fmt::Write as _,
    io,
    sync::Arc,
    sync::mpsc::{self, Receiver, Sender, SyncSender},
    thread::{self, Scope},
    time::{Duration, Instant},
};

use anyhow::Context;

use crate::{
    REQUEST_TIME, STOP_TIME,
    events::Journal,
    platform::{Accept, Connection, Endpoint, GuiOwner, Server, WakeHandle},
    protocol::{
        self, Answer, EventKind, IncomingCall, Instance, Outcome, Phase, Reply, Request,
        SURFACE_EXPIRED,
    },
    registry::{Registry, bounded},
    surface::StaleCapture,
};

const MAX_CLIENTS: usize = 8;
const GUI_LEASE_MS: u32 = 6000;
pub(crate) mod desktop;
#[cfg(windows)]
mod windows_handoff;

struct GuiLease {
    token: String,
    expires: Instant,
    owner: GuiOwner,
    graphics: Option<String>,
    frame_due: Option<Instant>,
    visible: BTreeMap<String, Option<Instant>>,
}

#[cfg(test)]
mod supervised_tests;

struct Stop {
    reply: SyncSender<Reply>,
    deadline: Instant,
}

enum Message {
    Request(Request, SyncSender<Reply>, GuiOwner),
    Searched {
        terminal: String,
        lease: String,
        found: anyhow::Result<crate::registry::search::Found>,
        reply: SyncSender<Reply>,
        deadline: Instant,
    },
    SshFilesResolved {
        terminal: String,
        lease: String,
        host: String,
        cwd: String,
        source: (loomterm_runtime::term::ssh::Probe, u64),
        route: Option<Vec<String>>,
        reply: SyncSender<Reply>,
        deadline: Instant,
    },
    Closed,
}

struct Clients {
    active: usize,
    wake: WakeHandle,
    outgoing: Sender<Message>,
    incoming: Receiver<Message>,
    journal: Arc<Journal>,
}

struct Client {
    wake: WakeHandle,
    messages: Sender<Message>,
    instance: Instance,
    journal: Arc<Journal>,
}

pub(crate) fn run(
    endpoint: &Endpoint,
    root: &std::path::Path,
    idle: Duration,
) -> anyhow::Result<()> {
    run_daemon(
        endpoint,
        root,
        idle,
        #[cfg(windows)]
        None,
    )
}

#[cfg(windows)]
pub(crate) fn run_with_handoff(
    endpoint: &Endpoint,
    root: &std::path::Path,
    idle: Duration,
    application: crate::windows_default_terminal::Application,
    required: bool,
) -> anyhow::Result<()> {
    run_daemon(endpoint, root, idle, Some((application, required)))
}

fn run_daemon(
    endpoint: &Endpoint,
    root: &std::path::Path,
    idle: Duration,
    #[cfg(windows)] handoff_application: Option<(
        crate::windows_default_terminal::Application,
        bool,
    )>,
) -> anyhow::Result<()> {
    let mut listener = match endpoint.bind() {
        Ok(listener) => listener,
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => return Ok(()),
        Err(error) => return Err(error).context("bind Daemon endpoint"),
    };
    let instance = identity()?;
    let registry = Registry::new(
        instance.id.clone(),
        listener.wake_handle(),
        root.join(loomterm_runtime::term::shell::DIRECTORY),
    );
    let workspace = crate::workspace::Workspace::load(root);
    thread::scope(|scope| {
        serve(
            scope,
            &mut listener,
            instance,
            registry,
            workspace,
            idle,
            #[cfg(windows)]
            handoff_application,
        )
    })
}

fn serve<'scope>(
    scope: &'scope Scope<'scope, '_>,
    listener: &mut Server,
    instance: Instance,
    mut registry: Registry,
    mut workspace: crate::workspace::Workspace,
    idle: Duration,
    #[cfg(windows)] handoff_application: Option<(
        crate::windows_default_terminal::Application,
        bool,
    )>,
) -> anyhow::Result<()> {
    let mut clients = Clients::new(listener.wake_handle());
    let mut idle_deadline = Some(Instant::now() + idle);
    let mut stopping = false;
    let mut current_stop: Option<Stop> = None;
    let mut cleanup_error = None;
    let mut gui: Option<GuiLease> = None;
    let mut searching = false;
    let mut resolving_ssh = false;
    let mut save_folders = None;
    let desktop = Arc::new(desktop::Desktop::new(listener.wake_handle()));
    #[cfg(windows)]
    let mut handoff = match handoff_application {
        Some((application, required)) => {
            match windows_handoff::Admission::register(listener.wake_handle(), application) {
                Ok(admission) => Some(admission),
                Err(error) if required => return Err(error).context("Register Terminal Handoff"),
                Err(error) => {
                    eprintln!("loomterm-daemon: register Terminal Handoff: {error:#}");
                    None
                }
            }
        }
        None => None,
    };

    loop {
        let mut final_folders = Vec::new();
        let mut expired_terminals = Vec::new();
        let failure = registry.finish_completed(
            |status, folder| {
                desktop.finish(&status.terminal);
                if let Some(folder) = folder {
                    final_folders.push((status.terminal.clone(), folder));
                }
                clients
                    .journal
                    .push(Some(status.terminal), EventKind::Exited, Some(status.state));
            },
            |terminal| expired_terminals.push(terminal),
        );
        for (terminal, folder) in final_folders {
            workspace.note_folder(&terminal, folder);
        }
        for terminal in expired_terminals {
            if workspace.forget_terminal(&terminal) {
                clients.journal.push(None, EventKind::Workspace, None);
            }
        }
        for change in registry.take_changes() {
            let terminal = change.terminal;
            if let Some(folder) = change.folder {
                workspace.note_folder(&terminal, folder);
            }
            if let Some(lease) = gui.as_mut() {
                let now = Instant::now();
                if let Some(due) = lease.visible.get_mut(&terminal) {
                    *due = Some(now);
                }
                if lease.graphics.as_deref() == Some(&terminal) {
                    lease.frame_due = Some(now);
                }
            }
            if change.metadata_changed {
                clients
                    .journal
                    .push(Some(terminal.clone()), EventKind::Metadata, None);
            }
            clients
                .journal
                .push(Some(terminal), EventKind::Surface, None);
        }
        if stopping && let Some(failure) = failure {
            cleanup_error.get_or_insert(failure);
        }
        let now = Instant::now();
        if !stopping && workspace.has_pending_folders() {
            let due = save_folders.get_or_insert(now + Duration::from_secs(2));
            if *due <= now {
                if let Err(error) = workspace.save_folders() {
                    eprintln!("Save Workspace folders: {error:#}");
                }
                save_folders = workspace
                    .has_pending_folders()
                    .then(|| now + Duration::from_secs(30));
            }
        } else {
            save_folders = None;
        }
        if gui.as_ref().is_some_and(|lease| lease.expires <= now) {
            gui = None;
            registry.graphics_focus(None)?;
            registry.visible_surfaces(Vec::new())?;
            desktop.focus(None, |id, bytes| {
                let _ = registry.desktop_reply(id, bytes);
            });
        }
        let desktop_due = desktop.expire(now, |id, bytes| {
            let _ = registry.desktop_reply(id, bytes);
        });
        if desktop.take_change() {
            clients.journal.push(None, EventKind::Desktop, None);
        }
        if !stopping && let Some(lease) = gui.as_mut() {
            let tick = |terminal: &String, deadline: &mut Option<Instant>| {
                if deadline.is_some_and(|due| due <= now) {
                    let (changed, next) = registry.graphics_tick(terminal, now);
                    *deadline = next.map(|delay| now + delay);
                    if changed {
                        clients
                            .journal
                            .push(Some(terminal.clone()), EventKind::Surface, None);
                    }
                }
            };
            for (terminal, deadline) in &mut lease.visible {
                tick(terminal, deadline);
            }
            if let Some(terminal) = lease
                .graphics
                .as_ref()
                .filter(|id| !lease.visible.contains_key(*id))
            {
                tick(terminal, &mut lease.frame_due);
            }
        }
        if stopping && registry.len() == 0 {
            if let Err(error) = workspace.save_folders() {
                let message = format!("Save Workspace folders: {error:#}");
                eprintln!("{message}");
                cleanup_error.get_or_insert(message);
            }
            if let Some(stop) = current_stop.take() {
                let reply = match cleanup_error {
                    Some(message) => error(message),
                    None => Reply::Status {
                        phase: Phase::Stopped,
                        terminals: 0,
                    },
                };
                let _ = stop.reply.send(reply);
            }
            return Ok(());
        }
        if current_stop
            .as_ref()
            .is_some_and(|stop| stop.deadline <= now)
        {
            let stop = current_stop.take().unwrap();
            let _ = stop
                .reply
                .send(error("Daemon is still reclaiming Terminal resources"));
        }

        while let Ok(message) = clients.incoming.try_recv() {
            let (request, response, owner) = match message {
                Message::Request(request, response, owner) => (request, response, owner),
                Message::Searched {
                    terminal,
                    lease,
                    found,
                    reply,
                    deadline,
                } => {
                    searching = false;
                    let result = if stopping || deadline <= Instant::now() {
                        error("Search expired")
                    } else if !gui
                        .as_ref()
                        .is_some_and(|g| g.token == lease && g.expires > Instant::now())
                    {
                        error("GUI lease expired during search")
                    } else {
                        match found.and_then(|hit| registry.finish_search(&terminal, hit)) {
                            Ok(matched) => Reply::Search { matched },
                            Err(cause) => error(format!("{cause:#}")),
                        }
                    };
                    let _ = reply.send(result);
                    continue;
                }
                Message::SshFilesResolved {
                    terminal,
                    lease,
                    host,
                    cwd,
                    source,
                    mut route,
                    reply,
                    deadline,
                } => {
                    resolving_ssh = false;
                    if stopping
                        || deadline <= Instant::now()
                        || !ssh_files_focused(gui.as_ref(), &lease, &terminal)
                        || registry
                            .ssh_files_source(&terminal, &host, &cwd)
                            .ok()
                            .flatten()
                            != Some(source)
                    {
                        route = None;
                    }
                    let _ = reply.send(Reply::SshFilesRoute { route });
                    continue;
                }
                Message::Closed => {
                    clients.active -= 1;
                    continue;
                }
            };
            let reply = match request {
                Request::Hello => Reply::Hello {
                    version: protocol::VERSION,
                    capabilities: protocol::CAPABILITIES
                        .iter()
                        .map(|name| (*name).into())
                        .collect(),
                },
                Request::Status => Reply::Status {
                    phase: if stopping {
                        Phase::Stopping
                    } else {
                        Phase::Ready
                    },
                    terminals: registry.len(),
                },
                Request::Create(_) if stopping => error("Daemon is stopping"),
                Request::Create(spec) => {
                    let result = workspace.create(spec, &mut registry, &desktop);
                    if let Ok(status) = &result {
                        clients.journal.push(
                            Some(status.terminal.clone()),
                            EventKind::Created,
                            Some(status.state.clone()),
                        );
                        clients.journal.push(None, EventKind::Workspace, None);
                    }
                    terminal(result)
                }
                Request::List { after, limit } => {
                    let terminals = registry.list(after, limit);
                    let next = terminals
                        .last()
                        .and_then(|status| status.terminal.rsplit_once(':')?.1.parse().ok());
                    Reply::Terminals { terminals, next }
                }
                Request::Inspect { terminal: id } => terminal(registry.inspect(&id, true)),
                Request::TerminalMetadata { terminal: id } => {
                    terminal(registry.inspect(&id, false))
                }
                Request::SshFilesRoute {
                    terminal,
                    lease,
                    host,
                    cwd,
                } => {
                    if !ssh_files_focused(gui.as_ref(), &lease, &terminal) {
                        error("An active GUI lease and focused Terminal are required")
                    } else if stopping || resolving_ssh {
                        Reply::SshFilesRoute { route: None }
                    } else {
                        match registry.ssh_files_source(&terminal, &host, &cwd) {
                            Ok(Some(source)) => {
                                let deadline = Instant::now() + REQUEST_TIME;
                                let sender = clients.outgoing.clone();
                                let wake = clients.wake.clone();
                                let reply = response.clone();
                                match thread::Builder::new()
                                    .name("loomterm-ssh-route".into())
                                    .spawn_scoped(scope, move || {
                                        let route = source.0.resolve().ok().flatten();
                                        if sender
                                            .send(Message::SshFilesResolved {
                                                terminal,
                                                lease,
                                                host,
                                                cwd,
                                                source,
                                                route,
                                                reply,
                                                deadline,
                                            })
                                            .is_ok()
                                        {
                                            wake.wake();
                                        }
                                    }) {
                                    Ok(_) => {
                                        resolving_ssh = true;
                                        continue;
                                    }
                                    Err(cause) => {
                                        error(format!("start SSH Files resolver: {cause}"))
                                    }
                                }
                            }
                            Ok(None) => Reply::SshFilesRoute { route: None },
                            Err(cause) => error(format!("read SSH Files source: {cause}")),
                        }
                    }
                }
                Request::Close { terminal: id } => {
                    if let Some(pane) = workspace.pane_for_terminal(&id) {
                        let change = match workspace.edit(
                            workspace.revision(),
                            crate::workspace::Edit::ClosePane { pane },
                            &mut registry,
                            &desktop,
                            (None, None),
                        ) {
                            Ok(change) => change,
                            Err(cause) => {
                                let _ = response.send(error(format!("{cause:#}")));
                                continue;
                            }
                        };
                        clients.journal.push(None, EventKind::Workspace, None);
                        for status in change.stopping {
                            clients.journal.push(
                                Some(status.terminal),
                                EventKind::Stopping,
                                Some(status.state),
                            );
                        }
                        if gui.as_ref().and_then(|lease| lease.graphics.as_deref()) == Some(&id) {
                            desktop.focus(None, |_, _| {});
                        }
                    }
                    let result = registry.close(&id);
                    if let Ok((status, true)) = &result {
                        if gui.as_ref().and_then(|lease| lease.graphics.as_deref())
                            == Some(id.as_str())
                        {
                            desktop.focus(None, |_, _| {});
                        }
                        clients.journal.push(
                            Some(id),
                            EventKind::Stopping,
                            Some(status.state.clone()),
                        );
                    }
                    terminal(result.map(|(status, _)| status))
                }
                Request::Input {
                    terminal,
                    bytes,
                    gui: token,
                } => gui_control(gui.as_ref(), token.as_deref(), || {
                    registry.input(&terminal, bytes)
                }),
                Request::Paste {
                    terminal,
                    lease,
                    text,
                    bracketed,
                } => gui_control(gui.as_ref(), Some(&lease), || {
                    registry.paste(&terminal, text, bracketed)
                }),
                Request::Resize {
                    terminal,
                    size,
                    gui: token,
                } => gui_control(gui.as_ref(), token.as_deref(), || {
                    registry.resize(&terminal, size)
                }),
                Request::Read {
                    terminal,
                    offset,
                    lines,
                } => match registry.read(&terminal, offset, lines) {
                    Ok(text) => Reply::Text { text },
                    Err(cause) => error(format!("{cause:#}")),
                },
                Request::Tail { terminal, lines } => match registry.tail(&terminal, lines) {
                    Ok(text) => Reply::Text { text },
                    Err(cause) => error(format!("{cause:#}")),
                },
                Request::ReadSelection {
                    terminal,
                    grid_epoch,
                    start,
                    end,
                } => match registry.read_selection(&terminal, grid_epoch, start, end) {
                    Ok(text) => Reply::Text { text },
                    Err(cause) => error(format!("{cause:#}")),
                },
                Request::InputModes { terminal } => match registry.input_modes(&terminal) {
                    Ok((modes, win32)) => Reply::InputModes { modes, win32 },
                    Err(cause) => error(format!("{cause:#}")),
                },
                Request::Configure {
                    terminal,
                    config,
                    palette,
                } => unit(registry.configure(&terminal, config, palette)),
                Request::Surface { terminal, since } => match registry.surface(&terminal, since) {
                    Ok(update) => Reply::Surface { update },
                    Err(cause) => error(format!("{cause:#}")),
                },
                Request::SurfacePage {
                    terminal,
                    revision,
                    start,
                    row,
                } => match registry.surface_page(&terminal, revision, start, row) {
                    Ok(page) => Reply::SurfacePage { page },
                    Err(cause) if cause.is::<StaleCapture>() => Reply::Error {
                        code: SURFACE_EXPIRED,
                        message: cause.to_string(),
                    },
                    Err(cause) => error(format!("{cause:#}")),
                },
                Request::ImagePage {
                    terminal,
                    revision,
                    version,
                    offset,
                } => match registry.image_page(&terminal, revision, version, offset) {
                    Ok(page) => Reply::ImagePage { page },
                    Err(cause) if cause.is::<StaleCapture>() => Reply::Error {
                        code: SURFACE_EXPIRED,
                        message: cause.to_string(),
                    },
                    Err(cause) => error(format!("{cause:#}")),
                },
                Request::Scroll {
                    terminal,
                    lines,
                    gui: token,
                } => gui_control(gui.as_ref(), token.as_deref(), || {
                    registry.scroll(&terminal, lines)
                }),
                Request::ScrollTo {
                    terminal,
                    offset,
                    gui: token,
                } => gui_control(gui.as_ref(), token.as_deref(), || {
                    registry.scroll_to(&terminal, offset)
                }),
                Request::ResetInputModes {
                    terminal,
                    gui: token,
                } => gui_control(gui.as_ref(), token.as_deref(), || {
                    registry.reset_input_modes(&terminal)
                }),
                Request::Clear {
                    terminal,
                    gui: token,
                } => gui_control(gui.as_ref(), token.as_deref(), || registry.clear(&terminal)),
                Request::JumpPrompt {
                    terminal,
                    up,
                    gui: token,
                } => gui_control(gui.as_ref(), token.as_deref(), || {
                    registry.jump_prompt(&terminal, up)
                }),
                Request::GuiAttach { .. } if stopping => error("Daemon is stopping"),
                Request::Search {
                    lease,
                    terminal,
                    query,
                    backwards,
                } => {
                    if gui
                        .as_ref()
                        .is_some_and(|g| g.token == lease && g.expires > Instant::now())
                    {
                        if query.is_empty() {
                            match registry.clear_search(&terminal) {
                                Ok(()) => Reply::Ok,
                                Err(cause) => error(format!("{cause:#}")),
                            }
                        } else if stopping || searching {
                            error("Daemon is stopping or a search is already running")
                        } else {
                            match registry.prepare_search(&terminal, query, backwards) {
                                Ok(task) => {
                                    let deadline = Instant::now() + REQUEST_TIME;
                                    let sender = clients.outgoing.clone();
                                    let wake = clients.wake.clone();
                                    let reply = response.clone();
                                    match thread::Builder::new()
                                        .name("loomterm-search".into())
                                        .spawn_scoped(scope, move || {
                                            let found = task.run(deadline);
                                            if sender
                                                .send(Message::Searched {
                                                    terminal,
                                                    lease,
                                                    found,
                                                    reply,
                                                    deadline,
                                                })
                                                .is_ok()
                                            {
                                                wake.wake();
                                            }
                                        }) {
                                        Ok(_) => {
                                            searching = true;
                                            continue;
                                        }
                                        Err(cause) => {
                                            error(format!("start Terminal search: {cause}"))
                                        }
                                    }
                                }
                                Err(cause) => error(format!("{cause:#}")),
                            }
                        }
                    } else {
                        Reply::Error {
                            code: -32003,
                            message: "GUI lease has expired or belongs to another client".into(),
                        }
                    }
                }
                Request::GraphicsFocus { lease, terminal } => {
                    match gui
                        .as_mut()
                        .filter(|owner| owner.token == lease && owner.expires > Instant::now())
                    {
                        Some(owner) if !stopping => {
                            match registry.graphics_focus(terminal.as_deref()) {
                                Ok(()) => {
                                    desktop.focus(terminal.as_deref(), |id, bytes| {
                                        let _ = registry.desktop_reply(id, bytes);
                                    });
                                    owner.frame_due = terminal.as_ref().map(|_| Instant::now());
                                    owner.graphics = terminal;
                                    Reply::Ok
                                }
                                Err(cause) => error(format!("{cause:#}")),
                            }
                        }
                        _ => error("GUI lease has expired or belongs to another client"),
                    }
                }
                Request::DesktopEvent { lease, terminal } => {
                    gui_reply(gui.as_ref(), Some(&lease), || Reply::Desktop {
                        event: desktop.take(&terminal),
                    })
                }
                Request::DesktopCommit {
                    lease,
                    terminal,
                    ticket,
                } => gui_reply(gui.as_ref(), Some(&lease), || {
                    if !registry.desktop_active(&terminal) {
                        return error("Terminal is no longer active");
                    }
                    let lease_expires = gui.as_ref().expect("validated GUI lease").expires;
                    match desktop.commit(&terminal, ticket, lease_expires) {
                        Ok(millis) => Reply::DesktopCommit { millis },
                        Err(cause) => error(format!("{cause:#}")),
                    }
                }),
                Request::DesktopReply {
                    lease,
                    terminal,
                    ticket,
                    bytes,
                    finished,
                } => gui_reply(gui.as_ref(), Some(&lease), || {
                    match desktop.reply(&terminal, ticket, bytes, finished, |bytes| {
                        registry.desktop_reply(&terminal, bytes)
                    }) {
                        Err(cause)
                            if cause
                                .downcast_ref::<io::Error>()
                                .is_some_and(|cause| cause.kind() == io::ErrorKind::WouldBlock) =>
                        {
                            Reply::Error {
                                code: protocol::DESKTOP_BUSY,
                                message: "Terminal reply queue is full".into(),
                            }
                        }
                        result => unit(result),
                    }
                }),
                Request::NotificationReply {
                    lease,
                    terminal,
                    response,
                } => gui_reply(gui.as_ref(), Some(&lease), || {
                    unit(
                        desktop::notification_reply(response)
                            .and_then(|bytes| registry.desktop_reply(&terminal, bytes)),
                    )
                }),
                Request::GuiAttach { token, .. } => {
                    let fresh = token.is_none();
                    let reply = gui_attach(&mut gui, token, owner);
                    if fresh && matches!(reply, Reply::GuiAttached { .. }) {
                        registry.graphics_focus(None)?;
                        registry.visible_surfaces(Vec::new())?;
                        desktop.focus(None, |id, bytes| {
                            let _ = registry.desktop_reply(id, bytes);
                        });
                    }
                    reply
                }
                Request::GuiDetach { token } => {
                    if gui.as_ref().is_some_and(|lease| lease.token == token) {
                        gui = None;
                        registry.graphics_focus(None)?;
                        registry.visible_surfaces(Vec::new())?;
                        desktop.focus(None, |id, bytes| {
                            let _ = registry.desktop_reply(id, bytes);
                        });
                        Reply::Ok
                    } else {
                        error("GUI lease has expired or belongs to another client")
                    }
                }
                Request::Events { .. } => {
                    unreachable!("event waits are handled by the connection worker")
                }
                Request::Workspace {
                    offset,
                    revision,
                    instance: expected,
                } if (offset == 0 && revision.is_none() && expected.is_none())
                    || (revision.is_some() && expected.as_deref() == Some(&instance.id)) =>
                {
                    if revision.is_some_and(|revision| revision != workspace.revision()) {
                        Reply::Error {
                            code: protocol::WORKSPACE_CHANGED,
                            message: "Workspace changed; refresh the layout".into(),
                        }
                    } else {
                        match workspace.page(offset, revision) {
                            Ok(page) => Reply::Workspace {
                                page: Box::new(page),
                            },
                            Err(cause) => error(format!("{cause:#}")),
                        }
                    }
                }
                Request::Workspace { .. } => {
                    error("Workspace read requires a matching Daemon instance and revision")
                }
                Request::WorkspaceEdit { .. } if stopping => error("Daemon is stopping"),
                Request::WorkspaceEdit {
                    instance: expected, ..
                } if expected != instance.id => {
                    error("Workspace edit belongs to a different Daemon instance")
                }
                Request::WorkspaceEdit {
                    revision,
                    edit,
                    config,
                    palette,
                    ..
                } => {
                    match workspace.edit(
                        revision,
                        *edit,
                        &mut registry,
                        &desktop,
                        (config, palette),
                    ) {
                        Ok(change) => {
                            if let Some(status) = change.created {
                                clients.journal.push(
                                    Some(status.terminal),
                                    EventKind::Created,
                                    Some(status.state),
                                );
                            }
                            for status in change.stopping {
                                clients.journal.push(
                                    Some(status.terminal),
                                    EventKind::Stopping,
                                    Some(status.state),
                                );
                            }
                            clients.journal.push(None, EventKind::Workspace, None);
                            Reply::WorkspaceEdited {
                                revision: workspace.revision(),
                                pane: change.pane,
                            }
                        }
                        Err(cause) => error(format!("{cause:#}")),
                    }
                }
                Request::VisibleSurfaces { lease, terminals } => {
                    match gui.as_mut().filter(|current| {
                        current.token == lease && current.expires > Instant::now()
                    }) {
                        Some(current) if !stopping => {
                            let result = registry.visible_surfaces(terminals.clone()).map(|()| {
                                let mut prior = std::mem::take(&mut current.visible);
                                current.visible = terminals
                                    .into_iter()
                                    .map(|id| {
                                        let due = prior
                                            .remove(&id)
                                            .unwrap_or_else(|| Some(Instant::now()));
                                        (id, due)
                                    })
                                    .collect();
                            });
                            unit(result)
                        }
                        _ => error("GUI lease has expired or belongs to another client"),
                    }
                }
                Request::Stop if current_stop.is_some() => error("Daemon stop already in progress"),
                Request::Stop => {
                    if !stopping {
                        clients.journal.push(None, EventKind::Stopping, None);
                    }
                    stopping = true;
                    #[cfg(windows)]
                    drop(handoff.take());
                    idle_deadline = None;
                    registry.stop_all();
                    current_stop = Some(Stop {
                        reply: response,
                        deadline: Instant::now() + STOP_TIME,
                    });
                    continue;
                }
            };
            let _ = response.send(reply);
        }

        #[cfg(windows)]
        if let Some(admission) = &mut handoff {
            admission.drain(
                &mut registry,
                &mut workspace,
                &desktop,
                &clients.journal,
                || gui.as_ref().is_some_and(|lease| !lease.owner.exited()),
            );
        }

        if stopping && registry.len() == 0 {
            continue;
        }
        if !stopping {
            if registry.len() == 0 && clients.active == 0 && gui.is_none() {
                idle_deadline.get_or_insert_with(|| Instant::now() + idle);
            } else {
                idle_deadline = None;
            }
        }
        let deadline = if stopping {
            current_stop.as_ref().map(|stop| stop.deadline)
        } else {
            gui.as_ref()
                .map(|lease| {
                    let focused_due = lease
                        .graphics
                        .as_ref()
                        .filter(|id| !lease.visible.contains_key(*id))
                        .and(lease.frame_due);
                    lease
                        .visible
                        .values()
                        .filter_map(|due| *due)
                        .chain(focused_due)
                        .fold(lease.expires, Instant::min)
                })
                .or(idle_deadline)
                .into_iter()
                .chain(desktop_due)
                .chain(save_folders)
                .min()
        };
        let connection = match listener.accept(deadline, clients.active < MAX_CLIENTS) {
            Ok(connection) => connection,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                #[cfg(windows)]
                drop(handoff.take());
                if let Some(stop) = current_stop.take() {
                    let _ = stop.reply.send(self::error(format!(
                        "Daemon listener failed during shutdown: {error}"
                    )));
                }
                registry.stop_all();
                registry
                    .wait_after_endpoint_loss(STOP_TIME)
                    .context("Terminal cleanup after losing the Daemon endpoint")?;
                return Err(error).context("accept Daemon connection");
            }
        };
        match connection {
            Accept::Connection(connection) => {
                clients.start(scope, connection, &instance);
                idle_deadline = None;
            }
            Accept::TimedOut
                if !stopping && idle_deadline.is_some_and(|due| due <= Instant::now()) =>
            {
                #[cfg(windows)]
                if handoff.as_mut().is_some_and(|admission| {
                    !admission.close_if_empty(
                        &mut registry,
                        &mut workspace,
                        &desktop,
                        &clients.journal,
                    )
                }) {
                    idle_deadline = None;
                    continue;
                }
                #[cfg(windows)]
                drop(handoff.take());
                if let Err(error) = workspace.save_folders() {
                    eprintln!("Save Workspace folders: {error:#}");
                }
                return Ok(());
            }
            Accept::TimedOut | Accept::Woken => (),
        }
    }
}

impl Clients {
    fn new(wake: WakeHandle) -> Self {
        let (outgoing, incoming) = mpsc::channel();
        Self {
            active: 0,
            wake,
            outgoing,
            incoming,
            journal: Arc::new(Journal::default()),
        }
    }

    fn start<'scope>(
        &mut self,
        scope: &'scope Scope<'scope, '_>,
        connection: Connection,
        instance: &Instance,
    ) {
        let client = Client {
            wake: self.wake.clone(),
            messages: self.outgoing.clone(),
            instance: instance.clone(),
            journal: self.journal.clone(),
        };
        self.active += 1;
        let _ = thread::Builder::new()
            .name("loomterm-control".into())
            .spawn_scoped(scope, move || client.serve(connection));
    }
}

impl Client {
    fn serve(self, mut connection: Connection) {
        connection.set_deadline(Instant::now() + REQUEST_TIME);
        let Ok(call) = protocol::read::<IncomingCall>(&mut connection) else {
            return;
        };
        let id = call.id;
        let outcome = match call.request() {
            Err((code, message)) => Outcome::Error {
                code,
                message: message.into(),
            },
            Ok(Request::GuiAttach { version, .. }) if version != Some(protocol::VERSION) => {
                let offered = version.map_or_else(|| "unspecified".to_owned(), |v| v.to_string());
                Outcome::Error {
                    code: -32012,
                    message: format!(
                        "GUI protocol version {offered} is incompatible with Daemon version {}",
                        protocol::VERSION
                    ),
                }
            }
            Ok(request) => match match request {
                Request::Events { after, wait_ms } => self.journal.read(after, wait_ms),
                request => {
                    let limit = if matches!(request, Request::Stop) {
                        STOP_TIME + REQUEST_TIME
                    } else {
                        REQUEST_TIME
                    };
                    let (response, reply) = mpsc::sync_channel(1);
                    let owner = if matches!(request, Request::GuiAttach { token: None, .. }) {
                        GuiOwner::from_connection(&connection)
                    } else {
                        GuiOwner::default()
                    };
                    self.send(Message::Request(request, response, owner));
                    reply
                        .recv_timeout(limit)
                        .unwrap_or_else(|_| error("request timed out; its outcome may be unknown"))
                }
            } {
                Reply::Error { code, message } => Outcome::Error { code, message },
                reply => Outcome::Result(reply),
            },
        };
        respond(connection, &self.instance, id, outcome);
    }

    fn send(&self, message: Message) {
        if self.messages.send(message).is_ok() {
            self.wake.wake();
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.send(Message::Closed);
    }
}

fn respond(mut connection: Connection, instance: &Instance, id: u64, outcome: Outcome) {
    connection.set_deadline(Instant::now() + REQUEST_TIME);
    let response = Answer {
        jsonrpc: "2.0".into(),
        id,
        instance: instance.clone(),
        outcome,
    };
    if protocol::write(&mut connection, &response).is_ok() {
        let _ = connection.finish_response();
    }
}

fn unit(result: anyhow::Result<()>) -> Reply {
    match result {
        Ok(()) => Reply::Ok,
        Err(cause)
            if cause
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::WouldBlock) =>
        {
            Reply::Error {
                code: -32002,
                message: cause.to_string(),
            }
        }
        Err(cause) => error(format!("{cause:#}")),
    }
}

fn gui_control(
    lease: Option<&GuiLease>,
    token: Option<&str>,
    operation: impl FnOnce() -> anyhow::Result<()>,
) -> Reply {
    gui_reply(lease, token, || unit(operation()))
}

fn ssh_files_focused(gui: Option<&GuiLease>, token: &str, terminal: &str) -> bool {
    gui.is_some_and(|lease| {
        lease.token == token
            && lease.expires > Instant::now()
            && lease.graphics.as_deref() == Some(terminal)
    })
}

fn gui_reply(
    lease: Option<&GuiLease>,
    token: Option<&str>,
    operation: impl FnOnce() -> Reply,
) -> Reply {
    if let Some(token) = token
        && !lease.is_some_and(|lease| lease.token == token && lease.expires > Instant::now())
    {
        return Reply::Error {
            code: -32003,
            message: "GUI lease has expired or belongs to another client".into(),
        };
    }
    operation()
}

fn terminal(result: anyhow::Result<protocol::TerminalStatus>) -> Reply {
    match result {
        Ok(status) => Reply::Terminal { status },
        Err(cause) => error(format!("{cause:#}")),
    }
}

fn error(message: impl Into<String>) -> Reply {
    Reply::Error {
        code: -32000,
        message: bounded(message.into(), 1024),
    }
}

fn identity() -> anyhow::Result<Instance> {
    Ok(Instance {
        id: random_token()?,
        pid: std::process::id(),
    })
}

fn random_token() -> anyhow::Result<String> {
    let mut nonce = [0_u8; 16];
    getrandom::fill(&mut nonce).map_err(|error| anyhow::anyhow!("create Daemon token: {error}"))?;
    let mut token = String::with_capacity(nonce.len() * 2);
    for byte in nonce {
        write!(token, "{byte:02x}").expect("writing a String is infallible");
    }
    Ok(token)
}

fn gui_attach(gui: &mut Option<GuiLease>, token: Option<String>, owner: GuiOwner) -> Reply {
    let now = Instant::now();
    if gui
        .as_ref()
        .is_some_and(|lease| lease.expires <= now || (token.is_none() && lease.owner.exited()))
    {
        *gui = None;
    }
    let expires = now + Duration::from_millis(u64::from(GUI_LEASE_MS));
    let token = match (gui.as_mut(), token) {
        (Some(lease), Some(token)) if lease.token == token => {
            lease.expires = expires;
            token
        }
        (Some(lease), None) => {
            let remaining = lease.expires.saturating_duration_since(now);
            return Reply::GuiBusy {
                retry_ms: (remaining.as_millis() as u32 + 1).min(GUI_LEASE_MS),
            };
        }
        (Some(_), Some(_)) => return error("GUI lease belongs to another client"),
        (None, Some(_)) => return error("GUI lease has expired"),
        (None, None) => {
            let token = match random_token() {
                Ok(token) => token,
                Err(cause) => return error(cause.to_string()),
            };
            *gui = Some(GuiLease {
                token: token.clone(),
                expires,
                owner,
                graphics: None,
                frame_due: None,
                visible: BTreeMap::new(),
            });
            token
        }
    };
    Reply::GuiAttached {
        token,
        lease_ms: GUI_LEASE_MS,
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::Write as _,
        path::{Path, PathBuf},
    };

    use super::*;
    use crate::client::{Client as RpcClient, retry, unavailable};
    use crate::protocol::{GridSize, LaunchSpec};
    use crate::remote_surface::RemoteSurface;

    #[test]
    fn a_stalled_control_client_does_not_block_status_or_stop() {
        let root = TestDirectory::new();
        let endpoint = Endpoint::new(&root.0).unwrap();
        let client = RpcClient::new(root.0.clone()).unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(|| {
                run(&endpoint, &root.0, Duration::from_secs(3)).unwrap();
            });
            let deadline = Instant::now() + REQUEST_TIME;
            let mut stalled = loop {
                match endpoint.connect(deadline) {
                    Ok(connection) => break connection,
                    Err(error) if unavailable(&error) => retry(deadline).unwrap(),
                    Err(error) => panic!("control endpoint: {error}"),
                }
            };
            stalled.write_all(&[0]).unwrap();

            let response_time = REQUEST_TIME / 2;
            let ready = client
                .exchange(Request::Status, Instant::now() + response_time)
                .unwrap();
            assert!(matches!(
                ready.reply,
                Reply::Status {
                    phase: Phase::Ready,
                    terminals: 0
                }
            ));
            let mut invalid = endpoint.connect(Instant::now() + response_time).unwrap();
            protocol::write(
                &mut invalid,
                &serde_json::json!({
                    "jsonrpc": "2.0", "id": 47, "method": "resize", "params": {}
                }),
            )
            .unwrap();
            let invalid: Answer = protocol::read(&mut invalid).unwrap();
            assert_eq!(invalid.id, 47);
            assert!(matches!(
                invalid.outcome,
                Outcome::Error { code: -32602, .. }
            ));
            let stopped = client
                .exchange(Request::Stop, Instant::now() + response_time)
                .unwrap();
            assert_eq!(ready.instance.id, stopped.instance.id);
            assert!(matches!(
                stopped.reply,
                Reply::Status {
                    phase: Phase::Stopped,
                    terminals: 0
                }
            ));

            drop(stalled);
            server.join().unwrap();
        });
    }

    #[test]
    fn real_terminal_input_and_lifecycle_are_visible_at_the_control_endpoint() {
        let root = TestDirectory::new();
        let endpoint = Endpoint::new(&root.0).unwrap();
        let client = RpcClient::new(root.0.clone()).unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(|| {
                run(&endpoint, &root.0, Duration::from_secs(3)).unwrap();
            });
            let deadline = Instant::now() + REQUEST_TIME;
            let ready = loop {
                match client.request(Request::Hello) {
                    Ok(response) => break response,
                    Err(error) if unavailable(&error) => retry(deadline).unwrap(),
                    Err(error) => panic!("query capabilities: {error}"),
                }
            };
            let instance = ready.instance.id;
            assert!(matches!(ready.reply, Reply::Hello { .. }));

            #[cfg(windows)]
            let (program, input) = (
                vec!["cmd.exe".into(), "/D".into(), "/Q".into()],
                "echo %LOOMTERM_RPC_PROBE%\r",
            );
            #[cfg(unix)]
            let (program, input) = (
                vec!["/bin/sh".into(), "-i".into()],
                "printf '%s\\n' \"$LOOMTERM_RPC_PROBE\"\n",
            );
            let request = |request| {
                let response = client.request(request).unwrap();
                assert_eq!(response.instance.id, instance);
                response.reply
            };
            let marker = "rpc-variable-retained";
            let obsolete = Request::GuiAttach {
                token: None,
                version: None,
            };
            assert!(matches!(
                request(obsolete),
                Reply::Error { code: -32012, message } if message.contains("unspecified")
            ));
            let Reply::GuiAttached { token, .. } = request(Request::gui_attach(None)) else {
                panic!("first native client acquires its lease");
            };
            assert!(matches!(
                request(Request::GuiAttach {
                    token: Some(token.clone()),
                    version: Some(1),
                }),
                Reply::Error { code: -32012, message } if message.contains("version 1")
            ));
            assert!(matches!(
                request(Request::gui_attach(Some(token.clone()))),
                Reply::GuiAttached { token: renewed, .. } if renewed == token
            ));
            assert!(matches!(
                request(Request::gui_attach(None)),
                Reply::GuiBusy { .. }
            ));
            let Reply::Terminal { status } = request(Request::Create(LaunchSpec {
                cwd: root.0.clone(),
                program,
                env: vec![("LOOMTERM_RPC_PROBE".into(), marker.into())],
                shell_integration: Some(false),
                size: GridSize::default(),
                config: None,
                palette: None,
            })) else {
                panic!("create real terminal");
            };
            let terminal = status.terminal;
            let mut view = RemoteSurface::default();
            assert!(view.refresh(&client, &terminal).unwrap());
            assert_eq!(view.header().unwrap().columns, 80);
            let Reply::Terminals { terminals, .. } = request(Request::List { after: 0, limit: 4 })
            else {
                panic!("list live terminals");
            };
            assert_eq!(terminals[0].terminal, terminal);
            assert!(matches!(
                request(Request::Resize {
                    terminal: terminal.clone(),
                    gui: Some(token.clone()),
                    size: GridSize {
                        columns: 92,
                        ..GridSize::default()
                    },
                }),
                Reply::Ok
            ));
            assert!(matches!(
                request(Request::Input {
                    terminal: terminal.clone(),
                    bytes: input.as_bytes().to_vec(),
                    gui: Some(token.clone()),
                }),
                Reply::Ok
            ));
            let deadline = Instant::now() + STOP_TIME;
            loop {
                let Reply::Text { text } = request(Request::Read {
                    terminal: terminal.clone(),
                    offset: 0,
                    lines: 24,
                }) else {
                    panic!("read shell output");
                };
                if text.contains(marker) {
                    break;
                }
                retry(deadline).expect("shell echoes the environment value through the PTY");
            }
            assert!(view.refresh(&client, &terminal).unwrap());
            assert_eq!(view.header().unwrap().columns, 92);
            assert!(
                view.cells()
                    .unwrap()
                    .iter()
                    .map(|cell| cell.c)
                    .collect::<String>()
                    .contains(marker)
            );
            assert!(matches!(
                request(Request::GuiDetach {
                    token: token.clone()
                }),
                Reply::Ok
            ));
            let Reply::GuiAttached { .. } = request(Request::gui_attach(None)) else {
                panic!("another native client attaches after detach");
            };
            assert!(matches!(
                request(Request::Scroll {
                    terminal: terminal.clone(),
                    lines: 1,
                    gui: Some(token)
                }),
                Reply::Error { code: -32003, .. }
            ));
            assert!(matches!(
                request(Request::Inspect {
                    terminal: terminal.clone()
                }),
                Reply::Terminal {
                    status: protocol::TerminalStatus {
                        state: protocol::TerminalState::Running,
                        ..
                    }
                }
            ));
            assert!(matches!(
                request(Request::Close {
                    terminal: terminal.clone()
                }),
                Reply::Terminal { .. }
            ));
            let mut cursor = 0;
            let mut created = false;
            let mut exited = false;
            let deadline = Instant::now() + STOP_TIME;
            while !exited {
                let Reply::Events {
                    events,
                    next,
                    resync: false,
                } = request(Request::Events {
                    after: cursor,
                    wait_ms: 250,
                })
                else {
                    panic!("read terminal lifecycle events");
                };
                for event in events {
                    if event.terminal.as_deref() == Some(&terminal) {
                        created |= matches!(event.kind, EventKind::Created);
                        if matches!(event.kind, EventKind::Exited) {
                            assert!(matches!(
                                event.state,
                                Some(protocol::TerminalState::Stopped)
                            ));
                            exited = true;
                        }
                    }
                }
                cursor = next;
                assert!(Instant::now() < deadline, "terminal shutdown event");
            }
            assert!(created);
            view.refresh(&client, &terminal).unwrap();
            assert!(
                view.cells()
                    .unwrap()
                    .iter()
                    .map(|cell| cell.c)
                    .collect::<String>()
                    .contains(marker),
                "a completed Terminal retains the final projected viewport"
            );
            assert!(matches!(
                request(Request::Stop),
                Reply::Status {
                    phase: Phase::Stopped,
                    ..
                }
            ));
            server.join().unwrap();
        });
    }

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let id = identity().unwrap().id;
            Self(std::env::temp_dir().join(format!("ld-{}", &id[..12])))
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let path: &Path = &self.0;
            let _ = fs::remove_dir_all(path);
        }
    }
}
