//! Files dropped on the terminal type their paths, as macOS Terminal does.

use std::path::PathBuf;

use ely_gpui_component::lists::TreeDrag;
use gpui::{Context, ExternalPaths};
use loomterm_runtime::term::{Quote, typed};

use super::view::{TerminalEvent, TerminalView};

impl TerminalView {
    /// Types the dropped paths at the cursor as a paste; a path it cannot type stops the drop.
    pub(super) fn drop_paths(&mut self, dropped: &ExternalPaths, cx: &mut Context<Self>) {
        self.type_paths(dropped.paths(), false, cx);
    }

    /// A Files node's drag landed here; its owner resolves the key to a path.
    pub(super) fn dragged(&mut self, drag: &TreeDrag, cx: &mut Context<Self>) {
        cx.emit(TerminalEvent::Dragged(drag.key().clone()));
    }

    /// Types `paths` at the cursor as a paste, for the session's shell, or a POSIX shell's when they lie on the host ssh reaches; one it cannot take typed stops it.
    pub fn type_paths(&mut self, paths: &[PathBuf], remote: bool, cx: &mut Context<Self>) {
        let quote = if remote { Quote::Posix } else { self.pty.quote };
        match typed(paths, quote) {
            Ok(text) => {
                log::info!(
                    "terminal {}: {} paths dropped, quoted for {quote:?}",
                    self.pty.pid,
                    paths.len()
                );
                self.paste_text(&text, cx);
            }
            Err(error) => log::error!(
                "terminal {}: the paths type nothing: {error:#}",
                self.pty.pid
            ),
        }
    }
}
