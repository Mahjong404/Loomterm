//! Provider-owned receipts scoped to the verified principal and instance.
use loom_core::{ErrorCode, LoomError, Principal};
use loom_protocol::{Action, Request, Response, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const WINDOW: Duration = Duration::from_secs(60);
const LIMIT: usize = 256;

struct Entry {
    digest: [u8; 32],
    receipt: Response,
    terminal: Option<String>,
    completed: Option<Instant>,
}

#[derive(Default)]
pub struct Ledger {
    entries: BTreeMap<(Principal, String), Entry>,
    latest_clock: Duration,
}

fn expired() -> LoomError {
    LoomError::new(ErrorCode::DeliveryUnknown, "request_expired_or_unknown")
}

pub(crate) fn digest(request: &Request) -> Result<[u8; 32]> {
    // A foreground CLI launch reads a fresh layout revision on each connection.
    // The first submission checks it before launch. On replay only the launch
    // arguments identify the work, since the launch itself advanced the revision.
    let bytes = match &request.action {
        Action::New {
            argv,
            cwd,
            background,
            ..
        } => serde_json::to_vec(&("new", argv, cwd, background)),
        other => serde_json::to_vec(other),
    }
    .map_err(|_| LoomError::new(ErrorCode::Conflict, "invalid_payload"))?;
    Ok(Sha256::digest(bytes).into())
}

fn timestamp(id: &str) -> Result<Duration> {
    let invalid = || LoomError::new(ErrorCode::Conflict, "invalid_request_id");
    let uuid = Uuid::parse_str(id).map_err(|_| invalid())?;
    if uuid.get_version_num() != 7 || uuid.to_string() != id {
        return Err(invalid());
    }
    let (secs, nanos) = uuid.get_timestamp().ok_or_else(invalid)?.to_unix();
    Ok(Duration::new(secs, nanos))
}

impl Ledger {
    pub fn lookup(&self, principal: &Principal, id: &str) -> Response {
        self.entries
            .get(&(principal.clone(), id.into()))
            .ok_or_else(expired)?
            .receipt
            .clone()
    }

    pub fn prepare(&mut self, principal: &Principal, r: &Request) -> Result<Option<Response>> {
        let id = &r.request_id;
        let created = timestamp(id)?;
        if let Some(entry) = self.entries.get(&(principal.clone(), id.clone())) {
            if entry.digest != digest(r)? {
                return Err(LoomError::new(ErrorCode::Conflict, "request_reused"));
            }
            return Ok(Some(entry.receipt.clone()));
        }
        if !r.action.mutates() {
            return Ok(None);
        }
        let clock = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| expired())?;
        self.latest_clock = self.latest_clock.max(clock);
        if created > clock + Duration::from_secs(1)
            || self.latest_clock.saturating_sub(created) >= WINDOW
        {
            return Err(expired());
        }
        // Never evict a live operation or admit a new ID at the expense of
        // replay protection. Keep stop available even under saturation.
        // Agent traffic cannot consume the reserve for revocation or
        // an Owner taking back the keyboard. Retain their receipts too.
        let limit = if *principal == Principal::Owner
            && matches!(
                r.action,
                Action::AccessRevoke { .. }
                    | Action::AccessHandback { .. }
                    | Action::AccessDeny { .. }
                    | Action::Attach { .. }
                    | Action::Detach { .. }
                    | Action::ApprovalSimulator { .. }
            ) {
            LIMIT + 128
        } else {
            LIMIT
        };
        if self.entries.len() >= limit
            && !matches!(
                r.action,
                Action::StopIfIdle
                    | Action::StopWait
                    | Action::StopTerminate
                    | Action::StopCancel
                    | Action::StopForce
                    | Action::StopRetry
            )
        {
            return Err(LoomError::new(ErrorCode::Busy, "receipt_capacity"));
        }
        Ok(None)
    }

    pub fn record(&mut self, principal: &Principal, r: Request, receipt: &Response) -> Result<()> {
        if !r.action.mutates()
            || matches!(
                r.action,
                Action::StopIfIdle
                    | Action::StopWait
                    | Action::StopTerminate
                    | Action::StopCancel
                    | Action::StopForce
                    | Action::StopRetry
            )
        {
            return Ok(());
        }
        let terminal = if matches!(
            r.action,
            Action::New { .. } | Action::PaneSplit { .. } | Action::Handoff { .. }
        ) {
            receipt
                .as_ref()
                .ok()
                .and_then(|v| v["terminal_id"].as_str())
                .map(str::to_owned)
        } else {
            None
        };
        let entry = Entry {
            digest: digest(&r)?,
            receipt: receipt.clone(),
            completed: terminal.is_none().then(Instant::now),
            terminal,
        };
        self.entries
            .insert((principal.clone(), r.request_id), entry);
        Ok(())
    }

    pub fn finish(&mut self, id: &str) {
        for entry in self.entries.values_mut() {
            if entry.terminal.as_deref() == Some(id) {
                entry.completed = Some(Instant::now())
            }
        }
    }

    pub fn expire(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        if let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) {
            self.latest_clock = self.latest_clock.max(now);
        }
        self.entries.retain(|(_, id), entry| {
            entry.completed.is_none_or(|end| end.elapsed() < WINDOW)
                || timestamp(id).is_ok_and(|start| self.latest_clock.saturating_sub(start) < WINDOW)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_active_request_outlives_the_replay_window() {
        let req = Request {
            request_id: "01890a5d-ac96-774b-bcce-b302099a8057".into(),
            action: Action::New {
                expected_layout_rev: 0,
                argv: vec![],
                cwd: ".".into(),
                background: true,
            },
        };
        let mut ledger = Ledger::default();
        let receipt = Ok(serde_json::json!({"terminal_id":"t"}));
        let owner = Principal::Owner;
        ledger.record(&owner, req.clone(), &receipt).unwrap();
        ledger.expire();
        assert_eq!(ledger.prepare(&owner, &req).unwrap(), Some(receipt));
        ledger.finish("t");
        ledger
            .entries
            .get_mut(&(owner.clone(), req.request_id.clone()))
            .unwrap()
            .completed = Some(Instant::now() - WINDOW);
        ledger.expire();
        assert_eq!(
            ledger.prepare(&owner, &req).unwrap_err().code,
            ErrorCode::DeliveryUnknown
        );
        assert_eq!(
            ledger.lookup(&owner, &req.request_id).unwrap_err().code,
            ErrorCode::DeliveryUnknown
        );
    }
}
