use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use loomterm_runtime::term::{
    clipboard::{BODY, Packet, answer},
    notify::{self, Ask},
    pty::{DesktopEvent, DesktopSink},
};

use crate::{
    platform::WakeHandle,
    protocol::{
        DESKTOP_REPLY_MAX, DESKTOP_REPLY_PART, DesktopRequest, NOTIFICATION_LIMIT,
        NotificationReply,
    },
};

const MAX_QUEUED: usize = 32;
const LIFE: Duration = Duration::from_secs(15);
const COMMIT: Duration = Duration::from_millis(250);

pub(super) fn notification_reply(response: NotificationReply) -> anyhow::Result<Vec<u8>> {
    let valid = |id: &str| {
        id.len() <= 1024
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-+.".contains(&b))
    };
    let text = match response {
        NotificationReply::Activated { id } if valid(&id) => notify::activated(&id),
        NotificationReply::Untracked { id } if valid(&id) => notify::untracked(&id),
        NotificationReply::Alive { id, active }
            if valid(&id)
                && active.len() <= NOTIFICATION_LIMIT
                && active.iter().all(|id| valid(id)) =>
        {
            let ids: Vec<_> = active.iter().map(String::as_str).collect();
            notify::alive(&id, &ids)
        }
        _ => anyhow::bail!("Invalid OSC 99 response"),
    };
    Ok(text.into_bytes())
}

pub(crate) struct Desktop {
    state: Mutex<State>,
    wake: WakeHandle,
}

#[derive(Default)]
struct State {
    focus: Option<String>,
    queued: VecDeque<DesktopRequest>,
    read: Option<Pending>,
    write: Option<Pending>,
    next: u64,
    changed: bool,
}

struct Pending {
    ticket: u64,
    id: String,
    due: Instant,
    bytes: usize,
    complete: bool,
    osc52: bool,
    claimed: bool,
}

impl Desktop {
    pub(crate) fn new(wake: WakeHandle) -> Self {
        Self {
            wake,
            state: Mutex::default(),
        }
    }

    pub(crate) fn sink(self: &Arc<Self>, terminal: String) -> DesktopSink {
        let desktop = Arc::clone(self);
        Arc::new(move |event| desktop.offer(&terminal, event))
    }

    fn offer(&self, terminal: &str, event: DesktopEvent) -> Option<Vec<u8>> {
        let mut state = self.state.lock().unwrap();
        let active = state.focus.as_deref() == Some(terminal);
        let full = state.queued.len() >= MAX_QUEUED;
        let refuse = |kind, status, id: &str| Some(answer(kind, status, &[("id", id)], b""));
        let mut ticket = 0;
        match &event {
            DesktopEvent::Notice {
                ask: Ask::Query(id),
                ..
            } => {
                return Some(notify::answer(id).into_bytes());
            }
            DesktopEvent::Notice {
                ask: Ask::Alive(id),
                ..
            } if state.focus.is_none() || full => {
                return Some(notify::alive(id, &[]).into_bytes());
            }
            DesktopEvent::Notice { .. } => {
                if state.focus.is_none() || full {
                    return None;
                }
            }
            DesktopEvent::Store { text, .. } => {
                if !active || full || state.write.is_some() || text.len() > BODY {
                    return None;
                }
                ticket = state.pending("", false, true);
                state.write.as_mut().unwrap().osc52 = true;
            }
            DesktopEvent::Clipboard(Packet::Read(read)) => {
                if !active {
                    return refuse("read", "EPERM", &read.id);
                }
                if full || state.read.is_some() {
                    return refuse("read", "EBUSY", &read.id);
                }
                ticket = state.pending(&read.id, true, true);
            }
            DesktopEvent::Clipboard(Packet::Write { id, .. }) => {
                if !active {
                    return refuse("write", "EPERM", id);
                }
                if full || state.write.is_some() {
                    return refuse("write", "EBUSY", id);
                }
                ticket = state.pending(id, false, false);
            }
            DesktopEvent::Clipboard(packet) => {
                if !active {
                    return None;
                }
                let write = state.write.as_mut()?;
                if write.complete {
                    return None;
                }
                ticket = write.ticket;
                if full || matches!(packet, Packet::Broken) {
                    let write = state.write.take().unwrap();
                    state.queued.retain(|offer| offer.ticket != write.ticket);
                    let status = if full { "EBUSY" } else { "EINVAL" };
                    return refuse("write", status, &write.id);
                }
                write.complete = matches!(packet, Packet::Data { mime: None, .. });
            }
        }
        state.queued.push_back(DesktopRequest {
            terminal: terminal.into(),
            ticket,
            event,
        });
        state.changed = true;
        drop(state);
        self.wake.wake();
        None
    }

    pub(super) fn take(&self, terminal: &str) -> Option<DesktopRequest> {
        let mut state = self.state.lock().unwrap();
        if state.focus.as_deref() != Some(terminal) {
            return None;
        }
        state.queued.pop_front()
    }

    pub(super) fn take_change(&self) -> bool {
        std::mem::take(&mut self.state.lock().unwrap().changed)
    }

    pub(super) fn focus(&self, next: Option<&str>, mut deny: impl FnMut(&str, Vec<u8>)) {
        let mut state = self.state.lock().unwrap();
        if state.focus.as_deref() == next {
            return;
        }
        let previous = state.focus.take();
        state.focus = next.map(str::to_owned);
        state
            .queued
            .retain(|offer| next.is_some() && matches!(offer.event, DesktopEvent::Notice { .. }));
        state.changed = !state.queued.is_empty();
        let read = state.read.take();
        let write = state.write.take();
        drop(state);
        if let Some(terminal) = previous {
            for (kind, item) in [("read", read), ("write", write)] {
                if let Some(item) = item.filter(|item| !item.osc52) {
                    deny(&terminal, answer(kind, "EPERM", &[("id", &item.id)], b""));
                }
            }
        }
    }

    pub(super) fn finish(&self, terminal: &str) {
        let mut state = self.state.lock().unwrap();
        state.queued.retain(|offer| {
            offer.terminal != terminal
                || matches!(
                    offer.event,
                    DesktopEvent::Notice {
                        ask: Ask::Show(_) | Ask::Close(_),
                        ..
                    }
                )
        });
        if state.focus.as_deref() == Some(terminal) {
            state.read = None;
            state.write = None;
        }
    }

    pub(super) fn expire(
        &self,
        now: Instant,
        mut deny: impl FnMut(&str, Vec<u8>),
    ) -> Option<Instant> {
        let mut state = self.state.lock().unwrap();
        let owner = state.focus.clone();
        let read = state.read.take_if(|item| item.due <= now);
        let write = state.write.take_if(|item| item.due <= now);
        if let Some(terminal) = owner {
            for (kind, item) in [("read", read), ("write", write)] {
                if let Some(item) = item {
                    state.queued.retain(|offer| offer.ticket != item.ticket);
                    drop(state);
                    if !item.osc52 {
                        deny(
                            &terminal,
                            answer(kind, "ETIMEDOUT", &[("id", &item.id)], b""),
                        );
                    }
                    state = self.state.lock().unwrap();
                }
            }
        }
        state
            .read
            .iter()
            .chain(state.write.iter())
            .map(|request| request.due)
            .min()
    }

    pub(super) fn commit(
        &self,
        terminal: &str,
        ticket: u64,
        lease_expires: Instant,
    ) -> anyhow::Result<u32> {
        let mut state = self.state.lock().unwrap();
        anyhow::ensure!(
            state.focus.as_deref() == Some(terminal),
            "desktop request lost focus"
        );
        let now = Instant::now();
        let item = state
            .write
            .as_mut()
            .filter(|item| {
                item.ticket == ticket && item.complete && !item.claimed && item.due > now
            })
            .ok_or_else(|| anyhow::anyhow!("desktop write expired or already committed"))?;
        let life = item
            .due
            .min(lease_expires)
            .saturating_duration_since(now)
            .min(COMMIT);
        let millis = life.as_millis() as u32;
        anyhow::ensure!(millis > 0, "desktop write expired");
        if item.osc52 {
            state.write = None;
        } else {
            item.claimed = true;
        }
        Ok(millis)
    }

    pub(super) fn reply(
        &self,
        terminal: &str,
        ticket: u64,
        bytes: String,
        finished: bool,
        send: impl FnOnce(Vec<u8>) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !bytes.is_empty() && bytes.len() <= DESKTOP_REPLY_PART,
            "invalid desktop reply part"
        );
        let mut state = self.state.lock().unwrap();
        anyhow::ensure!(
            state.focus.as_deref() == Some(terminal),
            "desktop request lost focus"
        );
        let pending = if state
            .read
            .as_ref()
            .is_some_and(|item| item.ticket == ticket)
        {
            &mut state.read
        } else {
            &mut state.write
        };
        let item = pending
            .as_mut()
            .filter(|item| item.ticket == ticket && item.due > Instant::now())
            .ok_or_else(|| anyhow::anyhow!("desktop request expired"))?;
        anyhow::ensure!(
            item.bytes + bytes.len() <= DESKTOP_REPLY_MAX,
            "desktop response exceeds budget"
        );
        anyhow::ensure!(
            item.complete || finished,
            "clipboard upload still in progress"
        );
        let length = bytes.len();
        send(bytes.into_bytes())?;
        item.bytes += length;
        if finished {
            *pending = None;
            state.queued.retain(|offer| offer.ticket != ticket);
        }
        Ok(())
    }
}

impl State {
    fn pending(&mut self, id: &str, read: bool, complete: bool) -> u64 {
        self.next += 1;
        let pending = Some(Pending {
            ticket: self.next,
            id: id.into(),
            due: Instant::now() + LIFE,
            bytes: 0,
            complete,
            osc52: false,
            claimed: false,
        });
        if read {
            self.read = pending;
        } else {
            self.write = pending;
        }
        self.next
    }
}
