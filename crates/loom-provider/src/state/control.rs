use super::*;
use crate::Lease;
impl State {
    pub fn remote(
        &mut self,
        principal: Principal,
        mut req: Request,
        reply: crate::transport::Reply,
    ) {
        if matches!(req.action, Action::Watch { .. }) {
            if let Action::Watch {
                target: Some(target),
                ..
            } = &mut req.action
                && let Ok(fixed) = self.resolve(&principal, target)
            {
                *target = fixed;
            }
            let desktop =
                principal == Principal::Owner && reply.conn.peer().is_some_and(Peer::is_desktop);
            let initial = self.dispatch(principal.clone(), req.clone(), desktop);
            self.park_watch(principal, req.action, reply, initial, desktop);
        } else if self.is_input(&req.action) {
            self.remote_input(principal, req, reply);
        } else {
            let result = self.control(reply.conn.peer(), &reply.lease, req);
            reply.finish(result);
        }
    }
    pub fn control(&mut self, peer: Option<&Peer>, lease: &Lease, req: Request) -> Response {
        self.refresh();
        let principal = self.principal(peer);
        #[cfg(windows)]
        if let Action::Handoff { payload, title } = &req.action {
            self.admit(&req.action)?;
            if self.live.len() >= 128 {
                return Err(LoomError::new(ErrorCode::Busy, "handoff_unavailable"));
            }
            let peer =
                peer.ok_or_else(|| LoomError::new(ErrorCode::AccessDenied, "handoff_peer"))?;
            let origin = loom_platform::ipc::Origin::new()
                .map_err(|_| LoomError::new(ErrorCode::AccessDenied, "handoff_origin"))?;
            let id = self.ids.next(&self.hello.instance_id);
            let mut next = self.workspace().clone();
            next.add_tab(Tab::terminal(id.clone(), format!("pane_{id}"), id.clone()))
                .map_err(|code| LoomError::new(code, "layout_rejected"))?;
            let pty = crate::handoff::adopt(peer, payload, title)?;
            self.live.insert(id.clone(), Terminal { pty, origin });
            self.ids.commit();
            self.journal.publish("created", &id, None);
            // Adoption cannot be replayed. Keep the live terminal visible
            // if persistence fails, just as for ordinary terminal creation.
            let storage_err = self.persist(next).err();
            return Ok(
                json!({"terminal_id":id,"instance_id":self.hello.instance_id,
                "provider_mode":self.mode,"desktop_pid":self.views.desktop_pid(),
                "layout_saved":storage_err.is_none(),"storage_err":storage_err}),
            );
        }
        if !lease.live() {
            return Err(LoomError::new(ErrorCode::ControlRevoked, "control_revoked"));
        }
        let desktop = principal == Principal::Owner && peer.is_some_and(Peer::is_desktop);
        if matches!(req.action, Action::DesktopLease) {
            if !desktop {
                return Err(access::denied("desktop_required"));
            }
            self.prune_views();
            self.views.register_desktop(lease)?;
            return Ok(
                json!({"gui_lease_id":lease.id,"instance_id":self.hello.instance_id,"desktop":desktop}),
            );
        }
        let gui = desktop && self.views.is_desktop(lease);
        if Self::is_view(&req.action) {
            if principal != Principal::Owner
                || (!gui
                    && (!self.cli_enabled() || matches!(req.action, Action::FocusReport { .. })))
            {
                lease.revoke();
                return Err(LoomError::new(
                    ErrorCode::AccessDenied,
                    "workspace_disabled",
                ));
            }
            return self.view_request(lease, peer.map(Peer::identity), &req.action);
        }
        self.dispatch(principal, req, gui)
    }
    pub(super) fn is_view(action: &Action) -> bool {
        use Action::*;
        matches!(
            action,
            Subscribe { .. }
                | AttachView { .. }
                | AttachSnapshot { .. }
                | FocusReport { .. }
                | Unsubscribe { .. }
                | RenewMedia { .. }
                | Resize { .. }
                | Key { .. }
                | Mouse { .. }
                | Paste { .. }
                | Scroll { .. }
                | ScrollAbsolute { .. }
                | Search { .. }
        )
    }
}
