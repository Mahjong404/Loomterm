use super::*;
use loom_core::Policy;
pub struct PolicyAuthSnapshot {
    pub policy: Policy,
    pub policy_rev: u64,
    pub auth_epoch: u64,
}
impl From<&loom_platform::SafeStore> for PolicyAuthSnapshot {
    fn from(store: &loom_platform::SafeStore) -> Self {
        Self {
            policy: store.policy().clone(),
            policy_rev: store.policy_rev(),
            auth_epoch: store.auth_epoch(),
        }
    }
}
impl State {
    pub(super) fn cli_enabled(&self) -> bool {
        self.store.policy().access.cli_workspace_api && self.store.policy_error().is_none()
    }
    pub fn refresh(&mut self) {
        self.last_refresh = Instant::now();
        let had_error = self.store.policy_error().is_some();
        let changed = match self.store.reload_policy() {
            Ok(changed) => changed,
            Err(error) if error.code == ErrorCode::StorageFault => {
                self.storage_error.get_or_insert(error);
                return;
            }
            Err(_) => false,
        };
        if changed || had_error != self.store.policy_error().is_some() {
            self.policy_changed();
        }
    }
    pub(super) fn policy_changed(&mut self) {
        self.journal.publish("policy", "", None);
        // Invalidate pending CLI checks before re-enabling can make an
        // old grant usable again. Direct desktop views remain independent.
        if !self.cli_enabled() {
            self.disable_cli();
            self.views.revoke_cli();
        }
        self.publish_policy();
        self.prune_views();
        self.wake_watchers();
    }
}
