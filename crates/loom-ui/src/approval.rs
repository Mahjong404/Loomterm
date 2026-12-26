use std::time::{Duration, SystemTime};

/// A security-sensitive request surfaced by the desktop approval modal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalRequest {
    pub approval_id: String,
    pub source_terminal: String,
    pub target_terminal: String,
    pub action: String,
    pub scope: String,
    pub issued_at: SystemTime,
    pub expires_after: Duration,
    pub lease_epoch: u64,
}

impl ApprovalRequest {
    pub fn is_expired(&self, now: SystemTime) -> bool {
        now.duration_since(self.issued_at)
            .map(|age| age >= self.expires_after)
            .unwrap_or(false)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalDecision {
    Reject,
    OnceReadOnly,
    OnceCommand,
    TrustSession,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalState {
    Pending,
    Approved(ApprovalDecision),
    Rejected,
    Expired,
    Cancelled,
}

/// In-memory modal state. Provider remains the authority and receives only a
/// single decision for a live lease.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalModal {
    request: ApprovalRequest,
    state: ApprovalState,
}

impl ApprovalModal {
    pub fn new(request: ApprovalRequest) -> Self {
        Self {
            request,
            state: ApprovalState::Pending,
        }
    }

    pub fn request(&self) -> &ApprovalRequest {
        &self.request
    }
    pub fn state(&self) -> ApprovalState {
        self.state
    }
    pub fn is_open(&self) -> bool {
        self.state == ApprovalState::Pending
    }

    pub fn decide(
        &mut self,
        decision: ApprovalDecision,
        now: SystemTime,
        lease_epoch: u64,
    ) -> bool {
        if !self.is_open()
            || lease_epoch != self.request.lease_epoch
            || self.request.is_expired(now)
        {
            if self.is_open() {
                self.state = ApprovalState::Expired;
            }
            return false;
        }
        self.state = ApprovalState::Approved(decision);
        true
    }

    pub fn reject(&mut self, now: SystemTime, lease_epoch: u64) -> bool {
        if !self.is_open()
            || lease_epoch != self.request.lease_epoch
            || self.request.is_expired(now)
        {
            if self.is_open() {
                self.state = ApprovalState::Expired;
            }
            return false;
        }
        self.state = ApprovalState::Rejected;
        true
    }

    pub fn cancel(&mut self) {
        if self.is_open() {
            self.state = ApprovalState::Cancelled;
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlLock {
    Agent,
    Human,
}

/// Explicit takeover state. Closing or detaching a window does not hand the
/// lock back to an agent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TakeoverState {
    lock: ControlLock,
    control_epoch: u64,
}

impl Default for TakeoverState {
    fn default() -> Self {
        Self {
            lock: ControlLock::Agent,
            control_epoch: 0,
        }
    }
}

impl TakeoverState {
    pub fn lock(&self) -> ControlLock {
        self.lock
    }
    pub fn control_epoch(&self) -> u64 {
        self.control_epoch
    }
    pub fn take_over(&mut self) -> u64 {
        self.control_epoch = self.control_epoch.saturating_add(1);
        self.lock = ControlLock::Human;
        self.control_epoch
    }
    pub fn hand_back(&mut self) -> u64 {
        self.control_epoch = self.control_epoch.saturating_add(1);
        self.lock = ControlLock::Agent;
        self.control_epoch
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrustedSession {
    pub terminal_id: String,
    pub lease_epoch: u64,
}

/// Top-level security affordance that is safe to place in the non-hideable
/// 40px control layer.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SecurityEntry {
    trusted: Vec<TrustedSession>,
    pending_approvals: usize,
    draining: bool,
}

impl SecurityEntry {
    pub fn trusted(&self) -> &[TrustedSession] {
        &self.trusted
    }
    pub fn pending_approvals(&self) -> usize {
        self.pending_approvals
    }
    pub fn set_pending_approvals(&mut self, count: usize) {
        self.pending_approvals = count;
    }
    pub fn set_draining(&mut self, draining: bool) {
        self.draining = draining;
    }
    pub fn is_draining(&self) -> bool {
        self.draining
    }
    pub fn trust(&mut self, terminal_id: impl Into<String>, lease_epoch: u64) {
        let terminal_id = terminal_id.into();
        if let Some(item) = self
            .trusted
            .iter_mut()
            .find(|item| item.terminal_id == terminal_id)
        {
            item.lease_epoch = lease_epoch;
        } else {
            self.trusted.push(TrustedSession {
                terminal_id,
                lease_epoch,
            });
        }
    }
    pub fn revoke_all(&mut self) {
        self.trusted.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> ApprovalRequest {
        ApprovalRequest {
            approval_id: "a".into(),
            source_terminal: "source".into(),
            target_terminal: "target".into(),
            action: "read".into(),
            scope: "snapshot".into(),
            issued_at: SystemTime::UNIX_EPOCH,
            expires_after: Duration::from_secs(10),
            lease_epoch: 2,
        }
    }
    #[test]
    fn modal_accepts_only_live_matching_lease() {
        let mut modal = ApprovalModal::new(request());
        assert!(modal.decide(
            ApprovalDecision::OnceReadOnly,
            SystemTime::UNIX_EPOCH + Duration::from_secs(1),
            2
        ));
        assert!(!modal.decide(
            ApprovalDecision::TrustSession,
            SystemTime::UNIX_EPOCH + Duration::from_secs(1),
            2
        ));
    }
    #[test]
    fn expired_and_cancelled_requests_cannot_be_reused() {
        let mut modal = ApprovalModal::new(request());
        assert!(!modal.reject(SystemTime::UNIX_EPOCH + Duration::from_secs(10), 2));
        assert_eq!(modal.state(), ApprovalState::Expired);
        modal.cancel();
        assert_eq!(modal.state(), ApprovalState::Expired);
    }
    #[test]
    fn takeover_requires_explicit_hand_back() {
        let mut state = TakeoverState::default();
        state.take_over();
        assert_eq!(state.lock(), ControlLock::Human);
        state.hand_back();
        assert_eq!(state.lock(), ControlLock::Agent);
    }
    #[test]
    fn trusted_entry_deduplicates_and_revokes() {
        let mut entry = SecurityEntry::default();
        entry.trust("t", 1);
        entry.trust("t", 2);
        assert_eq!(entry.trusted().len(), 1);
        assert_eq!(entry.trusted()[0].lease_epoch, 2);
        entry.revoke_all();
        assert!(entry.trusted().is_empty());
    }
}
