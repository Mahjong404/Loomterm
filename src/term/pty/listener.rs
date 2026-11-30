use std::sync::{Arc, Mutex, Weak};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use futures::channel::mpsc::UnboundedSender;

use super::{PtyEvent, shutdown::Worker};

/// Answers core protocol queries and forwards the remaining grid events to the session.
#[derive(Clone)]
pub struct Listener {
    pub(super) sender: UnboundedSender<PtyEvent>,
    pub(super) reply_size: Arc<Mutex<WindowSize>>,
    pub(super) worker: Weak<Worker>,
    pub(super) pid: u32,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let reply = match event {
            Event::PtyWrite(text) => text,
            Event::TextAreaSizeRequest(reply) => {
                let size = *self.reply_size.lock().expect("pty: reply size");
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
        self.write(reply.into_bytes());
    }
}

impl Listener {
    pub(crate) fn write(&self, bytes: impl Into<std::borrow::Cow<'static, [u8]>>) {
        if let Some(worker) = self.worker.upgrade() {
            worker.write(bytes);
        }
    }
}
