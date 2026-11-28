use std::sync::{Arc, Mutex, OnceLock};

use alacritty_terminal::{
    event::{Event, EventListener, Notify, WindowSize},
    event_loop::Notifier,
};
use futures::channel::mpsc::UnboundedSender;

use super::PtyEvent;

pub(super) struct ProtocolReplies {
    pub(super) size: Mutex<WindowSize>,
    pub(super) notifier: OnceLock<Notifier>,
}

/// Answers core protocol queries and forwards the remaining grid events to the session.
#[derive(Clone)]
pub struct Listener {
    pub(super) sender: UnboundedSender<PtyEvent>,
    pub(super) replies: Arc<ProtocolReplies>,
    pub(super) pid: u32,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let reply = match event {
            Event::PtyWrite(text) => text,
            Event::TextAreaSizeRequest(reply) => {
                let size = *self.replies.size.lock().expect("pty: reply size");
                reply(size)
            }
            event => {
                if let Event::ChildExit(status) = &event {
                    log::info!("pty {}: the program ended, {status}", self.pid);
                }
                if self.sender.unbounded_send(PtyEvent::Term(event)).is_err() {
                    log::debug!("pty {}: an event after its session closed", self.pid);
                }
                return;
            }
        };
        self.replies
            .notifier
            .get()
            .expect("pty: reply notifier before parsing")
            .notify(reply.into_bytes());
    }
}
