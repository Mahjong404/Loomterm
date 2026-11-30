use alacritty_terminal::{
    term::Config,
    vte::ansi::{CursorShape, CursorStyle},
};

use super::Pty;
use crate::term::TerminalPalette;

/// Terminal defaults a caller can supply at launch and change while it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeConfig {
    pub scrollback: usize,
    pub cursor: CursorStyle,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            scrollback: 10_000,
            cursor: CursorStyle {
                shape: CursorShape::Block,
                blinking: true,
            },
        }
    }
}

impl RuntimeConfig {
    pub(super) fn engine(self) -> Config {
        Config {
            scrolling_history: self.scrollback,
            default_cursor_style: self.cursor,
            kitty_keyboard: true,
            ..Config::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigUpdate {
    Applied,
    Unchanged,
    Stopping,
}

impl Pty {
    /// Changes the query defaults between parsing turns, without touching OSC overrides.
    pub fn update_palette(&self, palette: TerminalPalette) -> ConfigUpdate {
        let _term = self.term.lock();
        self.worker
            .while_running(|_| {
                let mut current = self.palette.lock().expect("pty: palette");
                if *current == palette {
                    ConfigUpdate::Unchanged
                } else {
                    *current = palette;
                    ConfigUpdate::Applied
                }
            })
            .unwrap_or(ConfigUpdate::Stopping)
    }

    /// Applies defaults in the same Term lock order as parsing and resize.
    pub fn update_config(&self, config: RuntimeConfig) -> ConfigUpdate {
        let mut term = self.term.lock();
        self.worker
            .while_running(|_| {
                if term.set_runtime_defaults(config.scrollback, config.cursor) {
                    ConfigUpdate::Applied
                } else {
                    ConfigUpdate::Unchanged
                }
            })
            .unwrap_or(ConfigUpdate::Stopping)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use alacritty_terminal::{
        event::{Event, EventListener, VoidListener},
        grid::Dimensions,
        term::{Term, TermDamage, TermMode, test::TermSize},
        vte::ansi::Processor,
    };

    use super::*;

    #[derive(Default)]
    struct Titles(Cell<u32>);

    impl EventListener for &Titles {
        fn send_event(&self, event: Event) {
            if matches!(event, Event::Title(_) | Event::ResetTitle) {
                self.0.set(self.0.get() + 1);
            }
        }
    }

    #[test]
    fn new_defaults_preserve_program_cursor_keyboard_and_title() {
        let init = RuntimeConfig::default();
        let next = CursorStyle {
            shape: CursorShape::Underline,
            blinking: false,
        };
        let observed = Titles::default();
        let mut term = Term::new(init.engine(), &TermSize::new(8, 4), &observed);
        let mut parser: Processor = Processor::new();

        parser.advance(&mut term, b"\x1b[5 q\x1b[>3u\x1b]2;program title\x07");
        let program_cursor = term.cursor_style();
        assert_eq!(
            program_cursor,
            CursorStyle {
                shape: CursorShape::Beam,
                blinking: true
            }
        );
        assert!(term.mode().contains(TermMode::REPORT_EVENT_TYPES));
        assert_eq!(observed.0.get(), 1);
        assert!(term.set_runtime_defaults(4, next));
        assert_eq!(term.cursor_style(), program_cursor);
        assert!(term.mode().contains(TermMode::REPORT_EVENT_TYPES));
        assert_eq!(observed.0.get(), 1);
        term.reset_damage();
        assert!(!term.set_runtime_defaults(4, next));
        assert!(matches!(term.damage(), TermDamage::Partial(_)));
        parser.advance(&mut term, b"\x1b[0 q");
        assert_eq!(term.cursor_style(), next);
    }

    #[test]
    fn history_updates_the_primary_grid_while_the_alternate_screen_is_active() {
        let mut term = Term::new(
            RuntimeConfig {
                scrollback: 5,
                ..RuntimeConfig::default()
            }
            .engine(),
            &TermSize::new(10, 3),
            VoidListener,
        );
        let mut parser: Processor = Processor::new();
        let lines: String = (1..=20).map(|line| format!("{line}\r\n")).collect();
        parser.advance(&mut term, lines.as_bytes());
        assert_eq!(term.grid().history_size(), 5);
        parser.advance(&mut term, b"\x1b[?1049h");
        assert!(term.set_runtime_defaults(2, RuntimeConfig::default().cursor));
        assert_eq!(term.grid().history_size(), 0);
        parser.advance(&mut term, b"\x1b[?1049l");
        assert_eq!(term.grid().history_size(), 2);
    }
}
