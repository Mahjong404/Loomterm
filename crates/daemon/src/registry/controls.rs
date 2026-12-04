use std::{ops::Bound, path::PathBuf};

use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Point},
    vte::ansi::{CursorShape, CursorStyle, Rgb},
};
use anyhow::{Context, ensure};
use loomterm_runtime::term::{ConfigUpdate, Launch, RuntimeConfig, TerminalPalette, shell};

use super::{Registry, Terminal};
use crate::protocol::{Config, Cursor, GridSize, MAX_FRAME, Palette, TerminalStatus};
use crate::surface::SurfacePoint;

const MAX_COLUMNS: u16 = 512;
const MAX_ROWS: u16 = 256;
const MAX_HISTORY: usize = 100_000;
const MAX_TEXT_LINES: usize = 128;
pub(super) const MAX_TEXT_BYTES: usize = 6144;
const MAX_INPUT_BYTES: usize = 8192;
const MAX_PENDING_INPUT_BYTES: usize = 64 * 1024;

impl Registry {
    pub(super) fn prepare_launch(
        &mut self,
        cwd: PathBuf,
        program: &[String],
        mut env: Vec<(String, String)>,
        integration: Option<bool>,
    ) -> anyhow::Result<Launch> {
        ensure!(
            cwd.is_absolute(),
            "Terminal working directory must be absolute"
        );
        ensure!(
            !cwd.as_os_str().as_encoded_bytes().contains(&0),
            "Terminal directory contains NUL"
        );
        ensure!(cwd.is_dir(), "Terminal working directory does not exist");
        ensure!(
            !program.first().is_some_and(String::is_empty)
                && program.iter().all(|arg| !arg.contains('\0')),
            "Invalid Terminal program or argument"
        );
        ensure!(
            env.iter().all(|(name, value)| !name.is_empty()
                && !name.contains(['=', '\0'])
                && !value.contains('\0')),
            "Invalid Terminal environment variable"
        );

        let (name, args) = program
            .split_first()
            .map_or(("", &[][..]), |(name, args)| (name.as_str(), args));
        let search_path = env.iter().rev().find_map(|(key, value)| {
            let is_path = if cfg!(windows) {
                key.eq_ignore_ascii_case("PATH")
            } else {
                key == "PATH"
            };
            is_path.then_some(value)
        });
        let resolved = if let Some(path) = search_path.filter(|_| !name.is_empty()) {
            let folders = cfg!(windows)
                .then_some(cwd.clone())
                .into_iter()
                .chain(std::env::split_paths(path).map(|folder| cwd.join(folder)));
            let folders = std::env::join_paths(folders).context("Terminal search path")?;
            let named = std::path::Path::new(name);
            let relative =
                (named.is_relative() && named.components().count() > 1).then(|| cwd.join(named));
            let name = match relative.as_deref() {
                Some(path) => path
                    .to_str()
                    .context("Terminal program path is not valid Unicode")?,
                None => name,
            };
            Some(loomterm_runtime::term::program::program_path_in(
                name, &folders,
            )?)
        } else {
            None
        };
        let name = resolved.as_deref().unwrap_or(name);
        let mut launch = if integration.unwrap_or(program.is_empty()) {
            if !self.integrated {
                shell::install(&self.integration_dir)?;
                self.integrated = true;
            }
            shell::launch(name, args, cwd, &self.integration_dir)?
        } else if name.is_empty() {
            shell::command(&shell::default_shell()?, args, cwd)?
        } else {
            shell::command(name, args, cwd)?
        };
        // Shell integration's variables take precedence over caller overrides.
        env.append(&mut launch.env);
        launch.env = env;
        Ok(launch)
    }

    pub(crate) fn list(&self, after: u64, limit: usize) -> Vec<TerminalStatus> {
        let mut page = Vec::new();
        let mut remaining = MAX_FRAME - 512;
        for (&id, terminal) in self
            .terminals
            .range((Bound::Excluded(after), Bound::Unbounded))
            .take(limit.min(4))
        {
            let status = self.status(id, &terminal.pty, terminal.state(), false);
            let text = status.title.len()
                + status.cwd.len()
                + status
                    .remote
                    .as_ref()
                    .map_or(0, |remote| remote.host.len() + remote.local_cwd.len());
            // A JSON escape can use six bytes. The fixed fields fit in the remaining allowance.
            let cost = text * 6 + 512;
            if cost > remaining {
                break;
            }
            remaining -= cost;
            page.push(status);
        }
        page
    }

    pub(crate) fn read(&self, id: &str, offset: usize, lines: usize) -> anyhow::Result<String> {
        let id = self.terminal_id(id)?;
        ensure!(
            (1..=MAX_TEXT_LINES).contains(&lines),
            "Line count must be between 1 and {MAX_TEXT_LINES}"
        );
        let terminal = self
            .terminals
            .get(&id)
            .context("Unknown active Terminal ID")?;
        let term = terminal.pty.term.lock();
        if offset >= term.total_lines() {
            return Ok(String::new());
        }
        let last = term.bottommost_line() - offset as i32;
        let first = term.topmost_line().max(last - (lines - 1) as i32);
        Ok(term.bounds_to_string_limited(
            Point::new(first, Column(0)),
            Point::new(last, term.last_column()),
            MAX_TEXT_BYTES,
        ))
    }

    pub(crate) fn input(&self, id: &str, bytes: Vec<u8>) -> anyhow::Result<()> {
        ensure!(
            (1..=MAX_INPUT_BYTES).contains(&bytes.len()),
            "Input must contain between 1 and {MAX_INPUT_BYTES} bytes"
        );
        self.enqueue(id, bytes)
    }

    pub(crate) fn read_selection(
        &self,
        id: &str,
        grid_epoch: u64,
        start: SurfacePoint,
        end: SurfacePoint,
    ) -> anyhow::Result<String> {
        let terminal = self.running(id)?;
        let term = terminal.pty.term.lock();
        let (start, end) = (Point::from(start), Point::from(end));
        ensure!(
            grid_epoch == terminal.activity.grid_epoch()
                && start <= end
                && start.line >= term.topmost_line()
                && end.line <= term.bottommost_line()
                && start.column < term.columns()
                && end.column < term.columns(),
            "Terminal content changed before copying"
        );
        let limit = MAX_FRAME - 1024;
        // Reserve room for one more UTF-8 character to detect truncation.
        let text = term.bounds_to_string_limited(start, end, limit + 4);
        drop(term);
        ensure!(
            text.len() <= limit && serde_json::to_vec(&text)?.len() <= limit,
            "The selection exceeds the copy limit. Select a shorter range."
        );
        Ok(text)
    }

    pub(crate) fn tail(&self, id: &str, lines: Option<usize>) -> anyhow::Result<String> {
        let terminal = self.running(id)?;
        let max_json = MAX_FRAME - 1024;
        let text = {
            let term = terminal.pty.term.lock();
            let lines = lines.unwrap_or(term.screen_lines());
            let text = loomterm_runtime::term::tail(&term, lines, max_json);
            if lines > term.screen_lines() {
                term.note_history_access();
            }
            text
        };
        let too_long = "Terminal tail exceeds the IPC reply limit; request fewer lines";
        let text = text.context(too_long)?;
        ensure!(serde_json::to_vec(&text)?.len() <= max_json, "{too_long}");
        Ok(text)
    }

    pub(crate) fn input_modes(&self, id: &str) -> anyhow::Result<(u32, bool)> {
        let terminal = self.running(id)?;
        let term = terminal.pty.term.lock();
        Ok((
            term.mode().bits(),
            terminal.pty.with_metadata(|metadata| metadata.win32_input),
        ))
    }

    pub(crate) fn paste(&self, id: &str, text: String, bracketed: bool) -> anyhow::Result<()> {
        ensure!(
            !text.is_empty() && text.len() <= MAX_PENDING_INPUT_BYTES,
            "Paste exceeds the Terminal input budget"
        );
        let terminal = self.running(id)?;
        let actual = terminal
            .pty
            .term
            .lock()
            .mode()
            .contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE);
        ensure!(
            actual == bracketed,
            "Terminal paste mode changed; paste again"
        );
        self.enqueue(id, text.into_bytes())
    }

    fn enqueue(&self, id: &str, bytes: Vec<u8>) -> anyhow::Result<()> {
        let terminal = self.running(id)?;
        terminal
            .pty
            .try_user_input(bytes, MAX_PENDING_INPUT_BYTES)?;
        terminal.activity.mark();
        Ok(())
    }

    pub(crate) fn resize(&mut self, id: &str, size: GridSize) -> anyhow::Result<()> {
        let (size, cell) = dimensions(size)?;
        let id = self.terminal_id(id)?;
        let terminal = self
            .terminals
            .get_mut(&id)
            .context("Unknown active Terminal ID")?;
        ensure!(
            !terminal.stopping && terminal.pty.try_resize(size, cell),
            "Terminal is stopping"
        );
        terminal.activity.grid_changed();
        Ok(())
    }

    pub(crate) fn configure(
        &self,
        id: &str,
        settings: Option<Config>,
        colors: Option<Palette>,
    ) -> anyhow::Result<()> {
        let config = settings.map(config).transpose()?;
        let terminal = self.running(id)?;
        let mut changed = false;
        if let Some(config) = config {
            let update = terminal.pty.update_config(config);
            ensure!(update != ConfigUpdate::Stopping, "Terminal is stopping");
            changed = update == ConfigUpdate::Applied;
        }
        if let Some(colors) = colors {
            let update = terminal.pty.update_palette(palette(colors));
            ensure!(update != ConfigUpdate::Stopping, "Terminal is stopping");
            changed |= update == ConfigUpdate::Applied;
        }
        if changed {
            terminal.activity.mark();
        }
        Ok(())
    }

    fn running(&self, id: &str) -> anyhow::Result<&Terminal> {
        let id = self.terminal_id(id)?;
        let terminal = self
            .terminals
            .get(&id)
            .context("Unknown active Terminal ID")?;
        ensure!(!terminal.stopping, "Terminal is stopping");
        Ok(terminal)
    }
}

pub(super) fn dimensions(size: GridSize) -> anyhow::Result<((usize, usize), (u16, u16))> {
    ensure!(
        (2..=MAX_COLUMNS).contains(&size.columns)
            && (1..=MAX_ROWS).contains(&size.rows)
            && size.cell_width != 0
            && size.cell_height != 0
            && size.columns.checked_mul(size.cell_width).is_some()
            && size.rows.checked_mul(size.cell_height).is_some(),
        "Terminal size is invalid or exceeds {MAX_COLUMNS} columns, {MAX_ROWS} rows, or 65535 pixels"
    );
    ensure!(
        usize::from(size.columns) * usize::from(size.rows) <= crate::surface::MAX_CELLS,
        "Terminal grid exceeds the Surface cell limit"
    );
    Ok((
        (usize::from(size.columns), usize::from(size.rows)),
        (size.cell_width, size.cell_height),
    ))
}

pub(super) fn config(config: Config) -> anyhow::Result<RuntimeConfig> {
    ensure!(
        config.scrollback <= MAX_HISTORY,
        "Scrollback exceeds {MAX_HISTORY} lines"
    );
    let shape = match config.cursor {
        Cursor::Block => CursorShape::Block,
        Cursor::Hollow => CursorShape::HollowBlock,
        Cursor::Underline => CursorShape::Underline,
        Cursor::Beam => CursorShape::Beam,
    };
    Ok(RuntimeConfig {
        scrollback: config.scrollback,
        cursor: CursorStyle {
            shape,
            blinking: config.blink,
        },
    })
}

pub(super) fn palette(colors: Palette) -> TerminalPalette {
    let rgb = |[r, g, b]: [u8; 3]| Rgb { r, g, b };
    TerminalPalette {
        ansi: colors.ansi.map(rgb),
        foreground: rgb(colors.foreground),
        background: rgb(colors.background),
        cursor: rgb(colors.cursor),
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::{
        event::VoidListener,
        index::Line,
        term::{Config as EngineConfig, Term, cell::Flags, test::TermSize},
    };

    use super::*;

    #[test]
    fn geometry_rejects_dimensions_that_runtime_would_silently_clamp() {
        let standard = GridSize::default();
        assert_eq!(dimensions(standard).unwrap(), ((80, 24), (8, 16)));
        for size in [
            GridSize {
                columns: 1,
                ..standard
            },
            GridSize {
                rows: 257,
                ..standard
            },
            GridSize {
                cell_width: 0,
                ..standard
            },
            GridSize {
                cell_height: 3000,
                ..standard
            },
        ] {
            assert!(dimensions(size).is_err(), "{size:?}");
        }
    }

    #[test]
    fn text_limit_respects_unicode_boundaries_and_grid_line_breaks() {
        let mut term = Term::new(EngineConfig::default(), &TermSize::new(6, 2), VoidListener);
        let start = Point::new(Line(0), Column(0));
        let end = Point::new(Line(1), Column(5));
        let cell = &mut term.grid_mut()[start];
        cell.c = 'a';
        cell.push_zerowidth('\u{301}');
        term.grid_mut()[Point::new(Line(0), Column(1))].c = '界';
        term.grid_mut()[Point::new(Line(1), Column(0))].c = 'z';
        let expected = "a\u{301}界\nz";
        assert_eq!(term.bounds_to_string(start, end), expected);
        for bytes in 0..=expected.len() + 1 {
            assert_eq!(
                term.bounds_to_string_limited(start, end, bytes),
                &expected[..expected.floor_char_boundary(bytes)],
            );
        }
    }

    #[test]
    fn bounded_read_includes_wide_character_wrapping_from_first_row() {
        let mut term = Term::new(EngineConfig::default(), &TermSize::new(2, 2), VoidListener);
        let start = Point::new(Line(0), Column(0));
        let end = Point::new(Line(0), Column(1));
        term.grid_mut()[start].c = 'a';
        term.grid_mut()[end].flags = Flags::WRAPLINE | Flags::LEADING_WIDE_CHAR_SPACER;
        term.grid_mut()[Point::new(Line(1), Column(0))].c = '界';
        assert_eq!(term.bounds_to_string_limited(start, end, 4), "a界");
        assert_eq!(term.bounds_to_string_limited(start, end, 3), "a");
    }
}
