//! One control connection owns the views. A slow frame read never holds
//! the control mutex. Completed and in-flight objects share the same budget.
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, mpsc},
    thread,
    time::{Duration, Instant},
};

use crate::snapshot::{self, Images};
use loom_core::{ErrorCode, LoomError};
use loom_platform::{
    endpoint,
    ipc::{Connection, Endpoint},
    probe,
};
use loom_protocol::{
    Action, Budget, MediaGrant, MediaObject, MediaRequest, Response, Result, receive_object,
    send_media_open, snapshot_required,
};

use crate::{connect, request, unavailable, unknown};

const TOTAL: usize = 96 * 1024 * 1024;
const MAX_VIEWS: usize = 128;
const MAX_HIDDEN: usize = 4;
const HEARTBEAT: Duration = Duration::from_secs(10);

fn disconnected() -> LoomError {
    LoomError::new(ErrorCode::ControlRevoked, "control_disconnected")
}
fn changed() -> LoomError {
    LoomError::new(ErrorCode::InstanceChanged, "provider_identity")
}

#[derive(Clone)]
struct Binding {
    target: String,
    control: bool,
    subscription: String,
    ticket: Option<MediaGrant>,
    revision: Option<u64>,
    images: Images,
}

struct Session {
    conn: Option<Connection>,
    instance: String,
    lease: Option<String>,
    desktop: bool,
    views: HashMap<String, Binding>,
    hidden: VecDeque<Arc<MediaObject>>,
}

impl Session {
    fn rpc(&mut self, action: Action) -> Response {
        let conn = self.conn.as_mut().ok_or_else(disconnected)?;
        let reply = request(conn, action);
        if reply.as_ref().is_err_and(|e| {
            matches!(
                e.code,
                ErrorCode::DeliveryUnknown
                    | ErrorCode::InstanceChanged
                    | ErrorCode::ProtocolMismatch
            ) || (e.code == ErrorCode::ControlRevoked && e.detail == "control_revoked")
        }) {
            self.close();
        }
        reply
    }

    fn close(&mut self) {
        self.conn.take();
        self.hidden.clear();
        self.lease = None;
        for view in self.views.values_mut() {
            view.ticket = None;
            view.revision = None;
            view.images.clear();
        }
    }

    fn grant(&mut self, action: Action, view_id: &str) -> Result<MediaGrant> {
        let mut value = self.rpc(action)?;
        if let Some(fields) = value.as_object_mut() {
            fields.remove("request_id");
        }
        let grant: MediaGrant = serde_json::from_value(value)
            .map_err(|_| LoomError::new(ErrorCode::ProtocolMismatch, "invalid_media_grant"))?;
        if grant.instance_id != self.instance {
            return Err(changed());
        }
        if grant.view_id != view_id
            || grant.media_session_ticket.is_empty()
            || grant.gui_lease_id.is_empty()
            || grant.subscription_id.is_empty()
            || self
                .lease
                .as_ref()
                .is_some_and(|id| *id != grant.gui_lease_id)
        {
            return Err(disconnected());
        }
        Ok(grant)
    }

    fn subscribe(&mut self, target: &str, view_id: &str, control: bool) -> Result<()> {
        if !self.views.contains_key(view_id) && self.views.len() >= MAX_VIEWS {
            return Err(LoomError::new(ErrorCode::Busy, "view_limit"));
        }
        let grant = self.grant(
            Action::Subscribe {
                target: target.into(),
                view_id: view_id.into(),
                control,
            },
            view_id,
        )?;
        self.lease = Some(grant.gui_lease_id.clone());
        self.hidden.retain(|old| old.header.view_id != view_id);
        self.views.insert(
            view_id.into(),
            Binding {
                target: target.into(),
                control,
                subscription: grant.subscription_id.clone(),
                ticket: Some(grant),
                revision: None,
                images: Images::new(),
            },
        );
        Ok(())
    }

    fn take_ticket(&mut self, view_id: &str, image: Option<(u64, u64)>) -> Result<MediaRequest> {
        let view = self.views.get_mut(view_id).ok_or_else(snapshot_required)?;
        if image.is_some_and(|(revision, id)| {
            Some(revision) != view.revision || !view.images.contains_key(&id)
        }) {
            return Err(snapshot_required());
        }
        let grant = if let Some(grant) = view.ticket.take() {
            grant
        } else {
            let subscription = view.subscription.clone();
            let grant = self.grant(
                Action::RenewMedia {
                    view_id: view_id.into(),
                },
                view_id,
            )?;
            if grant.subscription_id != subscription {
                return Err(snapshot_required());
            }
            grant
        };
        Ok(MediaRequest {
            grant,
            image_id: image.map(|(_, id)| id),
            base_rev: image.map(|(rev, _)| rev),
        })
    }

    fn accept(&mut self, object: &MediaObject, lease: &str, images: Option<Images>) -> Result<()> {
        if self.conn.is_none() || self.lease.as_deref() != Some(lease) {
            return Err(disconnected());
        }
        let header = &object.header;
        let view = self
            .views
            .get_mut(&header.view_id)
            .ok_or_else(snapshot_required)?;
        if header.subscription_id != view.subscription
            || header.instance_id != self.instance
            || view.revision.is_some_and(|r| header.revision < r)
        {
            return Err(snapshot_required());
        }
        if let Some(id) = header.image_id {
            if view.revision != Some(header.revision) || view.images.get(&id) != Some(&header.total)
            {
                return Err(snapshot_required());
            }
        } else {
            view.images = images.ok_or_else(snapshot_required)?;
            view.revision = Some(header.revision);
            self.hidden
                .retain(|old| old.header.view_id != header.view_id);
        }
        Ok(())
    }
}

fn lock(session: &Mutex<Session>) -> Result<MutexGuard<'_, Session>> {
    session.lock().map_err(|_| disconnected())
}

pub struct RemoteBackend {
    root: PathBuf,
    address: String,
    session: Arc<Mutex<Session>>,
    budget: Budget,
    stop: mpsc::Sender<()>,
    heartbeat: Option<thread::JoinHandle<()>>,
}

impl RemoteBackend {
    pub(crate) fn validate_view(&self, v: &loom_api::ViewKey) -> Result<()> {
        let s = lock(&self.session)?;
        if s.instance != v.instance_id {
            return Err(changed());
        }
        if s.lease.is_none()
            || s.views
                .get(&v.view_id)
                .is_none_or(|b| b.target != v.terminal_id)
        {
            return Err(disconnected());
        }
        Ok(())
    }

    /// Acquire an authenticated lease even before the first subscription.
    pub fn desktop(root: &Path, launch: bool) -> Result<Self> {
        if launch {
            drop(crate::cold(root, crate::Bootstrap::Desktop)?);
        }
        let backend = Self::connect(root)?;
        backend.acquire_desktop()?;
        Ok(backend)
    }
    fn acquire_desktop(&self) -> Result<()> {
        let mut session = lock(&self.session)?;
        let response = session.rpc(Action::DesktopLease)?;
        let id = response["gui_lease_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(disconnected)?;
        session.lease = Some(id.to_owned());
        session.desktop = true;
        Ok(())
    }
    pub fn instance_id(&self) -> Result<String> {
        Ok(lock(&self.session)?.instance.clone())
    }
    pub fn gui_lease_id(&self) -> Result<String> {
        lock(&self.session)?.lease.clone().ok_or_else(disconnected)
    }

    /// Connect without starting or claiming the host.
    pub fn connect(root: &Path) -> Result<Self> {
        let state = probe(root)?.ok_or_else(unavailable)?;
        if state.interrupted {
            return Err(unknown());
        }
        if !state.active {
            return Err(unavailable());
        }
        let conn = connect(&state)?;
        let session = Arc::new(Mutex::new(Session {
            conn: Some(conn),
            instance: state.running_instance.ok_or_else(unknown)?,
            lease: None,
            desktop: false,
            views: HashMap::new(),
            hidden: VecDeque::new(),
        }));
        let (stop, rx) = mpsc::channel();
        let shared = session.clone();
        let heartbeat = thread::Builder::new()
            .name("loom-control-heartbeat".into())
            .spawn(move || {
                while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(HEARTBEAT) {
                    let Ok(mut state) = lock(&shared) else { break };
                    if state.lease.is_some() {
                        // rpc invalidates the connection on transport failure.
                        // Capacity errors alone do not revoke a healthy lease.
                        let _ = state.rpc(Action::Status);
                    }
                }
            })
            .map_err(|_| unavailable())?;
        Ok(Self {
            root: root.into(),
            address: endpoint(&state.identity),
            session,
            budget: Budget::new(TOTAL),
            stop,
            heartbeat: Some(heartbeat),
        })
    }

    pub fn subscribe(&self, target: &str, view_id: &str, control: bool) -> Result<()> {
        lock(&self.session)?.subscribe(target, view_id, control)
    }

    pub fn unsubscribe(&self, view_id: &str) -> Result<()> {
        let mut s = lock(&self.session)?;
        if !s.views.contains_key(view_id) {
            return Err(snapshot_required());
        }
        s.rpc(Action::Unsubscribe {
            view_id: view_id.into(),
        })?;
        s.hidden.retain(|old| old.header.view_id != view_id);
        s.views.remove(view_id);
        Ok(())
    }

    pub fn request(&self, action: Action) -> Response {
        if lock(&self.session)?.lease.is_none() {
            self.acquire_desktop()?;
        }
        let mut session = lock(&self.session)?;
        if matches!(
            action,
            Action::Subscribe { .. }
                | Action::Unsubscribe { .. }
                | Action::RenewMedia { .. }
                | Action::Handoff { .. }
        ) {
            return Err(disconnected());
        }
        session.rpc(action)
    }

    pub fn disconnect(&self) -> Result<()> {
        lock(&self.session)?.close();
        Ok(())
    }

    /// The desktop reconciles visible targets and control from a fresh layout.
    pub fn reconnect_desktop(&mut self) -> Result<()> {
        {
            let mut session = lock(&self.session)?;
            if !session.desktop {
                return Err(disconnected());
            }
            session.views.clear();
        }
        self.reconnect()
    }

    /// Rebuild subscriptions only. A command with a lost response is never
    /// replayed. Old terminal IDs cannot be rebound across a provider restart.
    pub fn reconnect(&mut self) -> Result<()> {
        let mut session = lock(&self.session)?;
        session.close();
        let state = probe(&self.root)?.ok_or_else(changed)?;
        if state.interrupted {
            return Err(unknown());
        }
        if state.running_instance.as_ref() != Some(&session.instance)
            || endpoint(&state.identity) != self.address
        {
            return Err(changed());
        }
        session.conn = Some(connect(&state)?);
        if session.desktop {
            drop(session);
            self.acquire_desktop()?;
            session = lock(&self.session)?;
        }
        let views = session.views.clone();
        for (id, view) in views {
            if let Err(e) = session.subscribe(&view.target, &id, view.control) {
                session.close();
                return Err(e);
            }
        }
        Ok(())
    }

    fn fetch(&self, view_id: &str, image: Option<(u64, u64)>) -> Result<MediaObject> {
        let endpoint = Endpoint::new(&self.address).map_err(|_| unavailable())?;
        // Each attempt exchanges a single-use ticket. Retry only a read;
        // the live control channel decides whether a fresh ticket is valid.
        for attempt in 0..2 {
            let request = lock(&self.session)?.take_ticket(view_id, image)?;
            let pull = || -> Result<MediaObject> {
                let deadline = Instant::now() + Duration::from_secs(10);
                let mut conn = endpoint.connect(deadline).map_err(|_| unavailable())?;
                conn.set_deadline(deadline);
                send_media_open(&mut conn, &request)?;
                receive_object(&mut conn, &request, &self.budget)
            };
            match pull() {
                Ok(object) => {
                    let images = image
                        .is_none()
                        .then(|| snapshot::validate(object.bytes(), object.header.revision))
                        .transpose()?;
                    lock(&self.session)?.accept(&object, &request.grant.gui_lease_id, images)?;
                    return Ok(object);
                }
                Err(e)
                    if attempt == 0
                        && (matches!(
                            e.code,
                            ErrorCode::DeliveryUnknown
                                | ErrorCode::ProviderUnavailable
                                | ErrorCode::CursorExpired
                        ) || e.detail == "invalid_media_ticket") =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
        Err(snapshot_required())
    }

    pub fn snapshot(&self, view_id: &str) -> Result<Arc<MediaObject>> {
        self.fetch(view_id, None).map(Arc::new)
    }

    pub fn image(&self, view_id: &str, revision: u64, version: u64) -> Result<MediaObject> {
        self.fetch(view_id, Some((revision, version)))
    }

    /// Keep at most four hidden snapshots. Arc retains the original budget
    /// reservation even if the caller also holds the completed object.
    pub fn hide(&self, snapshot: Arc<MediaObject>) -> Result<()> {
        let mut session = lock(&self.session)?;
        let header = &snapshot.header;
        if session.lease.is_none()
            || header.instance_id != session.instance
            || header.image_id.is_some()
            || !session.views.get(&header.view_id).is_some_and(|v| {
                v.subscription == header.subscription_id && v.revision == Some(header.revision)
            })
        {
            return Err(snapshot_required());
        }
        session
            .hidden
            .retain(|old| old.header.view_id != header.view_id);
        if session.hidden.len() == MAX_HIDDEN {
            session.hidden.pop_front();
        }
        session.hidden.push_back(snapshot);
        Ok(())
    }

    pub fn take_hidden(&self, view_id: &str) -> Result<Option<Arc<MediaObject>>> {
        let mut session = lock(&self.session)?;
        let index = session
            .hidden
            .iter()
            .position(|old| old.header.view_id == view_id);
        Ok(index.and_then(|i| session.hidden.remove(i)))
    }

    pub fn media_bytes(&self) -> usize {
        self.budget.used()
    }
}

impl Drop for RemoteBackend {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(t) = self.heartbeat.take() {
            let _ = t.join();
        }
    }
}
