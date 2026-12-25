use crate::Result;
use loom_core::{ErrorCode, LoomError};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

pub const MAX_OBJECT: usize = 64 * 1024 * 1024;
const TICKET_TTL: Duration = Duration::from_secs(15);
const MAX_TICKETS: usize = 256;

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaGrant {
    pub instance_id: String,
    pub gui_lease_id: String,
    pub subscription_id: String,
    pub view_id: String,
    pub media_session_ticket: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaRequest {
    pub grant: MediaGrant,
    /// Runtime placement version, not the terminal application's reusable ID.
    pub image_id: Option<u64>,
    /// For images this is the snapshot revision owning the placement.
    pub base_rev: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaHeader {
    pub instance_id: String,
    pub subscription_id: String,
    pub view_id: String,
    pub base_rev: Option<u64>,
    pub revision: u64,
    pub image_id: Option<u64>,
    pub total: usize,
}

pub fn snapshot_required() -> LoomError {
    LoomError::new(ErrorCode::CursorExpired, "snapshot_required")
}

impl MediaHeader {
    /// Validate before reserving storage. A full snapshot may satisfy a
    /// delta request. No delta may replace a different base.
    pub fn verify(&self, request: &MediaRequest) -> Result<()> {
        let binding = &request.grant;
        if self.instance_id != binding.instance_id {
            return Err(LoomError::new(ErrorCode::InstanceChanged, "media_instance"));
        }
        if self.subscription_id != binding.subscription_id
            || self.view_id != binding.view_id
            || self.image_id != request.image_id
            || self.total == 0
            || self.total > MAX_OBJECT
            || match self.image_id {
                Some(_) => {
                    request.base_rev != Some(self.revision) || self.base_rev != request.base_rev
                }
                None => {
                    self.base_rev
                        .is_some_and(|base| Some(base) != request.base_rev || self.revision <= base)
                        || request.base_rev.is_some_and(|base| self.revision < base)
                }
            }
        {
            return Err(snapshot_required());
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Tickets {
    issued: HashMap<String, (MediaGrant, Instant)>,
}

fn invalid_ticket() -> LoomError {
    LoomError::new(ErrorCode::AccessDenied, "invalid_media_ticket")
}

impl Tickets {
    /// One outstanding ticket per view of a live control lease. The owner
    /// must still check the OS peer and lease before accepting or writing.
    pub fn issue(
        &mut self,
        instance_id: &str,
        gui_lease_id: &str,
        subscription_id: &str,
        view_id: &str,
    ) -> Result<MediaGrant> {
        if [instance_id, gui_lease_id, subscription_id, view_id]
            .iter()
            .any(|id| id.is_empty() || id.len() > 256)
        {
            return Err(invalid_ticket());
        }
        let now = Instant::now();
        self.issued.retain(|_, (g, expires)| {
            *expires > now && (g.gui_lease_id != gui_lease_id || g.view_id != view_id)
        });
        if self.issued.len() >= MAX_TICKETS {
            return Err(LoomError::new(ErrorCode::Busy, "media_ticket_limit"));
        }
        let grant = MediaGrant {
            instance_id: instance_id.into(),
            gui_lease_id: gui_lease_id.into(),
            subscription_id: subscription_id.into(),
            view_id: view_id.into(),
            media_session_ticket: Uuid::new_v4().to_string(),
        };
        self.issued.insert(
            grant.media_session_ticket.clone(),
            (grant.clone(), now + TICKET_TTL),
        );
        Ok(grant)
    }

    pub fn redeem(&mut self, grant: &MediaGrant) -> Result<()> {
        let (expected, deadline) = self
            .issued
            .remove(&grant.media_session_ticket)
            .ok_or_else(invalid_ticket)?;
        if deadline <= Instant::now() || expected != *grant {
            return Err(invalid_ticket());
        }
        Ok(())
    }

    pub fn revoke(&mut self, gui_lease_id: &str) {
        self.issued
            .retain(|_, (g, _)| g.gui_lease_id != gui_lease_id);
    }
}

/// All views and all lifecycle stages of one host share a counter. Never
/// wait for a slow client to release memory on the admission thread.
#[derive(Clone, Debug)]
pub struct Budget {
    limit: usize,
    used: Arc<AtomicUsize>,
}

#[derive(Debug)]
#[must_use]
pub struct Reservation {
    used: Arc<AtomicUsize>,
    bytes: usize,
}

impl Budget {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            used: Arc::default(),
        }
    }
    pub fn used(&self) -> usize {
        self.used.load(Ordering::Relaxed)
    }
    pub fn reserve(&self, bytes: usize) -> Result<Reservation> {
        self.used
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes).filter(|n| *n <= self.limit)
            })
            .map_err(|_| LoomError::new(ErrorCode::Busy, "media_budget"))?;
        Ok(Reservation {
            used: self.used.clone(),
            bytes,
        })
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

#[derive(Debug)]
pub struct MediaObject {
    pub header: MediaHeader,
    pub(crate) data: Vec<u8>,
    pub(crate) _charge: Reservation,
}

impl MediaObject {
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }
}
