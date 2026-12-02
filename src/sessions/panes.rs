//! A session's panes: each its own terminal, laid out in splits.

use std::path::PathBuf;

use gpui::{Entity, EntityId, Subscription};
pub use loomterm_daemon::layout::{Axis, Toward};

pub type Layout = loomterm_daemon::layout::Layout<EntityId>;

use crate::term::TerminalView;

/// A terminal inside a session, with what its program reports.
pub struct Pane {
    pub terminal: Entity<TerminalView>,
    /// The program's title; empty while it names none.
    pub title: String,
    /// The folder it reports, else the one it started in.
    pub folder: PathBuf,
    pub program: Program,
    /// Its shell has integration, or it reported a folder anyway.
    pub reports: bool,
    /// The host and folder a shell over ssh reports, while it lasts.
    pub there: Option<(String, PathBuf)>,
    pub _events: [Subscription; 2],
}

/// What a pane runs, so a split, duplicate or session here runs it again.
#[derive(Clone, Debug, Default)]
pub struct Program {
    /// Its path; empty for the login shell.
    pub shell: String,
    /// The arguments its profile or `-e` gave it.
    pub args: Vec<String>,
    /// It runs as `-e` wrote it, without integration.
    pub written: bool,
}

impl Pane {
    pub fn id(&self) -> EntityId {
        self.terminal.entity_id()
    }
}

#[cfg(test)]
mod tests;
