//! Headless PTY adapter. The provider owns the terminal until the Runtime
//! finishes draining output and releases the child, even after a stop request.
#[cfg(test)]
use std::io::ErrorKind;
use std::{path::Path, time::Duration};

use loom_core::{ErrorCode, LoomError};
use loom_platform::ipc::Origin;
use loomterm_runtime::term::{Pty, RuntimeConfig, ShutdownOutcome, TerminalPalette, pty, shell};

const GRID: (usize, usize) = (100, 28);
const CELL: (u16, u16) = (8, 16);
pub(crate) const DEFAULT_HISTORY: usize = 10_000;
pub(crate) const MAX_HISTORY: usize = 100_000;
const TAIL_BYTES: usize = 32 * 1024;
#[cfg(test)]
const INPUT_BYTES: usize = 64 * 1024;

pub struct Terminal {
    pub(crate) pty: Pty,
    pub origin: Origin,
}

impl Terminal {
    #[cfg(test)]
    pub fn spawn(argv: &[String], cwd: &Path) -> Result<Self, LoomError> {
        Self::launch(argv, cwd, cwd, DEFAULT_HISTORY)
    }
    pub fn launch(
        argv: &[String],
        cwd: &Path,
        root: &Path,
        scrollback: usize,
    ) -> Result<Self, LoomError> {
        if argv.iter().any(|value| value.contains('\0')) || !cwd.is_absolute() {
            return Err(LoomError::new(ErrorCode::Conflict, "invalid_launch"));
        }
        let default;
        let (program, args) = match argv.split_first() {
            Some((program, args)) => (program.as_str(), args),
            None => {
                default = shell::default_shell()
                    .map_err(|_| LoomError::new(ErrorCode::NotFound, "default_shell_missing"))?;
                (default.as_str(), &[][..])
            }
        };
        // Direct argv. Never interpolate a command into a different shell.
        let launch = if argv.is_empty() {
            let dir = root.join(shell::DIRECTORY);
            shell::install(&dir)
                .and_then(|()| shell::launch(program, args, cwd.to_path_buf(), &dir))
        } else {
            shell::command(program, args, cwd.to_path_buf())
        }
        .map_err(|_| LoomError::new(ErrorCode::NotFound, "program_unresolved"))?;
        let origin = Origin::new()
            .map_err(|_| LoomError::new(ErrorCode::AccessDenied, "origin_unavailable"))?;
        let config = RuntimeConfig {
            scrollback: scrollback.min(MAX_HISTORY),
            ..Default::default()
        };
        #[cfg(windows)]
        let spawned = pty::spawn_in_job(
            &launch,
            GRID,
            CELL,
            config,
            TerminalPalette::default(),
            origin.job_handle(),
        );
        #[cfg(unix)]
        let spawned = pty::spawn(&launch, GRID, CELL, config, TerminalPalette::default());
        // Drop the unbounded desktop events receiver. The headless listener
        // still answers protocol requests and updates the single shared Grid.
        let (pty, _) = spawned
            .map_err(|_| LoomError::new(ErrorCode::ProviderUnavailable, "pty_start_failed"))?;
        #[cfg(unix)]
        let origin = {
            let mut origin = origin;
            // setsid ran before exec. A very short command may already have
            // exited. Keep its result even if the leader can no longer be
            // resolved. Never retry or leave an unaccounted live session.
            if origin.attach_session(pty.pid).is_err()
                && pty.wait_for_shutdown(Duration::from_millis(100)).is_none()
            {
                pty.stop();
            }
            origin
        };
        Ok(Self { pty, origin })
    }

    /// Acceptance only means queued. Failure to notify the worker after
    /// enqueue leaves delivery unknown, so never automatically retry.
    #[cfg(test)]
    pub fn send(&mut self, text: &str, enter: bool) -> Result<(), LoomError> {
        if text.len().saturating_add(usize::from(enter)) > INPUT_BYTES {
            return Err(LoomError::new(ErrorCode::Busy, "input_too_large"));
        }
        let mut bytes = text.as_bytes().to_vec();
        if enter {
            bytes.push(b'\r');
        }
        self.pty
            .submit_input(bytes, std::sync::Arc::new(|| Ok(())))
            .map(drop)
            .map_err(|err| match err.kind() {
                ErrorKind::WouldBlock => LoomError::new(ErrorCode::Busy, "input_queue_full"),
                ErrorKind::BrokenPipe => {
                    LoomError::new(ErrorCode::ProviderStopping, "terminal_stopping")
                }
                _ => LoomError::new(ErrorCode::DeliveryUnknown, "input_notification_failed"),
            })
    }

    pub fn stop(&mut self) {
        self.pty.stop();
    }

    /// None while running. A stopped, signaled or failed PTY has no numeric
    /// exit code. Never synthesize a successful exit.
    pub fn poll(&mut self) -> Option<Option<i32>> {
        self.pty
            .wait_for_shutdown(Duration::ZERO)
            .map(|outcome| match outcome {
                ShutdownOutcome::Exited(Some(status)) => status.code(),
                ShutdownOutcome::Exited(None)
                | ShutdownOutcome::Stopped
                | ShutdownOutcome::Failed(_) => None,
            })
    }

    pub fn tail(&self) -> String {
        let mut bytes = Vec::with_capacity(TAIL_BYTES);
        {
            let term = self.pty.term.lock();
            read_backwards(term.grid(), &mut bytes);
        }
        bytes.reverse();
        String::from_utf8(bytes).expect("complete code points")
    }
}

// Match the Runtime's physical-row tail semantics, but walk newest to oldest.
// Even a single cell can carry more combining marks than the entire budget.
fn read_backwards(
    grid: &alacritty_terminal::grid::Grid<alacritty_terminal::term::cell::Cell>,
    bytes: &mut Vec<u8>,
) {
    use alacritty_terminal::{
        grid::Dimensions,
        index::{Column, Line},
        term::cell::Flags,
    };
    for line in (grid.topmost_line().0..=grid.bottommost_line().0).rev() {
        if !bytes.is_empty() {
            if bytes.len() == TAIL_BYTES {
                return;
            }
            bytes.push(b'\n');
        }
        let mut trim = true;
        let row = &grid[Line(line)];
        for col in (0..grid.columns()).rev() {
            let cell = &row[Column(col)];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            for c in cell
                .zerowidth()
                .unwrap_or_default()
                .iter()
                .rev()
                .copied()
                .chain([cell.c])
            {
                if trim && c.is_whitespace() {
                    continue;
                }
                trim = false;
                if bytes.len() + c.len_utf8() > TAIL_BYTES {
                    return;
                }
                bytes.extend(c.encode_utf8(&mut [0; 4]).as_bytes().iter().rev());
            }
        }
    }
}
#[cfg(test)]
mod tests;
