use std::sync::{Arc, Mutex, Weak};

use alacritty_terminal::{
    event::{ColorReply, Event, EventListener, WindowSize},
    term::ClipboardType,
    vte::ansi::Rgb,
};
use futures::channel::mpsc::UnboundedSender;

use super::{DesktopEvent, DesktopSink, PtyEvent, shutdown::Worker};
use crate::term::TerminalPalette;

/// Answers core protocol queries and forwards the remaining grid events to the session.
#[derive(Clone)]
pub struct Listener {
    pub(super) activity: Arc<std::sync::OnceLock<std::task::Waker>>,
    pub(super) sender: UnboundedSender<PtyEvent>,
    pub(super) desktop: Option<DesktopSink>,
    pub(super) reply_size: Arc<Mutex<WindowSize>>,
    pub(super) palette: Arc<Mutex<TerminalPalette>>,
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
            Event::ClipboardStore(kind, text) if self.desktop.is_some() => {
                self.desktop(DesktopEvent::Store {
                    primary: kind == ClipboardType::Selection,
                    text,
                });
                return;
            }
            event => {
                if matches!(event, Event::Wakeup)
                    && let Some(waker) = self.activity.get()
                {
                    waker.wake_by_ref();
                }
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

    fn color_request(&self, index: usize, override_color: Option<Rgb>, reply: ColorReply) {
        let color = override_color
            .unwrap_or_else(|| self.palette.lock().expect("pty: palette").color(index));
        self.write(reply(color).into_bytes());
    }
}

impl Listener {
    pub(super) fn desktop(&self, event: DesktopEvent) {
        if let Some(reply) = self.desktop.as_ref().and_then(|sink| sink(event)) {
            self.write(reply);
        }
    }

    pub(crate) fn write(&self, bytes: impl Into<std::borrow::Cow<'static, [u8]>>) {
        if let Some(worker) = self.worker.upgrade() {
            worker.write(bytes);
        }
    }
}
