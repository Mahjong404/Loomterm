//! SSH route of the native TerminalView's PTY.

use loomterm_runtime::term::ssh::Probe;

use super::TerminalView;

impl TerminalView {
    pub fn reach(&self) -> anyhow::Result<Option<Vec<String>>> {
        Probe::new(&self.pty)?.resolve()
    }
}
