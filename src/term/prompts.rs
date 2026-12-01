use alacritty_terminal::grid::Scroll;
use gpui::Context;

#[cfg(test)]
pub(super) use loomterm_runtime::term::prompts::Prompts;
use loomterm_runtime::term::prompts::jump;
pub(super) use loomterm_runtime::term::prompts::{LINK, Part, part, prompted, start};

use super::view::TerminalView;

impl TerminalView {
    /// Scrolls to the prompt before or after the view's top; with none there, nothing moves.
    pub(super) fn scroll_to_prompt(&mut self, up: bool, cx: &mut Context<Self>) {
        let mut term = self.pty.term.lock();
        term.note_history_access();
        let Some(offset) = jump(&term, up) else {
            log::debug!(
                "terminal {}: no prompt {}",
                self.pty.pid,
                if up { "above" } else { "below" }
            );
            return;
        };
        let delta = offset as i32 - term.grid().display_offset() as i32;
        term.scroll_display(Scroll::Delta(delta));
        drop(term);
        log::debug!("terminal {}: to the prompt {offset} lines up", self.pty.pid);
        cx.notify();
    }
}
