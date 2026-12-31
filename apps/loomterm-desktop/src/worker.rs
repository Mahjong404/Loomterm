use crate::backend::Backend;
use loom_api::{ScrollAnchor, ViewKey, WorkspaceRead};
use loom_core::{ErrorCode, LoomError};
use loom_protocol::{Action, Result};
use loom_ui::{Command, DesktopState, Frame, TerminalInput};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

struct Binding {
    key: ViewKey,
    control: bool,
    epoch: u64,
    size: Option<(u16, u16)>,
}
fn is_retryable_resize_error(code: ErrorCode) -> bool {
    matches!(code, ErrorCode::Busy | ErrorCode::WaitTimeout)
}

fn clear_saved_preference_error(error: &mut Option<String>) -> bool {
    error
        .take_if(|message| message == "StorageFault · desktop_preferences")
        .is_some()
}

fn is_transient_binding_error(code: ErrorCode) -> bool {
    matches!(code, ErrorCode::ControlRevoked | ErrorCode::NotFound)
}

fn lost_control_connection(error: &LoomError) -> bool {
    error.code == ErrorCode::DeliveryUnknown
        || (error.code == ErrorCode::ControlRevoked
            && matches!(
                error.detail.as_str(),
                "control_disconnected" | "control_revoked"
            ))
}

fn is_transient_error_text(msg: &str) -> bool {
    msg.starts_with("ControlRevoked") || msg.starts_with("NotFound")
}

fn queue_resize(
    pending: &mut BTreeMap<String, (u16, u16)>,
    id: String,
    current: Option<(u16, u16)>,
    next: (u16, u16),
) {
    if current == Some(next) {
        pending.remove(&id);
    } else {
        pending.insert(id, next);
    }
}

struct Worker {
    host: Backend,
    root: PathBuf,
    bindings: BTreeMap<String, Binding>,
    visible: Vec<String>,
    dirty: BTreeSet<String>,
    pending_resize: BTreeMap<String, (u16, u16)>,
    state: DesktopState,
    panel: Option<Action>,
    serial: u64,
    binding_epoch: u64,
    scrollback: Option<u32>,
    refresh: bool,
    changed: bool,
    last: Instant,
}
impl Worker {
    fn new(root: &Path) -> Result<Self> {
        let host = Backend::open(root)?;
        let gui_lease_id = host.gui_lease_id()?;
        Ok(Self {
            host,
            root: root.into(),
            bindings: Default::default(),
            visible: vec![],
            dirty: Default::default(),
            pending_resize: Default::default(),
            state: DesktopState {
                gui_lease_id,
                ..Default::default()
            },
            panel: None,
            binding_epoch: 0,
            scrollback: None,
            serial: 0,
            refresh: true,
            changed: true,
            last: Instant::now(),
        })
    }
    fn sync_scrollback(&mut self, lines: u32) {
        let clamped = lines.min(100_000);
        if self.scrollback == Some(clamped) {
            return;
        }
        if self
            .host
            .request(Action::SetScrollback { lines: clamped })
            .is_ok()
        {
            self.scrollback = Some(clamped);
        }
    }
    fn select(&mut self, target: &str) {
        self.serial += 1;
        self.state.selection = Some((self.serial, target.into()));
    }
    fn refresh(&mut self) -> Result<()> {
        let status = self.host.request(Action::Status)?;
        let (workspace, metadata) = self.host.layout()?;
        let policy = self.host.policy()?;
        let (agents, agent_now_ms) = self.host.agents()?;
        let agent_sample = Instant::now();
        let access = self.host.request(Action::AccessStatus)?;
        let groups = self.host.repositories(workspace.layout_rev)?;
        let s = &mut self.state;
        s.policy = policy.policy;
        s.policy_rev = policy.policy_rev;
        s.policy_error = policy.policy_error.map(|e| e.detail);
        s.agents = agents;
        s.agent_now_ms = agent_now_ms;
        s.agent_sample = Some(agent_sample);
        s.groups = groups;
        s.status = status;
        s.metadata = metadata;
        s.access = access;
        s.workspace = workspace;
        // Only fresh authority metadata can revoke a binding after CLI takeover.
        for (id, b) in &mut self.bindings {
            if b.control && s.metadata[id]["desktop_control"] != true {
                b.control = false;
                b.size = None;
                self.pending_resize.remove(id);
                s.frames.remove(id);
                self.dirty.insert(id.clone());
            }
        }
        if s.error.as_deref().is_some_and(is_transient_error_text) {
            s.error = None;
        }
        self.last = Instant::now();
        self.refresh = false;
        self.changed = true;
        self.reconcile();
        Ok(())
    }
    fn reconcile(&mut self) {
        let gone = self
            .bindings
            .keys()
            .filter(|t| self.state.metadata[*t]["running"] != true || !self.visible.contains(t))
            .cloned()
            .collect::<Vec<_>>();
        for t in gone {
            if let Err(e) = self.host.unsubscribe(&self.bindings[&t].key.view_id) {
                self.error(e);
                continue;
            }
            self.state.frames.remove(&t);
            self.state.search.remove(&t);
            self.dirty.remove(&t);
            self.pending_resize.remove(&t);
            self.bindings.remove(&t);
        }
        for id in &self.visible {
            if self.state.metadata[id]["running"] != true || self.bindings.contains_key(id) {
                continue;
            }
            let meta = &self.state.metadata[id];
            let control = meta["control"]["handed_back"] != true
                && (meta["control"]["holder"].is_null() || meta["desktop_control"] == true);
            let subscription = match self.host.subscribe(id, control) {
                Err(e) if control && e.code == ErrorCode::Busy => {
                    self.host.subscribe(id, false).map(|key| (key, false))
                }
                result => result.map(|key| (key, control)),
            };
            let (key, control) = match subscription {
                Ok(pair) => pair,
                Err(e) => {
                    self.state.error_sequence += 1;
                    self.state.error = Some(format!("{:?} · {}", e.code, e.detail));
                    continue;
                }
            };
            self.binding_epoch += 1;
            self.bindings.insert(
                id.clone(),
                Binding {
                    key,
                    epoch: self.binding_epoch,
                    control,
                    size: None,
                },
            );
            self.dirty.insert(id.clone());
        }
        self.changed = true;
    }
    fn paint(&mut self, target: String) -> Result<()> {
        let Some(b) = self.bindings.get(&target) else {
            return Ok(());
        };
        let mut view = self.host.view(&b.key);
        let grid = view.snapshot()?;
        let old = self.state.frames.get(&target);
        let mut pixels = BTreeMap::new();
        for image in &grid.images {
            let v = image.version;
            if pixels.contains_key(&v) {
                continue;
            }
            let data = match old.and_then(|f| f.pixels.get(&v)) {
                Some(data) => data.clone(),
                None => Arc::new(view.image(grid.revision, v)?),
            };
            pixels.insert(v, data);
        }
        self.state.frames.insert(
            target.clone(),
            Arc::new(Frame {
                target,
                binding_epoch: b.epoch,
                grid,
                pixels,
                control: b.control,
            }),
        );
        self.changed = true;
        Ok(())
    }
    fn panel(&mut self, action: Action) {
        let (path, generation) = match &action {
            Action::GitStatus { path, generation }
            | Action::FilesList {
                path, generation, ..
            } => (path.clone(), *generation),
            _ => return,
        };
        self.state.panel = self.host.request(action.clone()).unwrap_or_else(
            |e| json!({"error":e.detail,"generation":generation,"path":path,"pending":false}),
        );
        self.panel = (self.state.panel["pending"] == true).then_some(action);
        self.changed = true;
    }
    fn command(&mut self, cmd: Command) -> Result<()> {
        match cmd {
            Command::Preferences(prefs) => {
                let file = self.root.join("desktop.json");
                let tmp = file.with_extension("json.tmp");
                serde_json::to_vec_pretty(&prefs)
                    .map_err(std::io::Error::other)
                    .and_then(|bytes| std::fs::write(&tmp, bytes))
                    .and_then(|()| std::fs::rename(tmp, file))
                    .map_err(|_| LoomError::new(ErrorCode::StorageFault, "desktop_preferences"))?;
                self.changed |= clear_saved_preference_error(&mut self.state.error);
                self.sync_scrollback(prefs.scrollback);
            }
            Command::Action(query @ (Action::FilesList { .. } | Action::GitStatus { .. })) => {
                self.panel(query)
            }
            Command::Action(action) => {
                if matches!(action, Action::PanelCancel { .. }) {
                    self.panel = None;
                }
                let handback = if let Action::AccessHandback { target } = &action {
                    Some(target.clone())
                } else {
                    None
                };
                let created = self.host.apply_action(action)?;
                self.state.error = None;
                if let Some(receipt) = created {
                    self.select(&receipt.terminal_id);
                    if let Some(e) = receipt.storage_err {
                        self.error(e);
                    }
                }
                if let Some(target) = handback
                    && let Some(b) = self.bindings.get_mut(&target)
                {
                    b.control = false;
                    b.size = None;
                    self.pending_resize.remove(&target);
                    self.state.frames.remove(&target);
                    self.changed = true;
                    self.dirty.insert(target);
                }
                self.refresh = true;
            }
            Command::Visible(ids) => {
                self.visible = ids;
                // Reload any handback before attaching a newly visible tab.
                self.refresh = true;
            }
            Command::Input(id, input) => {
                let Some(b) = self.bindings.get_mut(&id) else {
                    return Ok(());
                };
                if !self.visible.contains(&id)
                    || (!b.control
                        && !matches!(
                            input,
                            TerminalInput::Scroll(_) | TerminalInput::ScrollAbsolute(_)
                        ))
                {
                    return Ok(());
                }
                let mut view = self.host.view(&b.key);
                match input {
                    TerminalInput::Resize { columns, rows } => {
                        queue_resize(
                            &mut self.pending_resize,
                            id.clone(),
                            b.size,
                            (columns, rows),
                        );
                        self.flush_pending_resizes();
                        return Ok(());
                    }
                    TerminalInput::Scroll(d) => view.scroll(if d == 0 {
                        ScrollAnchor::Tail
                    } else {
                        ScrollAnchor::Relative(d)
                    })?,
                    TerminalInput::ScrollAbsolute(offset) => {
                        view.scroll(ScrollAnchor::Absolute(offset))?
                    }
                    TerminalInput::Mouse(event) => return view.mouse(event),
                    TerminalInput::Paste { revision, text } => view.paste(revision, text)?,
                    TerminalInput::Key { key, modifiers } => view.key(key, modifiers)?,
                }
                self.dirty.insert(id);
            }
            Command::Search {
                target,
                query,
                case_sensitive,
                index,
            } => {
                if let Some(b) = self.bindings.get(&target) {
                    if query.is_empty() {
                        self.state.search.remove(&target);
                    } else {
                        match self.host.view(&b.key).search(query, case_sensitive, index) {
                            Ok(result) => {
                                self.state.search.insert(target.clone(), result);
                            }
                            Err(e) => {
                                self.state.search.remove(&target);
                                self.dirty.insert(target);
                                self.changed = true;
                                return Err(e);
                            }
                        }
                    }
                    self.dirty.insert(target);
                    self.changed = true;
                }
            }
            Command::Focus(report, key) => {
                if report.gui_lease_id == self.state.gui_lease_id
                    && let Some(b) = self.bindings.get(&key.terminal_id)
                {
                    self.host.view(&b.key).focus(&report, &key)?;
                }
            }
            Command::TakeControl(id) => {
                if self.visible.contains(&id)
                    && let Some(b) = self.bindings.get_mut(&id)
                    && !b.control
                {
                    b.key = self.host.subscribe(&id, true)?;
                    self.state.error = None;
                    self.binding_epoch += 1;
                    b.epoch = self.binding_epoch;
                    b.size = None;
                    b.control = true;
                    self.refresh = true;
                    self.dirty.insert(id);
                }
            }
            Command::Shutdown | Command::Wake => {}
        }
        Ok(())
    }
    fn flush_pending_resizes(&mut self) {
        let targets = self.pending_resize.keys().cloned().collect::<Vec<_>>();
        for id in targets {
            let Some(&next) = self.pending_resize.get(&id) else {
                continue;
            };
            let Some(b) = self.bindings.get_mut(&id) else {
                self.pending_resize.remove(&id);
                continue;
            };
            if !self.visible.contains(&id) || !b.control {
                self.pending_resize.remove(&id);
                continue;
            }
            if b.size == Some(next) {
                self.pending_resize.remove(&id);
                continue;
            }
            let mut view = self.host.view(&b.key);
            match view.resize(next.0, next.1) {
                Ok(()) => {
                    b.size = Some(next);
                    self.pending_resize.remove(&id);
                    self.dirty.insert(id);
                }
                Err(e) if is_retryable_resize_error(e.code) => {
                    // Keep latest desired size so ConPTY receives it once the prior resize settles.
                }
                Err(e) if is_transient_binding_error(e.code) => {
                    // Closing/revoked panes are cleaned up by refresh/reconcile without a stale banner.
                    self.pending_resize.remove(&id);
                    self.refresh = true;
                }
                Err(e) => {
                    self.pending_resize.remove(&id);
                    self.refresh |= matches!(e.code, ErrorCode::Conflict | ErrorCode::AccessDenied);
                    self.error(e);
                }
            }
        }
    }

    fn event(&mut self, page: Value) {
        for e in page["events"].as_array().into_iter().flatten() {
            let target = e["terminal_id"].as_str().unwrap_or_default();
            match e["kind"].as_str().unwrap_or_default() {
                "snapshot" => {
                    // The first page after cursor expiry replaces missing
                    // invalidations, including pending directory completions.
                    self.refresh = true;
                    self.dirty.extend(self.bindings.keys().cloned());
                    if let Some(action) = self.panel.take() {
                        self.panel(action)
                    }
                }
                "frame" | "output" => {
                    if self.visible.iter().any(|t| t == target) {
                        self.dirty.insert(target.into());
                    }
                }
                "panel" => {
                    if let Some(action) = self.panel.take() {
                        self.panel(action)
                    }
                }
                "created" => {
                    self.select(target);
                    self.refresh = true;
                }
                _ => self.refresh = true,
            }
        }
    }
    fn error(&mut self, e: LoomError) {
        self.state.error_sequence += 1;
        eprintln!("desktop request failed: {:?}", e.code);
        self.state.error = Some(format!("{:?} · {}", e.code, e.detail));
        self.changed = true;
    }
}

type Updates = async_channel::Sender<Arc<DesktopState>>;
impl Worker {
    fn invalidate_control(&mut self) {
        self.bindings.clear();
        self.pending_resize.clear();
        self.dirty.clear();
        self.state.gui_lease_id.clear();
        self.state.frames.clear();
        self.state.search.clear();
    }

    fn recover_control(&mut self, out: &Updates) -> Result<()> {
        self.invalidate_control();
        let _ = out.force_send(Arc::new(self.state.clone()));
        let Backend::Remote(client) = &mut self.host else {
            unreachable!()
        };
        // The server can still be releasing the previous desktop lease.
        let mut delays = [100, 300, 700, 1200].into_iter();
        loop {
            match client.reconnect_desktop() {
                Ok(()) => {
                    self.state.gui_lease_id = client.gui_lease_id()?;
                    self.refresh = true;
                    return Ok(());
                }
                Err(e)
                    if matches!(
                        e.code,
                        ErrorCode::Busy | ErrorCode::WaitTimeout | ErrorCode::ProviderUnavailable
                    ) && let Some(delay) = delays.next() =>
                {
                    std::thread::sleep(Duration::from_millis(delay));
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn drive(
        &mut self,
        rx: &mpsc::Receiver<Command>,
        tx: mpsc::Sender<Command>,
        out: &Updates,
    ) -> Result<()> {
        let remote = matches!(self.host, Backend::Remote(_));
        let mut cursor = None;
        let (pages, watch) = mpsc::sync_channel(1);
        let running = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let live = running.clone();
        let root = self.root.clone();
        let listener = remote.then(|| {
            std::thread::spawn(move || {
                // A bounded long poll never holds the input connection.
                let mut next: Option<String> = None;
                while live.load(std::sync::atomic::Ordering::Acquire) {
                    let result = loom_client::call(
                        &root,
                        Action::Watch {
                            target: None,
                            cursor: next.clone(),
                            timeout_ms: 750,
                        },
                    );
                    let mut done = false;
                    match &result {
                        Ok(page) => {
                            next = page["cursor"].as_str().map(str::to_owned);
                            if page["events"].as_array().is_some_and(Vec::is_empty) {
                                continue;
                            }
                        }
                        Err(e) if e.code == ErrorCode::CursorExpired => {
                            next = None;
                            continue;
                        }
                        // Watch is read-only, and is not the control channel.
                        // Retain the cursor across capacity and transport errors.
                        Err(e)
                            if matches!(
                                e.code,
                                ErrorCode::Busy
                                    | ErrorCode::WaitTimeout
                                    | ErrorCode::ProviderUnavailable
                                    | ErrorCode::StartUnknown
                                    | ErrorCode::DeliveryUnknown
                            ) =>
                        {
                            std::thread::sleep(Duration::from_millis(150));
                            continue;
                        }
                        Err(_) => done = true,
                    }
                    if pages.send(result).is_err() || tx.send(Command::Wake).is_err() || done {
                        break;
                    }
                }
            })
        });
        let result = (|| -> Result<()> {
            let mut pending = None;
            while !out.is_closed() && self.host.step()? {
                for cmd in pending.take().into_iter().chain(rx.try_iter()).take(64) {
                    if matches!(cmd, Command::Shutdown) {
                        return Ok(());
                    }
                    if let Err(e) = self.command(cmd) {
                        self.refresh |= matches!(
                            e.code,
                            ErrorCode::Conflict
                                | ErrorCode::ControlRevoked
                                | ErrorCode::DeliveryUnknown
                                | ErrorCode::AccessDenied
                        );
                        self.error(e);
                    }
                }
                for page in watch.try_iter() {
                    self.event(page?)
                }
                if let Backend::Local(b) = &mut self.host
                    && cursor.as_ref() != Some(&b.watch_cursor())
                {
                    match b.action(Action::Watch {
                        target: None,
                        cursor: cursor.take(),
                        timeout_ms: 0,
                    }) {
                        Ok(page) => {
                            cursor = page["cursor"].as_str().map(str::to_owned);
                            self.event(page);
                        }
                        Err(e) if e.code == ErrorCode::CursorExpired => self.refresh = true,
                        Err(e) => {
                            cursor = Some(b.watch_cursor());
                            self.error(e);
                        }
                    }
                }
                if (self.refresh || self.last.elapsed() >= Duration::from_secs(2))
                    && let Err(e) = self.refresh()
                {
                    if remote && lost_control_connection(&e) {
                        self.recover_control(out)?;
                        // Drain commands against invalidated bindings before
                        // refresh recreates views. Never retry the failed RPC.
                        continue;
                    }
                    if remote
                        && !matches!(
                            e.code,
                            ErrorCode::Busy | ErrorCode::NotFound | ErrorCode::WaitTimeout
                        )
                    {
                        return Err(e);
                    }
                    self.last = Instant::now();
                    self.refresh = false;
                    self.error(e);
                }
                self.flush_pending_resizes();
                for id in std::mem::take(&mut self.dirty) {
                    if let Err(e) = self.paint(id) {
                        if is_transient_binding_error(e.code) {
                            self.refresh = true;
                        } else {
                            self.error(e);
                        }
                    }
                }
                if self.changed && out.force_send(Arc::new(self.state.clone())).is_err() {
                    break;
                }
                self.changed = false;
                if remote {
                    let wait = if self.pending_resize.is_empty() {
                        Duration::from_millis(750)
                    } else {
                        Duration::from_millis(25)
                    };
                    pending = rx.recv_timeout(wait).ok();
                } else if !self.pending_resize.is_empty() {
                    pending = rx.recv_timeout(Duration::from_millis(25)).ok();
                }
            }
            // An external stop may win the race with a Local close prompt.
            if !remote && !out.is_closed() {
                self.state.status = json!({"state":"stopped","provider_mode":"local"});
                let _ = out.force_send(Arc::new(self.state.clone()));
            }
            Ok(())
        })();
        running.store(false, std::sync::atomic::Ordering::Release);
        drop(watch);
        if let Some(handle) = listener {
            let _ = handle.join();
        }
        result
    }
}
pub fn run(
    root: Result<PathBuf>,
    rx: mpsc::Receiver<Command>,
    tx: mpsc::Sender<Command>,
    out: Updates,
) {
    let result = root.and_then(|root| {
        if let Ok(probe) = loom_platform::probe(&root)
            && !probe.as_ref().is_some_and(|p| p.active)
        {
            let state = DesktopState {
                status: json!({"state":if probe.is_some(){"stopped"}else{"uninitialized"}}),
                ..Default::default()
            };
            let _ = out.force_send(Arc::new(state));
        }
        let mut worker = Worker::new(&root)?;
        let initial_scrollback = std::fs::read(root.join("desktop.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<loom_ui::Preferences>(&bytes).ok())
            .map_or(10_000, |prefs| prefs.scrollback);
        worker.sync_scrollback(initial_scrollback);
        if let Err(e) = worker.drive(&rx, tx, &out) {
            worker.invalidate_control();
            worker.state.status = json!({"state":"unavailable"});
            worker.error(e);
            let _ = out.force_send(Arc::new(worker.state));
        }
        Ok(())
    });
    if let Err(e) = result {
        let state = DesktopState {
            status: json!({"state":"unavailable"}),
            error: Some(format!("{:?} · {}", e.code, e.detail)),
            ..Default::default()
        };
        let _ = out.force_send(Arc::new(state));
    }
}

#[cfg(test)]
mod resize_tests {
    use super::*;

    #[test]
    fn successful_save_clears_only_the_preference_error() {
        let mut error = Some("StorageFault · desktop_preferences".to_owned());
        assert!(clear_saved_preference_error(&mut error));
        assert!(error.is_none());
        let mut other = Some("StorageFault · layout".to_owned());
        assert!(!clear_saved_preference_error(&mut other));
        assert!(other.is_some());
    }

    #[test]
    fn only_lost_connections_trigger_desktop_recovery() {
        for (code, detail, expected) in [
            (ErrorCode::DeliveryUnknown, "connection_lost", true),
            (ErrorCode::ControlRevoked, "control_disconnected", true),
            (ErrorCode::ControlRevoked, "control_revoked", true),
            (ErrorCode::ControlRevoked, "lease_lost", false),
            (ErrorCode::AccessDenied, "workspace_disabled", false),
            (ErrorCode::InstanceChanged, "provider_identity", false),
        ] {
            assert_eq!(
                lost_control_connection(&LoomError::new(code, detail)),
                expected
            );
        }
    }

    #[test]
    fn pending_resize_coalesces_to_latest_size_and_clears_matching() {
        let mut pending = BTreeMap::new();
        queue_resize(&mut pending, "t1".into(), Some((80, 24)), (90, 24));
        queue_resize(&mut pending, "t1".into(), Some((80, 24)), (100, 30));
        assert_eq!(pending.get("t1"), Some(&(100, 30)));
        // Returning to current acknowledged size cancels redundant resize.
        queue_resize(&mut pending, "t1".into(), Some((80, 24)), (80, 24));
        assert!(!pending.contains_key("t1"));
        assert!(is_retryable_resize_error(ErrorCode::Busy));
        assert!(is_retryable_resize_error(ErrorCode::WaitTimeout));
        assert!(!is_retryable_resize_error(ErrorCode::NotFound));
    }

    #[test]
    fn transient_binding_error_is_suppressed_while_real_errors_surface() {
        assert!(is_transient_binding_error(ErrorCode::ControlRevoked));
        assert!(is_transient_binding_error(ErrorCode::NotFound));
        assert!(!is_transient_binding_error(ErrorCode::AccessDenied));
        assert!(!is_transient_binding_error(ErrorCode::StorageFault));
        assert!(is_transient_error_text("ControlRevoked · lease_lost"));
        assert!(is_transient_error_text("NotFound · view_not_found"));
        assert!(!is_transient_error_text("StorageFault · disk_full"));
    }
}
