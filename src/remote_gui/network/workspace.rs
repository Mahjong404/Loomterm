use anyhow::{bail, ensure};
use loomterm_daemon::{
    Client,
    protocol::{Config, Palette, Reply, Request, TerminalState, WORKSPACE_CHANGED},
    workspace::WorkspacePage,
};

const MAX_TABS: usize = 64;

pub(super) struct DefaultsSync {
    pub(super) config: Option<Config>,
    pub(super) palette: Option<Palette>,
    next: Option<u64>,
    pending: std::vec::IntoIter<String>,
}

impl DefaultsSync {
    pub(super) fn new(config: Option<Config>, palette: Option<Palette>) -> Self {
        Self {
            config,
            palette,
            next: Some(0),
            pending: Vec::new().into_iter(),
        }
    }

    // One RPC per step so the control loop can check input and lease renewal between calls.
    pub(super) fn step(&mut self, client: &Client) -> bool {
        if let Some(terminal) = self.pending.next() {
            if let Err(error) = super::request(
                client,
                Request::Configure {
                    terminal,
                    config: self.config,
                    palette: self.palette,
                },
            ) {
                log::debug!("Workspace Terminal configuration: {error:#}");
            }
            return true;
        }
        let Some(after) = self.next else {
            return false;
        };
        match super::list_terminal_page(client, after) {
            Ok((terminals, next)) => {
                self.next = next;
                self.pending = terminals
                    .into_iter()
                    .filter(|status| matches!(status.state, TerminalState::Running))
                    .map(|status| status.terminal)
                    .collect::<Vec<_>>()
                    .into_iter();
                true
            }
            Err(error) => {
                log::debug!("Workspace Terminal defaults could not be synchronized: {error:#}");
                false
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Edits {
    local: Option<std::ops::RangeInclusive<u64>>,
}

impl Edits {
    pub(super) fn expected(&self, displayed: u64) -> u64 {
        self.local
            .as_ref()
            .filter(|range| range.contains(&displayed))
            .map_or(displayed, |range| *range.end())
    }

    pub(super) fn applied(&mut self, displayed: u64, expected: u64, applied: u64) {
        if expected.checked_add(1) == Some(applied) {
            let first = self
                .local
                .as_ref()
                .filter(|range| range.contains(&displayed) && *range.end() == expected)
                .map_or(displayed, |range| *range.start());
            self.local = Some(first..=applied);
        } else {
            self.local = None;
        }
    }
}

#[derive(Default)]
pub(super) struct Reader {
    revision: Option<u64>,
    pages: Vec<WorkspacePage>,
}

pub(super) enum Progress {
    Pending,
    Current,
    Ready(Vec<WorkspacePage>),
}

impl Reader {
    pub(super) fn step(&mut self, client: &Client, instance: &str) -> anyhow::Result<Progress> {
        let progress = self.read_page(client, instance);
        if progress.is_err() {
            self.pages.clear();
        }
        progress
    }

    fn read_page(&mut self, client: &Client, instance: &str) -> anyhow::Result<Progress> {
        let offset = self.pages.len();
        let first = self.pages.first();
        let Some(next) = page(client, instance, offset, first.map(|page| page.revision))? else {
            self.pages.clear();
            return Ok(Progress::Pending);
        };
        if offset == 0 && self.revision == Some(next.revision) {
            return Ok(Progress::Current);
        }
        ensure!(
            next.count <= MAX_TABS
                && next.tab.is_some() == (next.count > 0)
                && first.is_none_or(|first| {
                    next.revision == first.revision && next.count == first.count
                }),
            "Invalid Daemon workspace page"
        );
        let revision = next.revision;
        let count = next.count;
        self.pages.push(next);
        if self.pages.len() < count {
            return Ok(Progress::Pending);
        }
        self.revision = Some(revision);
        Ok(Progress::Ready(std::mem::take(&mut self.pages)))
    }
}

fn page(
    client: &Client,
    instance: &str,
    offset: usize,
    revision: Option<u64>,
) -> anyhow::Result<Option<WorkspacePage>> {
    let response = client.request(Request::Workspace {
        offset,
        revision,
        instance: revision.map(|_| instance.to_owned()),
    })?;
    ensure!(
        response.instance.id == instance,
        "Loomterm Daemon restarted"
    );
    match response.reply {
        Reply::Workspace { page } => Ok(Some(*page)),
        Reply::Error {
            code: WORKSPACE_CHANGED,
            ..
        } if offset > 0 => Ok(None),
        Reply::Error { message, .. } => bail!("{message}"),
        _ => bail!("unexpected Daemon workspace response"),
    }
}

#[cfg(test)]
mod tests {
    use super::Edits;

    #[test]
    fn only_rebases_across_locally_acknowledged_revisions() {
        let mut edits = Edits::default();
        assert_eq!(edits.expected(5), 5);
        edits.applied(5, 5, 6);
        assert_eq!(edits.expected(5), 6);
        assert_eq!(edits.expected(4), 4);
        edits.applied(5, 6, 7);
        assert_eq!(edits.expected(5), 7);
        assert_eq!(edits.expected(6), 7);
        edits.applied(6, 7, 8);
        assert_eq!(edits.expected(5), 8);
        assert_eq!(edits.expected(9), 9);
        edits.applied(9, 9, 10);
        assert_eq!(edits.expected(7), 7);
        assert_eq!(edits.expected(9), 10);
    }
}
