//! Assembles a remote terminal viewport for the native renderer.

use std::{fmt, ops::Range, time::Instant};

use alacritty_terminal::term::{TermMode, cell::Cell};
use anyhow::{Context, bail, ensure};

use crate::{
    REQUEST_TIME,
    client::Client,
    protocol::{Reply, Request, Response, SURFACE_EXPIRED},
    surface::{MAX_SURFACE_EXTRA, SurfaceDelta, SurfaceHeader, SurfaceUpdate},
};

/// The last complete viewport fetched for a Terminal.
#[derive(Default)]
pub struct RemoteSurface {
    frame: Option<Frame>,
}

struct Frame {
    terminal: String,
    header: SurfaceHeader,
    cells: Vec<Cell>,
    row_extra: Vec<usize>,
    extra: usize,
}

impl RemoteSurface {
    pub fn header(&self) -> Option<&SurfaceHeader> {
        self.frame.as_ref().map(|frame| &frame.header)
    }

    pub fn cells(&self) -> Option<&[Cell]> {
        self.frame.as_ref().map(|frame| frame.cells.as_slice())
    }

    /// Returns whether a complete new frame was applied. On failure, the previous frame is retained.
    pub fn refresh(&mut self, client: &Client, terminal: &str) -> anyhow::Result<bool> {
        self.refresh_while(client, terminal, || true)
    }

    /// Cancels between pages without publishing an incomplete viewport.
    pub fn refresh_while(
        &mut self,
        client: &Client,
        terminal: &str,
        active: impl Fn() -> bool,
    ) -> anyhow::Result<bool> {
        let deadline = Instant::now() + 4 * REQUEST_TIME;
        self.refresh_with(terminal, |request| {
            ensure!(active(), "surface request cancelled");
            let deadline = deadline.min(Instant::now() + REQUEST_TIME);
            client
                .exchange(request, deadline)
                .context("request terminal surface")
        })
    }

    fn refresh_with<F>(&mut self, terminal: &str, mut request: F) -> anyhow::Result<bool>
    where
        F: FnMut(Request) -> anyhow::Result<Response>,
    {
        let (instance, terminal_number) =
            terminal.split_once(':').context("invalid Terminal ID")?;
        ensure!(
            !instance.is_empty() && terminal_number.parse::<u64>().is_ok_and(|id| id > 0),
            "invalid Terminal ID"
        );
        let since = self
            .frame
            .as_ref()
            .filter(|frame| frame.terminal == terminal)
            .map(|frame| frame.header.revision);
        let mut stream = Fetch {
            terminal,
            instance,
            request: &mut request,
        };
        match self.apply(&mut stream, since) {
            Err(error) if error.is::<ExpiredCapture>() => self.apply(&mut stream, None),
            result => result,
        }
    }

    fn apply<F>(&mut self, stream: &mut Fetch<'_, F>, since: Option<u64>) -> anyhow::Result<bool>
    where
        F: FnMut(Request) -> anyhow::Result<Response>,
    {
        let response = stream.call(Request::Surface {
            terminal: stream.terminal.into(),
            since,
        })?;
        let Reply::Surface { update } = response else {
            bail!("unexpected terminal surface response");
        };
        match update {
            SurfaceUpdate::Current { revision } => {
                ensure!(
                    since == Some(revision),
                    "unexpected current surface revision"
                );
                Ok(false)
            }
            SurfaceUpdate::Snapshot { header } => {
                let count = validate_header(&header)?;
                if let Some(previous) = self
                    .frame
                    .as_ref()
                    .filter(|frame| frame.terminal == stream.terminal)
                {
                    ensure!(
                        previous.header.revision <= header.revision,
                        "surface revision moved backwards"
                    );
                }
                let mut cells = Vec::with_capacity(count);
                let mut row_extra = vec![0; header.lines];
                let mut remaining = MAX_SURFACE_EXTRA;
                stream.cells(
                    header.revision,
                    None,
                    0..count,
                    &mut remaining,
                    |cell, extra| {
                        row_extra[cells.len() / header.columns] += extra;
                        cells.push(cell);
                    },
                )?;
                self.frame = Some(Frame {
                    terminal: stream.terminal.into(),
                    header,
                    cells,
                    row_extra,
                    extra: MAX_SURFACE_EXTRA - remaining,
                });
                Ok(true)
            }
            SurfaceUpdate::Delta { delta } => {
                ensure!(
                    since == Some(delta.base_revision),
                    "unexpected surface delta base"
                );
                let frame = self.frame.as_mut().context("missing surface delta base")?;
                frame.patch(stream, delta)?;
                Ok(true)
            }
        }
    }
}

impl Frame {
    fn patch<F>(&mut self, stream: &mut Fetch<'_, F>, delta: SurfaceDelta) -> anyhow::Result<()>
    where
        F: FnMut(Request) -> anyhow::Result<Response>,
    {
        let SurfaceDelta { header, rows, .. } = delta;
        validate_header(&header)?;
        ensure!(
            header.revision > self.header.revision
                && header.columns == self.header.columns
                && header.lines == self.header.lines
                && header.display_offset == self.header.display_offset
                && (header.modes ^ self.header.modes) & TermMode::ALT_SCREEN.bits() == 0,
            "surface delta does not match its previous viewport"
        );
        ensure!(
            rows.last().is_none_or(|&row| row < header.lines)
                && rows.windows(2).all(|pair| pair[0] < pair[1]),
            "invalid surface delta row list"
        );
        let removed_extra: usize = rows.iter().map(|&row| self.row_extra[row]).sum();
        let mut remaining = MAX_SURFACE_EXTRA - (self.extra - removed_extra);
        let mut patches = Vec::with_capacity(rows.len());
        for row in rows {
            let start = row * header.columns;
            let range = start..start + header.columns;
            let mut cells = Vec::with_capacity(header.columns);
            let before = remaining;
            stream.cells(
                header.revision,
                Some(row),
                range.clone(),
                &mut remaining,
                |cell, _| {
                    cells.push(cell);
                },
            )?;
            patches.push((row, range, cells, before - remaining));
        }
        for (row, range, cells, extra) in patches {
            for (destination, cell) in self.cells[range].iter_mut().zip(cells) {
                *destination = cell;
            }
            self.row_extra[row] = extra;
        }
        self.extra = MAX_SURFACE_EXTRA - remaining;
        self.header = header;
        Ok(())
    }
}

fn validate_header(header: &SurfaceHeader) -> anyhow::Result<usize> {
    ensure!(header.revision > 0, "invalid terminal surface revision");
    TermMode::from_bits(header.modes).context("invalid terminal surface modes")?;
    header.colors()?;
    header.viewport_cell_count()
}

struct Fetch<'a, F> {
    terminal: &'a str,
    instance: &'a str,
    request: &'a mut F,
}

impl<F> Fetch<'_, F>
where
    F: FnMut(Request) -> anyhow::Result<Response>,
{
    fn call(&mut self, request: Request) -> anyhow::Result<Reply> {
        let response = (self.request)(request)?;
        ensure!(
            response.instance.id == self.instance,
            "terminal surface belongs to a different Daemon instance"
        );
        if let Reply::Error { code, message } = response.reply {
            if code == SURFACE_EXPIRED {
                return Err(ExpiredCapture.into());
            }
            bail!("terminal surface request failed ({code}): {message}");
        }
        Ok(response.reply)
    }

    fn cells(
        &mut self,
        revision: u64,
        row: Option<usize>,
        range: Range<usize>,
        remaining_extra: &mut usize,
        mut collect: impl FnMut(Cell, usize),
    ) -> anyhow::Result<()> {
        let mut position = range.start;
        while position < range.end {
            // Replies use absolute positions; a row request starts at a column in its row.
            let start = if row.is_some() {
                position - range.start
            } else {
                position
            };
            let reply = self.call(Request::SurfacePage {
                terminal: self.terminal.into(),
                revision,
                start,
                row,
            })?;
            let Reply::SurfacePage { page } = reply else {
                bail!("unexpected terminal surface page response");
            };
            ensure!(
                page.revision == revision
                    && page.start == position
                    && !page.cells.is_empty()
                    && page.cells.len() <= range.end - position,
                "invalid terminal surface page range or revision"
            );
            position += page.cells.len();
            ensure!(
                page.next == (position < range.end).then_some(position),
                "invalid terminal surface page continuation"
            );
            for cell in page.cells {
                let extra = cell.extra_size();
                *remaining_extra = remaining_extra
                    .checked_sub(extra)
                    .context("terminal surface exceeds its extra data budget")?;
                collect(cell.to_cell()?, extra);
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
struct ExpiredCapture;

impl fmt::Display for ExpiredCapture {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("terminal surface capture expired")
    }
}

impl std::error::Error for ExpiredCapture {}

#[cfg(test)]
mod tests {
    use alacritty_terminal::{
        event::VoidListener,
        term::{Config, Term, test::TermSize},
        vte::ansi::Processor,
    };

    use super::*;
    use crate::{protocol::Instance, surface::Surface};

    const TERMINAL: &str = "daemon:1";

    fn view(revision: u64, columns: usize, bytes: &[u8]) -> Surface {
        let mut term = Term::new(Config::default(), &TermSize::new(columns, 3), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, bytes);
        Surface::capture(&term, revision).unwrap()
    }

    fn response(reply: Reply) -> Response {
        Response {
            instance: Instance {
                id: "daemon".into(),
                pid: 1,
                lifecycle: crate::protocol::Lifecycle::HostManaged,
            },
            reply,
        }
    }

    fn snapshot(surface: &Surface) -> Response {
        response(Reply::Surface {
            update: SurfaceUpdate::Snapshot {
                header: surface.header.clone(),
            },
        })
    }

    fn assert_surface(remote: &RemoteSurface, expected: &Surface) {
        assert_eq!(remote.header(), Some(&expected.header));
        assert_eq!(
            remote.cells().unwrap(),
            expected
                .header
                .decode_cells(expected.cells())
                .unwrap()
                .as_slice()
        );
    }

    #[test]
    fn expired_capture_retries_a_complete_snapshot_once() {
        let initial = view(1, 512, b"initial");
        let new = view(2, 512, b"replacement");
        let mut remote = RemoteSurface::default();
        let mut capture = 0;
        let mut pages = 0;
        let changed = remote
            .refresh_with(TERMINAL, |request| {
                Ok(match request {
                    Request::Surface { terminal, since } => {
                        assert_eq!(terminal, TERMINAL);
                        assert_eq!(since, None);
                        capture += 1;
                        snapshot(if capture == 1 { &initial } else { &new })
                    }
                    Request::SurfacePage {
                        revision,
                        start,
                        row,
                        ..
                    } => {
                        assert_eq!(row, None);
                        pages += 1;
                        if revision == 1 && start != 0 {
                            response(Reply::Error {
                                code: SURFACE_EXPIRED,
                                message: "capture expired".into(),
                            })
                        } else {
                            let view = if revision == 1 { &initial } else { &new };
                            response(Reply::SurfacePage {
                                page: view.chunk(start)?,
                            })
                        }
                    }
                    request => panic!("unexpected request: {request:?}"),
                })
            })
            .unwrap();
        assert!(changed);
        assert_eq!(capture, 2);
        assert_eq!(pages, 4);
        assert_surface(&remote, &new);

        let mut attempts = 0;
        let error = remote
            .refresh_with(TERMINAL, |request| {
                assert!(matches!(request, Request::Surface { .. }));
                attempts += 1;
                Ok(response(Reply::Error {
                    code: SURFACE_EXPIRED,
                    message: "capture expired".into(),
                }))
            })
            .unwrap_err();
        assert!(error.is::<ExpiredCapture>());
        assert_eq!(attempts, 2);
        assert_surface(&remote, &new);
    }

    #[test]
    fn a_delta_only_replaces_rows_after_every_page_matches() {
        let initial = view(1, 8, b"old\r\nrow");
        let new = view(2, 8, b"new\r\nrow!");
        let mut remote = RemoteSurface::default();
        let changed = remote
            .refresh_with(TERMINAL, |request| {
                Ok(match request {
                    Request::Surface { since: None, .. } => snapshot(&initial),
                    Request::SurfacePage {
                        revision: 1,
                        start: 0,
                        row: None,
                        ..
                    } => response(Reply::SurfacePage {
                        page: initial.chunk(0)?,
                    }),
                    request => panic!("unexpected request: {request:?}"),
                })
            })
            .unwrap();
        assert!(changed);

        for corrupt in [Some("continuation"), Some("instance"), None] {
            let result = remote.refresh_with(TERMINAL, |request| {
                Ok(match request {
                    Request::Surface { since: Some(1), .. } => {
                        let delta = new.delta(&initial).unwrap();
                        assert_eq!(delta.rows, [0, 1]);
                        response(Reply::Surface {
                            update: SurfaceUpdate::Delta { delta },
                        })
                    }
                    Request::SurfacePage {
                        revision: 2,
                        start: 0,
                        row: Some(row),
                        ..
                    } => {
                        let mut page = new.row_chunk(row, 0)?;
                        if row == 1 && corrupt == Some("continuation") {
                            page.next = Some(page.start);
                        }
                        let mut result = response(Reply::SurfacePage { page });
                        if row == 1 && corrupt == Some("instance") {
                            result.instance.id = "other-daemon".into();
                        }
                        result
                    }
                    request => panic!("unexpected request: {request:?}"),
                })
            });
            if corrupt.is_some() {
                assert!(result.is_err());
                assert_surface(&remote, &initial);
            } else {
                assert!(result.unwrap());
                assert_surface(&remote, &new);
            }
        }

        let changed = remote
            .refresh_with(TERMINAL, |request| {
                assert!(matches!(request, Request::Surface { since: Some(2), .. }));
                Ok(response(Reply::Surface {
                    update: SurfaceUpdate::Current { revision: 2 },
                }))
            })
            .unwrap();
        assert!(!changed);
    }
}
