//! Long polls retain only a cursor and connection. Replies are always sent
//! by transport workers, after revalidating the target or command grant.
use super::*;
use crate::transport::Reply;
use loom_protocol::Result;

use std::sync::atomic::{AtomicBool, Ordering};
#[derive(Default)]
struct Dirty(AtomicBool);
impl std::task::Wake for Dirty {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref()
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.store(true, Ordering::Release);
    }
}

const HISTORY: usize = 512;
const PAGE: usize = 64;
const WAITERS: usize = 12;

struct Event {
    seq: u64,
    target: String,
    kind: &'static str,
    command: Option<String>,
}

struct Waiter {
    desktop: bool,
    principal: Principal,
    target: Option<String>,
    cursor: u64,
    auth_epoch: u64,
    deadline: Instant,
    reply: Reply,
}

#[derive(Default)]
pub(super) struct Journal {
    activity: BTreeMap<String, Arc<Dirty>>,
    events: VecDeque<Event>,
    seq: u64,
    waiters: Vec<Waiter>,
}

impl Journal {
    pub(super) fn has_waiters(&self) -> bool {
        !self.waiters.is_empty()
    }
    pub fn publish(&mut self, kind: &'static str, target: &str, command: Option<String>) {
        self.seq += 1;
        self.events.push_back(Event {
            seq: self.seq,
            target: target.into(),
            kind,
            command,
        });
        if self.events.len() > HISTORY {
            self.events.pop_front();
        }
    }
}

impl State {
    pub(super) fn poll_commands(&mut self) {
        self.journal
            .activity
            .retain(|id, _| self.live.contains_key(id));
        for (id, t) in &self.live {
            let dirty = self.journal.activity.entry(id.clone()).or_insert_with(|| {
                let flag = Arc::new(Dirty::default());
                t.pty.wake_on_activity(flag.clone().into());
                flag
            });
            if dirty.0.swap(false, Ordering::AcqRel) && self.views.has_live_desktop_lease() {
                self.journal.publish("frame", id, None);
            }
            let progress = t.pty.shell_commands().progress();
            let previous = self.commands.get(id).copied().unwrap_or_default();
            if previous != progress {
                self.commands.insert(id.clone(), progress);
                let completed =
                    progress.1.is_none() && (previous.1.is_some() || previous.0 != progress.0);
                let command = progress.1.or_else(|| completed.then_some(progress.0));
                self.journal.publish(
                    if completed { "completed" } else { "output" },
                    id,
                    command.map(|n| format!("r_{n}")),
                );
            }
        }
    }
    pub(super) fn cursor(&self) -> String {
        format!("{}:{}", self.hello.instance_id, self.journal.seq)
    }

    fn parse_cursor(&self, cursor: Option<&str>) -> Result<u64> {
        let Some(cursor) = cursor else {
            return Ok(self.journal.seq);
        };
        let expired = || LoomError::new(ErrorCode::CursorExpired, "watch_cursor");
        let (instance, seq) = cursor.split_once(':').ok_or_else(expired)?;
        let seq = seq.parse::<u64>().map_err(|_| expired())?;
        if instance != self.hello.instance_id
            || seq > self.journal.seq
            || self.journal.seq - seq > HISTORY as u64
        {
            return Err(expired());
        }
        Ok(seq)
    }

    fn page(
        &self,
        principal: &Principal,
        target: Option<&str>,
        cursor: u64,
        desktop: bool,
    ) -> Response {
        if !desktop && !self.cli_enabled() {
            return Err(access::denied("workspace_disabled"));
        }
        let stream = target
            .filter(|id| id.starts_with("a_"))
            .map(|id| self.stream_scope(principal, id))
            .transpose()?;
        if stream.is_none()
            && *principal != Principal::Owner
            && self.access.grant(principal).is_none()
        {
            return Err(access::denied("watch_revoked"));
        }
        if self.journal.seq.saturating_sub(cursor) > HISTORY as u64 {
            return Err(LoomError::new(ErrorCode::CursorExpired, "watch_cursor"));
        }
        let mut events = Vec::new();
        let mut next = self.journal.seq;
        for e in self.journal.events.iter().filter(|e| e.seq > cursor) {
            if let Some((id, command)) = &stream {
                if e.target != *id || e.command.as_ref() != Some(command) {
                    continue;
                }
            } else if target.is_some_and(|id| e.target != id) {
                continue;
            }
            let mut event = json!({"kind":e.kind,"terminal_id":e.target,"command_id":e.command,
                "cursor":format!("{}:{}",self.hello.instance_id,e.seq)});
            if let Some((id, command)) = &stream {
                event["output"] = json!(self.command_output(id, command)?);
                next = e.seq;
                events.push(event);
                break;
            }
            events.push(event);
            if events.len() == PAGE {
                next = e.seq;
                break;
            }
        }
        Ok(json!({"cursor":format!("{}:{next}",self.hello.instance_id),"events":events}))
    }

    pub(super) fn watch(
        &mut self,
        principal: &Principal,
        target: Option<&str>,
        cursor: Option<&str>,
        desktop: bool,
    ) -> Response {
        let seq = self.parse_cursor(cursor)?;
        let mut page = self.page(principal, target, seq, desktop)?;
        if cursor.is_none() {
            let event = if let Some(id) = target.filter(|id| id.starts_with("a_")) {
                let (terminal, command) = self.stream_scope(principal, id)?;
                json!({"kind":"snapshot","cursor":self.cursor(),"terminal_id":terminal,
                    "command_id":command,"output":self.command_output(&terminal,&command)?})
            } else {
                if let Some(id) = target
                    && !self.live.contains_key(id)
                    && !self.results.iter().any(|r| r.id == id)
                {
                    return Err(layout::missing());
                }
                json!({"kind":"snapshot","cursor":self.cursor(),"terminal_id":target,
                    "terminals":self.live.keys().filter(|id| target.is_none_or(|t| t==id.as_str())).collect::<Vec<_>>()})
            };
            page["events"] = json!([event]);
        }
        Ok(page)
    }

    pub(crate) fn park_watch(
        &mut self,
        principal: Principal,
        action: Action,
        reply: Reply,
        initial: Response,
        desktop: bool,
    ) {
        if let Action::Watch {
            target, timeout_ms, ..
        } = action
            && timeout_ms > 0
            && initial.as_ref().is_ok_and(|v| v["events"] == json!([]))
        {
            if self.journal.waiters.len() >= WAITERS {
                reply.finish(Err(LoomError::new(ErrorCode::Busy, "watch_capacity")));
                return;
            }
            self.journal.waiters.push(Waiter {
                desktop,
                principal,
                target,
                cursor: self.journal.seq,
                auth_epoch: self.auth_epoch(),
                deadline: Instant::now() + Duration::from_millis(timeout_ms.min(5000)),
                reply,
            });
        } else {
            reply.finish(initial);
        }
    }

    pub(super) fn wake_watchers(&mut self) {
        if self.journal.waiters.is_empty() {
            return;
        }
        let mut waiters = std::mem::take(&mut self.journal.waiters);
        let mut index = 0;
        while index < waiters.len() {
            let w = &waiters[index];
            // Most polls are idle. Command-scoped grants also expire at
            // a boundary or deadline independent of the authorization epoch.
            if w.cursor == self.journal.seq
                && w.auth_epoch == self.auth_epoch()
                && !w.target.as_deref().is_some_and(|v| v.starts_with("a_"))
                && Instant::now() < w.deadline
                && !self.closed()
            {
                index += 1;
                continue;
            }
            let page = self.page(&w.principal, w.target.as_deref(), w.cursor, w.desktop);
            if page
                .as_ref()
                .is_ok_and(|v| v["events"].as_array().is_some_and(Vec::is_empty))
                && Instant::now() < w.deadline
                && !self.closed()
            {
                waiters[index].cursor = self.journal.seq;
                waiters[index].auth_epoch = self.auth_epoch();
                index += 1;
                continue;
            }
            waiters.swap_remove(index).reply.finish(page);
        }
        self.journal.waiters = waiters;
    }

    pub(super) fn list_page(
        &self,
        state: Option<&str>,
        limit: u32,
        cursor: Option<&str>,
    ) -> Response {
        let running = match state {
            Some("running") | None => Some(true),
            Some("exited" | "completed") => Some(false),
            Some("all") => None,
            _ => return Err(LoomError::new(ErrorCode::Conflict, "list_filter")),
        };
        if !(1..=128).contains(&limit) {
            return Err(LoomError::new(ErrorCode::Conflict, "list_limit"));
        }
        let mut ids = self
            .live
            .keys()
            .filter(|_| running != Some(false))
            .chain(
                self.results
                    .iter()
                    .filter(|_| running != Some(true))
                    .map(|r| &r.id),
            )
            .collect::<Vec<_>>();
        ids.sort_unstable();
        let start = if let Some(id) = cursor {
            ids.binary_search(&&id.to_owned())
                .map_err(|_| LoomError::new(ErrorCode::CursorExpired, "list_cursor"))?
                + 1
        } else {
            0
        };
        let end = (start + limit as usize).min(ids.len());
        let next = (end < ids.len()).then(|| ids[end - 1]);
        let metadata = self.metadata_map(ids[start..end].iter().copied());
        Ok(
            json!({"workspace":self.workspace(),"metadata":metadata,"instance_id":self.hello.instance_id,"terminals":&ids[start..end],"next_cursor":next,"cursor":self.cursor()}),
        )
    }
}
