use super::*;
use crate::transport::Lease;
use loom_protocol::{
    Budget, MediaHeader, MediaRequest, Reservation, Result, Tickets, snapshot_required,
};
use loomterm_runtime::term::views::{Snapshot, Views};
use std::sync::atomic::{AtomicBool, Ordering};

const MIB: usize = 1024 * 1024;
// Include the bounded text projection, temporary serialization (escaped
// controls can expand 6x), and the outstanding writer's frame.
const PROJECTION: usize = 6 * MIB;
struct Subscription {
    lease: Lease,
    peer: Option<ProcessIdentity>,
    epoch: u64,
    target: String,
    view: String,
    control: bool,
    revoked_control: bool,
    desktop: bool,
    current: Arc<AtomicBool>,
}
impl Drop for Subscription {
    fn drop(&mut self) {
        self.current.store(false, Ordering::Release);
    }
}
pub(super) struct Subscriptions {
    desktop: Option<Lease>,
    entries: BTreeMap<String, Subscription>,
    tickets: Tickets,
    budget: Budget,
    writers: Budget,
}
impl Subscriptions {
    #[cfg(windows)]
    pub(super) fn desktop_pid(&self) -> Option<u32> {
        self.desktop
            .as_ref()
            .filter(|lease| lease.live())
            .map(|lease| lease.pid)
    }
    pub(super) fn has_remote(&self) -> bool {
        self.has_live_desktop_lease() || self.entries.values().any(|s| s.peer.is_some())
    }
    pub(super) fn register_desktop(&mut self, lease: &Lease) -> Result<()> {
        if !lease.live() {
            return Err(revoked());
        }
        if self.has_live_desktop_lease() && !self.is_desktop(lease) {
            return Err(LoomError::new(ErrorCode::Busy, "desktop_attached"));
        }
        self.desktop = Some(lease.clone());
        Ok(())
    }
    pub(super) fn has_live_desktop_lease(&self) -> bool {
        self.desktop.as_ref().is_some_and(Lease::live)
    }
    pub(super) fn is_desktop(&self, lease: &Lease) -> bool {
        self.desktop
            .as_ref()
            .is_some_and(|gui| gui.id == lease.id && gui.live())
    }
    pub(super) fn revoke_cli(&self) {
        for sub in self.entries.values() {
            if !self.is_desktop(&sub.lease) {
                sub.lease.revoke();
            }
        }
    }
    pub(super) fn release(&mut self, target: &str) {
        for s in self.entries.values_mut().filter(|s| s.target == target) {
            s.revoked_control |= s.control;
            s.control = false;
        }
    }
}
impl Default for Subscriptions {
    fn default() -> Self {
        Self {
            desktop: None,
            entries: Default::default(),
            tickets: Tickets::default(),
            budget: Budget::new(96 * MIB),
            writers: Budget::new(8),
        }
    }
}
pub(crate) struct Frame {
    pub header: MediaHeader,
    pub payload: Payload,
    pub lease: Lease,
    pub current: Arc<AtomicBool>,
    pub _charge: Reservation,
    _writer: Reservation,
}
pub(crate) enum Payload {
    Grid(Snapshot),
    Pixels(Arc<Vec<u8>>),
}
pub struct LocalFrame<T> {
    data: T,
    _charge: Reservation,
}
impl<T> std::ops::Deref for LocalFrame<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.data
    }
}
fn denied() -> LoomError {
    LoomError::new(ErrorCode::AccessDenied, "view_authority")
}
fn busy() -> LoomError {
    LoomError::new(ErrorCode::Busy, "view_limit")
}
fn revoked() -> LoomError {
    LoomError::new(ErrorCode::ControlRevoked, "lease_lost")
}
fn view_error(e: std::io::Error) -> LoomError {
    use std::io::ErrorKind::*;
    let code = match e.kind() {
        WouldBlock => ErrorCode::Busy,
        TimedOut => ErrorCode::DeliveryUnknown,
        NotFound => ErrorCode::NotFound,
        _ => ErrorCode::Conflict,
    };
    LoomError::new(code, "view_operation")
}

impl State {
    pub(super) fn prune_views(&mut self) {
        let epoch = self.store.auth_epoch();
        let v = &mut self.views;
        if v.desktop.as_ref().is_some_and(|l| !l.live()) {
            v.desktop = None;
            self.access.desktop_lost();
            self.probes.reset_panel();
        }
        let desktop = v.desktop.as_ref().map(|gui| &gui.id);
        v.entries.retain(|id, sub| {
            if sub.peer.is_some() && Some(&sub.lease.id) != desktop && sub.epoch != epoch {
                sub.lease.revoke();
            }
            let Some(t) = self.live.get(&sub.target) else {
                return false;
            };
            if !sub.lease.live() {
                Views::new(&t.pty).remove(id);
                v.tickets.revoke(&sub.lease.id);
                return false;
            }
            true
        });
    }

    fn binding(&self, lease: &Lease, view: &str) -> Result<(&String, &Subscription)> {
        self.views
            .entries
            .iter()
            .find(|(_, s)| s.lease.id == lease.id && s.view == view && s.lease.live())
            .ok_or_else(revoked)
    }
    fn subscribe(
        &mut self,
        lease: &Lease,
        peer: Option<ProcessIdentity>,
        target: &str,
        view: &str,
        control: bool,
        desktop: bool,
    ) -> Result<()> {
        if view.is_empty() || view.len() > 256 {
            return Err(denied());
        }
        let views = &mut self.views;
        // Waiting permits restoration of a working view, not a growing
        // list of new observers on the same blocking terminal.
        if matches!(self.phase, Phase::Wait(_))
            && views
                .entries
                .values()
                .any(|s| s.lease.id == lease.id && s.target == target && s.view != view)
        {
            return Err(busy());
        }
        if views.entries.len() >= 128 {
            return Err(busy());
        }
        if control
            && views
                .entries
                .values()
                .any(|s| s.control && s.target == target && s.lease.id != lease.id)
        {
            return Err(busy());
        }
        if control {
            self.takeover(target, Some(lease.clone()))?;
        }
        let views = &mut self.views;
        let t = self.live.get(target).ok_or_else(layout::missing)?;
        let id = Uuid::now_v7().to_string();
        Views::new(&t.pty)
            .scroll(&t.pty, &id, 0)
            .map_err(view_error)?;
        self.agents.invalidate(&lease.id, view);
        views.entries.retain(|k, s| {
            if s.lease.id == lease.id && s.view == view {
                if let Some(old) = self.live.get(&s.target) {
                    Views::new(&old.pty).remove(k);
                }
                return false;
            }
            if control && s.target == target {
                s.control = false;
            }
            true
        });
        views.entries.insert(
            id,
            Subscription {
                lease: lease.clone(),
                peer,
                epoch: self.store.auth_epoch(),
                target: target.into(),
                view: view.into(),
                control,
                revoked_control: false,
                desktop,
                current: Arc::new(AtomicBool::new(true)),
            },
        );
        Ok(())
    }
    pub(crate) fn view_request(
        &mut self,
        lease: &Lease,
        peer: Option<ProcessIdentity>,
        action: &Action,
    ) -> Response {
        use Action::*;
        if !lease.live() {
            return Err(revoked());
        }
        self.admit(action)?;
        let view = match action {
            AttachView {
                target,
                view_id,
                mode,
            } => {
                let fixed = self.resolve(&Principal::Owner, target)?;
                let control = match mode.as_str() {
                    "read_only" => false,
                    "request" => {
                        if self.controls.get(&fixed).is_some_and(|c| c.occupied()) {
                            return Err(busy());
                        }
                        true
                    }
                    "takeover" => {
                        self.views.release(&fixed);
                        true
                    }
                    _ => return Err(denied()),
                };
                self.subscribe(lease, peer, &fixed, view_id, control, false)?;
                return Ok(json!({"terminal_id":fixed,"control":control}));
            }
            AttachSnapshot { target, view_id } => {
                let (id, s) = self.binding(lease, view_id)?;
                if &s.target != target {
                    return Err(denied());
                }
                let frame = self.snapshot(id, s)?;
                return Ok(json!({"snapshot":&*frame}));
            }
            Subscribe {
                target,
                view_id,
                control,
            } => {
                self.subscribe(lease, peer, target, view_id, *control, true)?;
                view_id
            }
            FocusReport {
                view_id,
                report,
                presented,
            } => {
                let (_, s) = self.binding(lease, view_id)?;
                if !s.desktop {
                    return Err(denied());
                }
                let target = s.target.clone();
                return self.agent_focus(lease, view_id, &target, report, presented);
            }
            Unsubscribe { view_id } => {
                // A child may finish between Layout and Unsubscribe. Its
                // subscription was already pruned; the GUI lease is still live.
                let Ok((id, s)) = self.binding(lease, view_id) else {
                    return Ok(json!({"released":view_id}));
                };
                let id = id.clone();
                if let Some(t) = self.live.get(&s.target) {
                    Views::new(&t.pty).remove(&id);
                }
                if s.control {
                    let target = s.target.clone();
                    self.release_control(&target, false)?;
                }
                self.agents.invalidate(&lease.id, view_id);
                self.views.entries.remove(&id);
                return Ok(json!({"released":view_id}));
            }
            RenewMedia { view_id } => {
                if !self.binding(lease, view_id)?.1.desktop {
                    return Err(denied());
                }
                view_id
            }
            Resize {
                target, view_id, ..
            }
            | Scroll {
                target, view_id, ..
            }
            | ScrollAbsolute {
                target, view_id, ..
            }
            | Search {
                target, view_id, ..
            }
            | Key {
                target, view_id, ..
            }
            | Mouse {
                target, view_id, ..
            }
            | Paste {
                target, view_id, ..
            } => {
                let (id, s) = self.binding(lease, view_id)?;
                let read_view = matches!(
                    action,
                    Scroll { .. } | ScrollAbsolute { .. } | Search { .. }
                );
                if matches!(action, Mouse { .. }) && s.target == *target && s.revoked_control {
                    return Err(revoked());
                }
                if s.target != *target || (!s.control && !read_view) {
                    return Err(denied());
                }
                let id = id.clone();
                match action {
                    Scroll { offset, .. } => {
                        let pty = &self.live.get(target).ok_or_else(layout::missing)?.pty;
                        Views::new(pty)
                            .scroll(pty, &id, *offset)
                            .map_err(view_error)?;
                        return Ok(json!({"accepted":true}));
                    }
                    ScrollAbsolute { offset, .. } => {
                        let pty = &self.live.get(target).ok_or_else(layout::missing)?.pty;
                        Views::new(pty)
                            .scroll_absolute(pty, &id, *offset)
                            .map_err(view_error)?;
                        return Ok(json!({"accepted":true}));
                    }
                    Search {
                        query,
                        case_sensitive,
                        index,
                        ..
                    } => {
                        let pty = &self.live.get(target).ok_or_else(layout::missing)?.pty;
                        let result = Views::new(pty)
                            .search(pty, &id, query, *case_sensitive, *index)
                            .map_err(view_error)?;
                        return Ok(serde_json::to_value(result).unwrap_or_else(|_| json!({})));
                    }
                    _ => {}
                }
                let check = self.check_input(
                    target,
                    &Principal::Owner,
                    None,
                    matches!(action, Resize { .. }),
                )?;
                let pty = &mut self.live.get_mut(target).ok_or_else(layout::missing)?.pty;
                let views = Views::new(pty);
                let pending = match action {
                    Resize { columns, rows, .. } => {
                        views
                            .resize_with_check(pty, &id, *columns, *rows, check)
                            .map_err(view_error)?;
                        return Ok(json!({"accepted":true}));
                    }
                    Key { key, modifiers, .. } => {
                        views.submit_key(pty, &id, key, *modifiers, check)
                    }
                    Mouse { event, .. } => match views
                        .submit_mouse(pty, &id, *event, check)
                        .map_err(view_error)?
                    {
                        Some(input) => Ok(input),
                        None => return Ok(json!({"accepted":false})),
                    },
                    Paste { text, revision, .. } => {
                        views.submit_paste(pty, &id, text, *revision, check)
                    }
                    _ => unreachable!(),
                }
                .map_err(view_error)?;
                return input::settle(pending, json!({"accepted":true}));
            }
            _ => return Err(denied()),
        };
        let id = self.binding(lease, view)?.0.clone();
        if peer.is_none() {
            return Ok(json!({"subscription_id":id,"gui_lease_id":lease.id}));
        }
        Ok(json!(self.views.tickets.issue(
            &self.hello.instance_id,
            &lease.id,
            &id,
            view
        )?))
    }
    fn snapshot(&self, id: &str, s: &Subscription) -> Result<LocalFrame<Snapshot>> {
        let charge = self.views.budget.reserve(PROJECTION)?;
        let t = self.live.get(&s.target).ok_or_else(layout::missing)?;
        let data = Views::new(&t.pty)
            .snapshot(&t.pty, id)
            .map_err(view_error)?;
        Ok(LocalFrame {
            data,
            _charge: charge,
        })
    }
    fn pixels(
        &self,
        id: &str,
        s: &Subscription,
        revision: u64,
        version: u64,
    ) -> Result<LocalFrame<Arc<Vec<u8>>>> {
        let t = self.live.get(&s.target).ok_or_else(layout::missing)?;
        let data = Views::new(&t.pty)
            .image(&t.pty, id, revision, version)
            .map_err(|_| snapshot_required())?;
        Ok(LocalFrame {
            _charge: self.views.budget.reserve(data.len())?,
            data,
        })
    }
    pub(crate) fn media(&mut self, peer: &Peer, req: MediaRequest) -> Result<Frame> {
        self.refresh();
        let g = req.grant;
        if self.principal(Some(peer)) != Principal::Owner {
            return Err(denied());
        }
        self.views.tickets.redeem(&g)?;
        // Reserve control capacity even when many small images are unread.
        let writer = self.views.writers.reserve(1)?;
        let id = &g.subscription_id;
        let s = self.views.entries.get(id).ok_or_else(revoked)?;
        if !s.lease.live()
            || s.peer != Some(peer.identity())
            || s.lease.id != g.gui_lease_id
            || s.view != g.view_id
        {
            return Err(revoked());
        }
        let (revision, payload, charge) = match req.image_id {
            Some(version) => {
                let revision = req.base_rev.ok_or_else(snapshot_required)?;
                let p = self.pixels(id, s, revision, version)?;
                (revision, Payload::Pixels(p.data), p._charge)
            }
            None => {
                let p = self.snapshot(id, s)?;
                if req.base_rev.is_some_and(|b| b > p.revision) {
                    return Err(snapshot_required());
                }
                (p.revision, Payload::Grid(p.data), p._charge)
            }
        };
        let lease = s.lease.clone();
        let s = self.views.entries.get_mut(id).unwrap();
        // Pull only the latest projection. Supersede a slow transfer
        // at its next chunk boundary, with no per-client frame queue.
        s.current.store(false, Ordering::Release);
        s.current = Arc::new(AtomicBool::new(true));
        Ok(Frame {
            _writer: writer,
            header: MediaHeader {
                instance_id: g.instance_id,
                view_id: g.view_id,
                subscription_id: g.subscription_id,
                base_rev: req.image_id.and(req.base_rev),
                revision,
                image_id: req.image_id,
                total: 0,
            },
            lease,
            current: s.current.clone(),
            payload,
            _charge: charge,
        })
    }
}

pub struct LocalImage(LocalFrame<Arc<Vec<u8>>>);
impl std::ops::Deref for LocalImage {
    type Target = [u8];
    fn deref(&self) -> &Self::Target {
        self.0.data.as_slice()
    }
}
mod local;
impl State {
    pub fn revoke_all(&mut self) {
        if let Some(gui) = self.views.desktop.take() {
            gui.revoke();
        }
        for s in self.views.entries.values() {
            s.lease.revoke()
        }
        self.views.entries.clear();
        self.journal = watch::Journal::default();
        self.inputs.clear();
    }
}
