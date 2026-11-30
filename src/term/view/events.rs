//! What the pty reports, as the view hears it.

use super::*;

/// How long output and scrolling rest before history packs.
const IDLE: Duration = Duration::from_secs(2);

impl TerminalView {
    /// Packs idle history every two seconds output and scrolling rest.
    pub(super) fn compactor(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor().timer(IDLE).await;
                let alive = view.update(cx, |view, _| {
                    if view.stirred.elapsed() < IDLE {
                        return;
                    }
                    let changed = view.pty.term.lock().compact();
                    if changed > 0 {
                        log::debug!(
                            "terminal {}: {changed} idle history rows packed",
                            view.pty.pid
                        );
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
    }

    pub(super) fn handle(&mut self, events: Vec<PtyEvent>, cx: &mut Context<Self>) {
        let drawn = events
            .iter()
            .any(|event| matches!(event, PtyEvent::Term(Event::Wakeup)));
        let mut metadata = false;
        let mut folder_report = false;
        let mut closed = None;
        for event in events {
            match event {
                PtyEvent::Closed(outcome) => closed = Some(outcome),
                PtyEvent::Folder(..) => folder_report = true,
                PtyEvent::Title(_) => metadata = true,
                #[cfg(not(test))]
                PtyEvent::FolderChanged => folder_report = true,
                PtyEvent::Term(event) => self.term_event(event, cx),
                PtyEvent::Mouse(mode) => self.mouse = mode,
                #[cfg(windows)]
                PtyEvent::Win32(on) => self.win32 = on,
                PtyEvent::Metadata(change) => {
                    self.metadata_effects(change, cx);
                    metadata = true;
                }
                PtyEvent::Desktop(ask, title) => self.ask(ask, &title, cx),
                PtyEvent::Mark(..) | PtyEvent::Status(..) | PtyEvent::Ask(..) | PtyEvent::Reset => {
                }
                PtyEvent::Clipboard(packet) => self.clipboard(packet, cx),
            }
        }
        if metadata || folder_report {
            cx.emit(TerminalEvent::Metadata { folder_report });
        }
        if let Some(outcome) = closed {
            cx.emit(TerminalEvent::Closed(outcome));
        }
        if drawn {
            self.stirred = Instant::now();
            let kitty = *self.pty.term.lock().mode() & TermMode::KITTY_KEYBOARD_PROTOCOL;
            if kitty != self.kitty {
                log::debug!("terminal {}: kitty keyboard flags {kitty:?}", self.pty.pid);
                self.kitty = kitty;
            }
        }
        // ponytail: a full search per output batch while find is open; search only new lines if it lags.
        if drawn && self.finder.is_some() {
            self.search(false, cx);
        }
        cx.notify();
    }

    pub(in crate::term) fn metadata_changed(
        &mut self,
        change: MetadataChange,
        cx: &mut Context<Self>,
    ) {
        self.metadata_effects(change, cx);
        cx.emit(TerminalEvent::Metadata {
            folder_report: false,
        });
        cx.notify();
    }

    fn metadata_effects(&mut self, change: MetadataChange, cx: &mut Context<Self>) {
        if change.blocked {
            cx.emit(TerminalEvent::Shows(Some(State::Blocked)));
        }
        if let Some(notice) = change.notice {
            self.metadata_notice(notice, cx);
        }
    }

    fn term_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Wakeup => self.shown = true,
            // The tap reads the title in the output's order; alacritty's title events come after it.
            Event::MouseCursorDirty
            | Event::CursorBlinkingChange
            | Event::Title(_)
            | Event::ResetTitle
            | Event::ChildExit(_)
            | Event::TextAreaSizeRequest(_)
            | Event::PtyWrite(_) => {}
            Event::Bell => {
                log::debug!("terminal {}: a bell, kept silent", self.pty.pid);
                cx.emit(TerminalEvent::Bell);
            }
            Event::ClipboardStore(kind, text) => {
                log::info!("terminal {}: OSC 52 writes the {kind:?}", self.pty.pid);
                self.copy_text(text, kind == ClipboardType::Selection, cx);
            }
            Event::ClipboardLoad(..) => log::error!(
                "terminal {}: a clipboard read arrived though OSC 52 reads are off",
                self.pty.pid
            ),
            Event::ColorRequest(index, reply) => {
                let theme = themes::active(SettingsStore::get(cx), cx.window_appearance(), cx);
                let term = self.pty.term.lock();
                let rgb = Ink::new(&theme, term.colors()).query(index, term.colors());
                drop(term);
                self.pty.write(reply(rgb).into_bytes());
            }
            Event::Exit => log::debug!("terminal {}: the grid closed", self.pty.pid),
        }
    }
}
