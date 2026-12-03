//! What another program reads of a terminal and types into it, through the control door.

use alacritty_terminal::grid::Dimensions;
use gpui::{Context, Keystroke};
use loomterm_runtime::term::tail;

use super::view::TerminalView;

impl TerminalView {
    /// Its last `count` rows, its screen's without a count.
    pub fn tail(&self, count: Option<usize>) -> String {
        let term = self.pty.term.lock();
        let count = count.unwrap_or(term.screen_lines());
        if count > term.screen_lines() {
            term.note_history_access();
        }
        tail(&term, count, usize::MAX).expect("unbounded terminal tail")
    }

    /// Types `text` and Enter, as the keyboard would.
    pub fn typed(&mut self, text: &str, cx: &mut Context<Self>) {
        log::info!(
            "terminal {}: another program types {} bytes",
            self.pty.pid,
            text.len()
        );
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(b'\r');
        self.input(bytes, cx);
    }

    /// Presses each of `keys`, named as gpui names them; a key that types text is refused before any is pressed.
    pub fn keyed(&mut self, keys: &[String], cx: &mut Context<Self>) -> anyhow::Result<()> {
        let mut strokes = Vec::new();
        for key in keys {
            let stroke = Keystroke::parse_with_os(key, crate::menus::OS)
                .map_err(|_| anyhow::anyhow!("{key} is no key"))?;
            let bare =
                !stroke.modifiers.control && !stroke.modifiers.alt && !stroke.modifiers.platform;
            anyhow::ensure!(
                !(bare && stroke.key.chars().count() == 1),
                "{key} types text: use send for text"
            );
            strokes.push(stroke);
        }
        log::info!(
            "terminal {}: another program presses {keys:?}",
            self.pty.pid
        );
        for (key, stroke) in keys.iter().zip(&strokes) {
            anyhow::ensure!(
                self.press(stroke, cx),
                "{key} names no key the terminal sends"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::{
        event::VoidListener,
        term::{Config, Term, test::TermSize},
        vte::ansi::Processor,
    };

    use super::*;

    #[test]
    fn the_tail_is_the_last_rows_without_the_blank_end() {
        let mut term = Term::new(Config::default(), &TermSize::new(10, 4), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, "1\r\n2\r\n\r\n四 x\r\n5\r\n$ ".as_bytes());
        assert_eq!(
            tail(&term, 4, usize::MAX).unwrap(),
            "\n四 x\n5\n$",
            "a wide character once, an inner blank row kept"
        );
        assert_eq!(tail(&term, 2, usize::MAX).unwrap(), "5\n$");
        assert_eq!(
            tail(&term, 99, usize::MAX).unwrap(),
            "1\n2\n\n四 x\n5\n$",
            "history too"
        );
        assert!(tail(&term, 99, 4).is_none());
        parser.advance(&mut term, b"\x1b[2J");
        assert_eq!(
            tail(&term, 1, usize::MAX).unwrap(),
            "$",
            "ED 2 keeps what it scrolled into the history"
        );
    }
}
