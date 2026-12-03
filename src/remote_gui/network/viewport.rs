use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, Mutex, MutexGuard},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, bail, ensure};
use loomterm_daemon::{
    Client,
    protocol::{EventKind, Reply, Request, TerminalState, TerminalStatus},
    remote_surface::RemoteSurface,
};

use super::{
    Command, Connection, Publisher, Session, Update, desktop, images, list_terminal_page,
    terminal_status, workspace,
};

const MAX_VISIBLE: usize = 16;
const EVENT_WAIT_MS: u32 = 200;

pub(super) type Shared = Arc<Mutex<State>>;

#[derive(Default)]
pub(super) struct State {
    visible: BTreeMap<String, u64>,
    pub(super) focused: Option<String>,
    blurring: Option<String>,
    pub(super) refresh_workspace: bool,
    generation: u64,
    focus_generation: u64,
}

impl State {
    pub(super) fn shared() -> Shared {
        Arc::default()
    }

    pub(super) fn visible(&self, terminal: &str) -> bool {
        self.visible.contains_key(terminal)
    }

    pub(super) fn changed_visibility(&self, terminals: &[String]) -> Option<Vec<String>> {
        (self.visible.len() != terminals.len() || terminals.iter().any(|id| !self.visible(id)))
            .then(|| self.visible.keys().cloned().collect())
    }

    pub(super) fn visible_for_focus_change(&self, terminal: &str) -> Option<Vec<String>> {
        (self.visible(terminal) && self.focused.as_deref() != Some(terminal))
            .then(|| self.visible.keys().cloned().collect())
    }

    pub(super) fn set(
        &mut self,
        terminals: Vec<String>,
        focused: Option<String>,
    ) -> anyhow::Result<()> {
        let mut visible = BTreeMap::new();
        for id in terminals {
            let generation = match self.visible.get(&id) {
                Some(&generation) => generation,
                None => {
                    self.generation = self
                        .generation
                        .checked_add(1)
                        .context("Viewport generation exhausted")?;
                    self.generation
                }
            };
            visible.insert(id, generation);
        }
        self.visible = visible;
        if self.focused != focused {
            self.focus_generation = self
                .focus_generation
                .checked_add(1)
                .context("Focus generation exhausted")?;
            self.blurring = std::mem::replace(&mut self.focused, focused);
        }
        Ok(())
    }

    pub(super) fn accepts(&mut self, id: &str, command: &Command, managed: bool) -> bool {
        if managed {
            match command {
                Command::Resize(_) | Command::Scroll(_) => return self.visible(id),
                Command::FocusReport(false) if self.blurring.as_deref() == Some(id) => {
                    self.blurring = None;
                    return true;
                }
                _ => {}
            }
        }
        self.focused.as_deref() == Some(id)
    }
}

pub(super) fn validate(
    terminals: Vec<String>,
    focused: Option<&str>,
    instance: &str,
) -> anyhow::Result<Vec<String>> {
    ensure!(terminals.len() <= MAX_VISIBLE, "Too many visible Terminals");
    let mut seen = BTreeSet::new();
    for id in &terminals {
        ensure!(
            id.split_once(':').is_some_and(|(owner, number)| {
                owner == instance && number.parse::<u64>().is_ok_and(|number| number != 0)
            }),
            "Invalid visible Terminal ID"
        );
        ensure!(seen.insert(id.as_str()), "Duplicate visible Terminal ID");
    }
    ensure!(
        focused.is_none_or(|id| seen.contains(id)),
        "Focused Terminal is not visible"
    );
    Ok(terminals)
}

#[derive(Clone)]
pub(super) struct Scope {
    shared: Shared,
    terminal: String,
    generation: u64,
    focus_generation: u64,
}

impl Scope {
    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.lock().unwrap()
    }

    pub(super) fn current(&self, state: &State, desktop: bool) -> bool {
        state.visible.get(&self.terminal) == Some(&self.generation)
            && (!desktop
                || (state.focused.as_ref() == Some(&self.terminal)
                    && state.focus_generation == self.focus_generation))
    }
}

pub(super) fn watch(
    session: &Session,
    state: Shared,
    connection: Connection,
    mut updates: Publisher,
    managed: bool,
) -> io::Result<JoinHandle<()>> {
    let client = session.client.clone();
    let instance = session.instance.clone();
    let desktop = session.desktop.then(|| session.token.clone());
    thread::Builder::new()
        .name("loomterm-remote-events".into())
        .spawn(move || {
            let result = (|| {
                let (images, image_worker) = images::Loader::start(client.clone())?;
                let result = Watch {
                    client: &client,
                    instance: &instance,
                    state,
                    connection: &connection,
                    updates: &mut updates,
                    images: &images,
                    desktop: desktop.as_deref(),
                    managed,
                }
                .run();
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

struct Watch<'a> {
    client: &'a Client,
    instance: &'a str,
    state: Shared,
    connection: &'a Connection,
    updates: &'a mut Publisher,
    images: &'a images::Loader,
    desktop: Option<&'a str>,
    managed: bool,
}

#[derive(Default)]
struct TerminalList {
    after: u64,
    items: Vec<TerminalStatus>,
    repeat: bool,
}

impl TerminalList {
    fn step(&mut self, client: &Client, updates: &mut Publisher) -> anyhow::Result<bool> {
        let (items, next) = list_terminal_page(client, self.after)?;
        self.items.extend(items);
        if let Some(after) = next {
            self.after = after;
            return Ok(true);
        }
        updates.publish(Update::Tabs(std::mem::take(&mut self.items)));
        self.after = 0;
        Ok(std::mem::take(&mut self.repeat))
    }
}

impl Watch<'_> {
    fn run(&mut self) -> anyhow::Result<()> {
        let mut after = 0;
        let mut views = BTreeMap::<String, View>::new();
        let mut last_focus = None;
        let mut desktop_pending = true;
        let mut topology_due = self.managed.then(Instant::now);
        let mut topology = workspace::Reader::default();
        let mut tabs = self.managed.then(TerminalList::default);
        let mut metadata = BTreeMap::<String, Instant>::new();
        let mut last_refreshed = String::new();
        while !self.connection.is_closed() {
            let (visible, focused, focus_generation, refresh_workspace) = {
                let mut state = self.state.lock().unwrap();
                (
                    state.visible.clone(),
                    state.focused.clone(),
                    state.focus_generation,
                    std::mem::take(&mut state.refresh_workspace),
                )
            };
            if refresh_workspace {
                topology_due = Some(Instant::now());
            }
            if last_focus != Some(focus_generation) {
                last_focus = Some(focus_generation);
                desktop_pending = true;
            }
            views.retain(|id, view| visible.get(id) == Some(&view.generation));
            self.images.retain(&visible);
            for (id, generation) in &visible {
                views
                    .entry(id.clone())
                    .or_insert_with(|| View::new(*generation));
            }
            if let (Some(lease), Some(id)) = (self.desktop.filter(|_| desktop_pending), &focused) {
                let mut updates = self.scoped(id, visible[id], focus_generation);
                desktop_pending = desktop::receive(self.client, lease, id, &mut updates)?;
            }
            if topology_due.is_some_and(|due| due <= Instant::now()) {
                match topology.step(self.client, self.instance) {
                    Ok(workspace::Progress::Ready(pages)) => {
                        self.updates.publish(Update::Workspace(pages));
                        topology_due = None;
                    }
                    Ok(workspace::Progress::Current) => topology_due = None,
                    Ok(workspace::Progress::Pending) => (),
                    Err(error) => {
                        self.updates.publish(Update::Notice(format!("{error:#}")));
                        topology_due = None;
                    }
                }
            }
            if let Some(list) = &mut tabs
                && !list.step(self.client, self.updates)?
            {
                tabs = None;
            }
            let now = Instant::now();
            if let Some(id) = metadata
                .iter()
                .filter(|(_, deadline)| **deadline <= now)
                .min_by_key(|(_, deadline)| **deadline)
                .map(|(id, _)| id.clone())
            {
                metadata.remove(&id);
                if let Ok(status) =
                    terminal_status(self.client, Request::TerminalMetadata { terminal: id })
                {
                    self.updates.publish(Update::Terminal(status));
                }
            }
            let ready = |entry: &(&String, &View)| entry.1.ready(now);
            let next = views
                .range((
                    std::ops::Bound::Excluded(last_refreshed.clone()),
                    std::ops::Bound::Unbounded,
                ))
                .find(ready)
                .or_else(|| views.iter().find(ready))
                .map(|(id, _)| id.clone());
            if let Some(id) = next {
                last_refreshed.clone_from(&id);
                let view = views.get_mut(&id).expect("visible view");
                let mut updates = self.scoped(&id, view.generation, focus_generation);
                let scope = updates.scope.clone().expect("viewport scope");
                let active = || !self.connection.is_closed() && scope.current(&scope.lock(), false);
                if active() {
                    view.refresh(
                        self.client,
                        &id,
                        &mut updates,
                        self.images,
                        active,
                        self.managed,
                    );
                }
            }
            let deadline = views
                .values()
                .filter_map(View::deadline)
                .chain(metadata.values().copied())
                .chain(topology_due)
                .chain(tabs.as_ref().map(|_| Instant::now()))
                .min();
            let wait_ms = deadline.map_or(EVENT_WAIT_MS, |due| {
                due.saturating_duration_since(Instant::now())
                    .as_millis()
                    .clamp(1, u128::from(EVENT_WAIT_MS)) as u32
            });
            let wait_ms = if self.desktop.is_some() && focused.is_some() && desktop_pending {
                wait_ms.min(25)
            } else {
                wait_ms
            };
            let reply = self.client.request(Request::Events { after, wait_ms })?;
            ensure!(
                reply.instance.id == self.instance,
                "Loomterm Daemon restarted"
            );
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
            let changed_terminals = resync
                || events
                    .iter()
                    .any(|event| matches!(event.kind, EventKind::Created | EventKind::Exited));
            if changed_terminals {
                if let Some(list) = &mut tabs {
                    list.repeat = true;
                } else {
                    tabs = Some(TerminalList::default());
                }
            }
            if self.managed
                && (changed_terminals
                    || events
                        .iter()
                        .any(|event| matches!(event.kind, EventKind::Workspace)))
            {
                topology_due = Some(Instant::now());
            }
            if resync {
                desktop_pending = true;
                for view in views.values_mut() {
                    view.dirty = true;
                    view.inspect_at = Some(Instant::now());
                }
            }
            for event in events {
                if matches!(event.kind, EventKind::Desktop) {
                    desktop_pending = true;
                }
                if self.managed && matches!(event.kind, EventKind::Handoff) {
                    topology_due = Some(Instant::now());
                    if let Some(id) = &event.terminal {
                        let _ = self
                            .connection
                            .send(None, Command::HandoffDefaults(id.clone()));
                    }
                    self.updates.publish(Update::Handoff);
                }
                if self.managed
                    && matches!(event.kind, EventKind::Metadata)
                    && let Some(id) = event.terminal
                {
                    metadata
                        .entry(id)
                        .or_insert_with(|| Instant::now() + Duration::from_millis(250));
                    continue;
                }
                let Some(view) = event.terminal.as_deref().and_then(|id| views.get_mut(id)) else {
                    continue;
                };
                match event.kind {
                    EventKind::Exited if !view.completed => {
                        view.finished =
                            Some(event.state.unwrap_or(TerminalState::Exited { code: None }));
                    }
                    EventKind::Surface => view.dirty = true,
                    EventKind::Metadata => {
                        view.inspect_at
                            .get_or_insert_with(|| Instant::now() + Duration::from_millis(250));
                    }
                    _ => (),
                }
            }
        }
        Ok(())
    }

    fn scoped(&self, terminal: &str, generation: u64, focus_generation: u64) -> Publisher {
        let mut updates = self.updates.clone();
        updates.scope = Some(Scope {
            shared: self.state.clone(),
            terminal: terminal.into(),
            generation,
            focus_generation,
        });
        updates
    }
}

struct View {
    generation: u64,
    surface: RemoteSurface,
    dirty: bool,
    retry: Option<Instant>,
    delay: Duration,
    completed: bool,
    inspect_at: Option<Instant>,
    finished: Option<TerminalState>,
}

impl View {
    fn new(generation: u64) -> Self {
        Self {
            generation,
            surface: RemoteSurface::default(),
            dirty: true,
            retry: None,
            delay: Duration::from_millis(100),
            completed: false,
            inspect_at: Some(Instant::now()),
            finished: None,
        }
    }

    fn deadline(&self) -> Option<Instant> {
        (!self.completed)
            .then(|| {
                let surface = (self.finished.is_some() || self.dirty)
                    .then(|| self.retry.unwrap_or_else(Instant::now));
                self.inspect_at.into_iter().chain(surface).min()
            })
            .flatten()
    }

    fn ready(&self, now: Instant) -> bool {
        !self.completed
            && (self.inspect_at.is_some_and(|due| due <= now)
                || self.finished.is_some()
                || (self.dirty && self.retry.is_none_or(|due| due <= now)))
    }

    fn refresh(
        &mut self,
        client: &Client,
        terminal: &str,
        updates: &mut Publisher,
        images: &images::Loader,
        active: impl Fn() -> bool,
        managed: bool,
    ) {
        if self.completed {
            return;
        }
        let now = Instant::now();
        if self.inspect_at.is_some_and(|due| due <= now) {
            self.inspect_at = None;
            let terminal_id = terminal.to_owned();
            let query = if managed {
                Request::TerminalMetadata {
                    terminal: terminal_id,
                }
            } else {
                Request::Inspect {
                    terminal: terminal_id,
                }
            };
            if let Ok(status) = terminal_status(client, query) {
                updates.publish(Update::Title(terminal.into(), status.title.clone()));
                if !matches!(
                    status.state,
                    TerminalState::Running | TerminalState::Stopping
                ) {
                    self.finished = Some(status.state.clone());
                }
                if managed {
                    updates.publish(Update::Terminal(status));
                }
            }
        }
        if self.finished.is_none() && (!self.dirty || self.retry.is_some_and(|due| due > now)) {
            return;
        }
        self.dirty = false;
        let result = self
            .surface
            .refresh_while(client, terminal, &active)
            .and_then(|changed| {
                if changed {
                    let header = self
                        .surface
                        .header()
                        .context("surface revision has no header")?;
                    let cells = self
                        .surface
                        .cells()
                        .context("surface revision has no cells")?;
                    updates.publish(Update::Surface {
                        terminal: terminal.into(),
                        header: header.clone(),
                        cells: cells.to_vec(),
                    });
                    images.load(
                        terminal,
                        self.generation,
                        header.revision,
                        header.images.iter().map(|placement| placement.image),
                        updates.clone(),
                    );
                }
                Ok(())
            });
        if !active() {
            return;
        }
        if let Some(state) = self.finished.take() {
            updates.publish(Update::Finished {
                terminal: terminal.into(),
                state,
                capture_error: result.err().map(|error| format!("{error:#}")),
            });
            self.completed = true;
            self.retry = None;
        } else if let Err(error) = result {
            updates.publish(Update::Notice(format!("{error:#}")));
            self.dirty = true;
            self.retry = Some(Instant::now() + self.delay);
            self.delay = (self.delay * 2).min(Duration::from_secs(2));
        } else {
            self.retry = None;
            self.delay = Duration::from_millis(100);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_focus_keeps_visible_generations_and_hiding_invalidates_them() {
        let mut state = State::default();
        state
            .set(vec!["one".into(), "two".into()], Some("one".into()))
            .unwrap();
        let two = state.visible["two"];
        let press = Command::MousePress(vec![1]);
        assert!(!state.accepts("two", &press, true));
        assert!(state.visible_for_focus_change("one").is_none());
        assert!(state.visible_for_focus_change("hidden").is_none());
        let visible = state.visible_for_focus_change("two").unwrap();
        state.set(visible, Some("two".into())).unwrap();
        assert!(state.accepts("two", &press, true));
        assert_eq!(state.visible["two"], two);
        assert!(state.accepts("one", &Command::FocusReport(false), true));
        assert!(!state.accepts("one", &Command::Input(vec![1]), true));
        state.set(vec!["one".into()], Some("one".into())).unwrap();
        state
            .set(vec!["one".into(), "two".into()], Some("two".into()))
            .unwrap();
        assert_ne!(state.visible["two"], two);
    }
}
