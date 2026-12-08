use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use ely_gpui_component::overlays::Dialog;
use gpui::{ClipboardItem, Context, SharedString, SystemNotification, Task, Window};
use loomterm_daemon::protocol::{
    DESKTOP_REPLY_MAX, DESKTOP_REPLY_PART, DesktopRequest, NOTIFICATION_LIMIT, NotificationReply,
};
use loomterm_runtime::term::{
    clipboard::{LIST, Place, Read, answer, answers, bounded_answers},
    notify::{self, Ask},
    pty::DesktopEvent,
};

use super::{Command, RemoteTerminal};
use crate::{
    sessions::plain,
    term::{
        clipboard::{self, Asking, Session, Step},
        reports,
    },
};

#[derive(Default)]
pub(super) struct Desktop {
    clipboard: Session,
    read_ticket: Option<u64>,
    write_ticket: Option<u64>,
    prepared: Option<(u64, Place, Option<String>, ClipboardItem)>,
    grant: Option<(u64, String, Place)>,
    recent: VecDeque<(String, Instant)>,
    notices: VecDeque<Posted>,
    serial: u64,
}

struct Posted {
    terminal: String,
    tag: SharedString,
    id: Option<String>,
    focus: bool,
    report: bool,
    _expiry: Option<Task<()>>,
}

impl Desktop {
    pub(super) fn clear_clipboard(&mut self) {
        self.clipboard = Session::default();
        self.read_ticket = None;
        self.write_ticket = None;
        self.discard_write();
        self.grant = None;
    }

    pub(super) fn discard_write(&mut self) {
        self.prepared = None;
    }

    fn take_write(
        &mut self,
        ticket: u64,
        authorized: bool,
    ) -> Option<(Place, Option<String>, ClipboardItem)> {
        let (_, place, id, item) = self.prepared.take_if(|(pending, ..)| *pending == ticket)?;
        authorized.then_some((place, id, item))
    }
}

impl RemoteTerminal {
    fn can_write_clipboard(&self, window: &Window) -> bool {
        self.visible && window.is_window_active() && self.focus.is_focused(window)
    }

    pub(super) fn desktop_event(
        &mut self,
        request: DesktopRequest,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let DesktopRequest {
            terminal,
            ticket,
            event,
        } = request;
        if let DesktopEvent::Notice { ask, title } = event {
            self.notification(&terminal, ask, &title, cx);
            return;
        }
        if self.active.as_deref() != Some(&terminal) || self.finished.is_some() {
            return;
        }
        match event {
            DesktopEvent::Store { primary, text } => {
                if self.can_write_clipboard(window) && (!primary || clipboard::primary()) {
                    let place = if primary {
                        Place::Primary
                    } else {
                        Place::Clipboard
                    };
                    self.prepare_write(ticket, place, None, ClipboardItem::new_string(text), cx);
                }
            }
            DesktopEvent::Clipboard(packet) => {
                use loomterm_runtime::term::clipboard::Packet;
                match packet {
                    Packet::Write { .. } => self.desktop.write_ticket = Some(ticket),
                    Packet::Read(_) => {}
                    _ if self.desktop.write_ticket != Some(ticket) => return,
                    _ => {}
                }
                match self.desktop.clipboard.heard(packet, clipboard::primary()) {
                    Step::Nothing => {}
                    Step::Answer(bytes) => self.desktop_reply(ticket, bytes, cx),
                    Step::Store(place, id, item) if self.can_write_clipboard(window) => {
                        self.prepare_write(ticket, place, Some(id), item, cx)
                    }
                    Step::Store(..) => {}
                    Step::Read(read) => self.ask_clipboard(ticket, read, cx),
                }
            }
            DesktopEvent::Notice { .. } => unreachable!("notification handled above"),
        }
    }

    fn prepare_write(
        &mut self,
        ticket: u64,
        place: Place,
        id: Option<String>,
        item: ClipboardItem,
        cx: &mut Context<Self>,
    ) {
        self.desktop.prepared = Some((ticket, place, id, item));
        if !self.send(Command::DesktopCommit(ticket), cx) {
            self.desktop.prepared = None;
        }
    }

    pub(super) fn desktop_commit(
        &mut self,
        terminal: &str,
        ticket: u64,
        until: Instant,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.active.as_deref() != Some(terminal) || self.finished.is_some() {
            return;
        }
        let authorized = self.can_write_clipboard(window) && Instant::now() < until;
        let Some((place, id, item)) = self.desktop.take_write(ticket, authorized) else {
            return;
        };
        let status = if clipboard::busy() {
            "EBUSY"
        } else {
            clipboard::store(place, item.clone(), cx);
            if id.is_none() || clipboard::holds(clipboard::load(place, cx).as_ref(), &item) {
                "DONE"
            } else {
                "EIO"
            }
        };
        if let Some(id) = id {
            self.desktop_reply(ticket, answer("write", status, &[("id", &id)], b""), cx);
        }
    }

    fn ask_clipboard(&mut self, ticket: u64, read: Read, cx: &mut Context<Self>) {
        let refuse = |status| answer("read", status, &[("id", &read.id)], b"");
        if read.place == Place::Primary && !clipboard::primary() {
            return self.desktop_reply(ticket, refuse("ENOSYS"), cx);
        }
        if clipboard::busy() {
            return self.desktop_reply(ticket, refuse("EBUSY"), cx);
        }
        let item = clipboard::load(read.place, cx);
        if read.mimes.iter().all(|mime| mime == LIST)
            || self.desktop.clipboard.granted(&read, Instant::now())
        {
            return self.answer_clipboard(ticket, read, item.as_ref(), cx);
        }
        self.desktop.read_ticket = Some(ticket);
        self.desktop.clipboard.asking = Some(Asking { read, item });
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(15))
                .await;
            let _ = view.update(cx, |view, cx| {
                if view.desktop.read_ticket == Some(ticket) {
                    view.desktop.read_ticket = None;
                    view.desktop.clipboard.asking = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn clipboard_prompt(&self, cx: &Context<Self>) -> Option<Dialog> {
        let asking = self.desktop.clipboard.asking.as_ref()?;
        let ticket = self.desktop.read_ticket?;
        let view = cx.entity();
        Some(clipboard::read_prompt(
            asking,
            cx,
            move |allow, always, cx| {
                view.update(cx, |view, cx| {
                    if view.desktop.read_ticket != Some(ticket) {
                        return;
                    }
                    view.desktop.read_ticket = None;
                    let Some(Asking { read, item }) = view.desktop.clipboard.asking.take() else {
                        return;
                    };
                    if allow {
                        if always && let Some(pass) = &read.pass {
                            view.desktop.grant = Some((ticket, pass.word.clone(), read.place));
                        }
                        view.answer_clipboard(ticket, read, item.as_ref(), cx);
                    } else {
                        view.desktop_reply(
                            ticket,
                            answer("read", "EPERM", &[("id", &read.id)], b""),
                            cx,
                        );
                    }
                    cx.notify();
                })
            },
        ))
    }

    fn answer_clipboard(
        &mut self,
        ticket: u64,
        read: Read,
        item: Option<&ClipboardItem>,
        cx: &mut Context<Self>,
    ) {
        let data = clipboard::found(item, &read.mimes);
        let bytes = bounded_answers(&read, &data, "", DESKTOP_REPLY_PART, DESKTOP_REPLY_MAX)
            .unwrap_or_else(|| answer("read", "EFBIG", &[("id", &read.id)], b""));
        self.desktop_reply(ticket, bytes, cx);
    }

    fn desktop_reply(&mut self, ticket: u64, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if let Ok(bytes) = String::from_utf8(bytes) {
            self.send(Command::DesktopReply { ticket, bytes }, cx);
        }
    }

    pub(super) fn desktop_completed(&mut self, terminal: &str, ticket: u64) {
        if self.active.as_deref() == Some(terminal)
            && let Some((_, word, place)) = self
                .desktop
                .grant
                .take_if(|(pending, ..)| *pending == ticket)
        {
            self.desktop.clipboard.always(word, place);
        }
    }

    pub(super) fn clipboard_paste_event(&mut self, cx: &mut Context<Self>) {
        if clipboard::busy() {
            return;
        }
        let Ok(word) = self
            .desktop
            .clipboard
            .once(Place::Clipboard, Instant::now())
        else {
            return;
        };
        let read = Read {
            place: Place::Clipboard,
            mimes: vec![LIST.into()],
            id: String::new(),
            pass: None,
        };
        let item = clipboard::load(Place::Clipboard, cx);
        self.send(
            Command::Input(answers(
                &read,
                &clipboard::found(item.as_ref(), &read.mimes),
                &word,
            )),
            cx,
        );
    }

    pub(super) fn clear_notifications(&mut self, cx: &mut Context<Self>) {
        for notice in self.desktop.notices.drain(..) {
            if notify::CLOSES {
                cx.dismiss_system_notification(&notice.tag).detach();
            }
        }
    }

    fn notification_reply(&self, terminal: &str, response: NotificationReply) {
        let _ = self.connection.send(
            None,
            Command::NotificationReply {
                terminal: terminal.into(),
                response,
            },
        );
    }

    fn notification(&mut self, terminal: &str, ask: Ask, title: &str, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.desktop
            .recent
            .retain(|(_, shown)| now.duration_since(*shown) < Duration::from_secs(3));
        let notice = match ask {
            Ask::Show(notice) if self.active.as_deref() != Some(terminal) || !self.focused => {
                notice
            }
            Ask::Close(id) => {
                if notify::CLOSES {
                    self.desktop.notices.retain(|notice| {
                        let keep = notice.terminal != terminal || notice.id.as_deref() != Some(&id);
                        if !keep {
                            cx.dismiss_system_notification(&notice.tag).detach();
                        }
                        keep
                    });
                }
                return;
            }
            Ask::Alive(id) => {
                let active = self
                    .desktop
                    .notices
                    .iter()
                    .filter(|notice| notice.terminal == terminal)
                    .filter_map(|notice| notice.id.clone())
                    .collect();
                self.notification_reply(terminal, NotificationReply::Alive { id, active });
                return;
            }
            _ => return,
        };
        let prior = notice.id.as_ref().and_then(|id| {
            self.desktop
                .notices
                .iter()
                .position(|prior| prior.terminal == terminal && prior.id.as_ref() == Some(id))
        });
        if self.desktop.recent.iter().any(|(id, _)| id == terminal)
            || self.desktop.recent.len() >= NOTIFICATION_LIMIT
        {
            return;
        }
        self.desktop.recent.push_back((terminal.into(), now));
        let removed = match prior {
            Some(index) => self.desktop.notices.remove(index),
            None if self.desktop.notices.len() >= NOTIFICATION_LIMIT => {
                self.desktop.notices.pop_front()
            }
            None => None,
        };
        if notify::CLOSES
            && let Some(removed) = removed
        {
            cx.dismiss_system_notification(&removed.tag).detach();
        }
        self.desktop.serial += 1;
        let tag: SharedString = format!("{terminal}#{}", self.desktop.serial).into();
        let body = reports::said(&notice);
        cx.show_system_notification(SystemNotification {
            tag: tag.clone(),
            title: if title.is_empty() {
                crate::workspace::TITLE.into()
            } else {
                plain(title).into()
            },
            body: if cfg!(target_os = "linux") {
                reports::escape(&body).into()
            } else {
                body.into()
            },
            actions: Vec::new(),
        });
        let expiry = notice.expire.filter(|_| notify::CLOSES).map(|ms| {
            let tag = tag.clone();
            cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(u64::from(ms)))
                    .await;
                let _ = view.update(cx, |view, cx| {
                    if let Some(index) = view
                        .desktop
                        .notices
                        .iter()
                        .position(|notice| notice.tag == tag)
                    {
                        view.desktop.notices.remove(index);
                        cx.dismiss_system_notification(&tag).detach();
                    }
                });
            })
        });
        if notice.close {
            self.notification_reply(
                terminal,
                NotificationReply::Untracked {
                    id: notice.id.clone().unwrap_or_else(|| "0".into()),
                },
            );
        }
        self.desktop.notices.push_back(Posted {
            terminal: terminal.into(),
            tag,
            id: notice.id,
            focus: notice.focus,
            report: notice.report,
            _expiry: expiry,
        });
    }

    pub(super) fn notification_pressed(&mut self, tag: &str, cx: &mut Context<Self>) -> bool {
        self.notification_pressed_in(tag, true, cx).unwrap_or(false)
    }

    pub(super) fn notification_pressed_in(
        &mut self,
        tag: &str,
        standalone: bool,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let index = self
            .desktop
            .notices
            .iter()
            .position(|notice| notice.tag.as_ref() == tag)?;
        let notice = self.desktop.notices.remove(index).expect("found notice");
        if standalone
            && !self.tabs.iter().any(|tab| {
                tab.terminal == notice.terminal
                    && matches!(tab.state, super::TerminalState::Running)
            })
        {
            return Some(false);
        }
        if notice.report {
            self.notification_reply(
                &notice.terminal,
                NotificationReply::Activated {
                    id: notice.id.unwrap_or_else(|| "0".into()),
                },
            );
        }
        Some(notice.focus && (!standalone || self.send(Command::Select(notice.terminal), cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_cannot_resume_after_authorization_is_lost() {
        let prepared = || {
            (
                1,
                Place::Clipboard,
                None,
                ClipboardItem::new_string("test".into()),
            )
        };
        let mut desktop = Desktop {
            prepared: Some(prepared()),
            ..Default::default()
        };
        assert!(desktop.take_write(2, true).is_none());
        assert!(desktop.take_write(1, false).is_none());
        assert!(desktop.take_write(1, true).is_none());
        desktop.prepared = Some(prepared());
        desktop.discard_write();
        assert!(desktop.take_write(1, true).is_none());
        desktop.prepared = Some(prepared());
        assert!(desktop.take_write(1, true).is_some());
    }
}
