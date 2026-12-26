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
            let initial = self.handle(principal.clone(), req.clone());
            self.park_watch(principal, req.action, reply, initial);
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
        if let Action::Handoff { payload, .. } = &req.action {
            self.admit(&req.action)?;
            if self.mode != ProviderMode::Service || self.live.len() >= 128 {
                return Err(LoomError::new(ErrorCode::Busy, "handoff_unavailable"));
            }
            let peer =
                peer.ok_or_else(|| LoomError::new(ErrorCode::AccessDenied, "handoff_peer"))?;
            let origin = loom_platform::ipc::Origin::new()
                .map_err(|_| LoomError::new(ErrorCode::AccessDenied, "handoff_origin"))?;
            let pty = crate::handoff::adopt(peer, payload)?;
            let id = self.ids.next(&self.hello.instance_id);
            self.live.insert(id.clone(), Terminal { pty, origin });
            self.ids.commit();
            return Ok(json!({"terminal_id":id,"instance_id":self.hello.instance_id}));
        }
        if !lease.live() {
            return Err(LoomError::new(ErrorCode::ControlRevoked, "control_revoked"));
        }
        if Self::is_view(&req.action) {
            if principal != Principal::Owner
                || !principal.allows(Access::Workspace, self.store.policy())
            {
                lease.revoke();
                return Err(LoomError::new(
                    ErrorCode::AccessDenied,
                    "workspace_disabled",
                ));
            }
            return self.view_request(lease, peer.map(Peer::identity), &req.action);
        }
        self.handle(principal, req)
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
                | Paste { .. }
                | Scroll { .. }
        )
    }
}
