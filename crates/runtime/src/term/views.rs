//! Read-only projections of one live, authoritative PTY. View navigation never
//! changes Grid::display_offset. The provider binds identities to views and
//! authorizes control requests before calling these methods.

mod input;
mod projection;
#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    io::{self, ErrorKind},
    ops::Range,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Line, Point},
    term::Change,
};

use super::{Pty, graphics::Shared};
pub use projection::{Modes, Placement, Snapshot};

const MAX_VIEWS: usize = 64;
const MAX_VIEW_ID: usize = 256;
const MAX_CELLS: usize = 256 * 1024;

#[derive(Default, Debug, Clone, Copy)]
enum Anchor {
    #[default]
    Tail,
    At(Point),
    Lost,
}

impl Anchor {
    fn offset(self) -> usize {
        match self {
            Self::At(point) => (-point.line.0.min(0)) as usize,
            Self::Tail | Self::Lost => 0,
        }
    }
}

#[derive(Default, Debug)]
struct View {
    anchor: Anchor,
    // A revision names the latest projection, not the current mode. Never pin
    // a stale pixel buffer after its terminal has replaced or evicted it.
    revision: Option<u64>,
    // A slow desktop can still be displaying an earlier frame of a streaming
    // application. Only wheel deltas survive these repaints, never clicks.
    wheel_revisions: [u64; 16],
    wheel_next: usize,
    mouse_epoch: u64,
    pixels: BTreeMap<u64, Weak<Vec<u8>>>,
}

impl View {
    fn projected(&mut self, revision: u64, mouse_epoch: u64) {
        if self.mouse_epoch != mouse_epoch {
            self.wheel_revisions.fill(0);
            self.mouse_epoch = mouse_epoch;
        }
        self.wheel_revisions[self.wheel_next] = revision;
        self.wheel_next = (self.wheel_next + 1) % self.wheel_revisions.len();
        self.revision = Some(revision);
    }

    fn invalidate(&mut self) {
        self.revision = None;
        self.wheel_revisions.fill(0);
        self.pixels.clear();
    }
}

#[derive(Default, Debug)]
pub(super) struct Observers {
    views: BTreeMap<String, View>,
    revision: u64,
    reflow: Vec<String>,
}

impl Observers {
    fn subscribe(&mut self, id: &str) -> io::Result<&mut View> {
        if id.is_empty() || id.len() > MAX_VIEW_ID {
            return Err(invalid("invalid view identifier"));
        }
        if self.views.len() >= MAX_VIEWS && !self.views.contains_key(id) {
            return Err(io::Error::new(ErrorKind::WouldBlock, "view limit reached"));
        }
        Ok(self.views.entry(id.to_owned()).or_default())
    }

    fn lookup(&self, id: &str) -> io::Result<&View> {
        self.views
            .get(id)
            .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "view not subscribed"))
    }

    pub(super) fn scrolled(&mut self, region: &Range<Line>, lines: i32, oldest: Line) {
        let history = region.start.0 == 0 && lines > 0;
        for view in self.views.values_mut() {
            let Anchor::At(mut point) = view.anchor else {
                continue;
            };
            if region.contains(&point.line) || (history && point.line.0 < 0) {
                point.line.0 -= lines;
                if point.line < oldest || (!history && !region.contains(&point.line)) {
                    view.anchor = Anchor::Lost;
                    view.invalidate();
                } else {
                    view.anchor = Anchor::At(point);
                }
            }
        }
    }

    pub(super) fn changed(&mut self, change: Change) {
        for view in self.views.values_mut() {
            if let Anchor::At(p) = view.anchor
                && match change {
                    Change::Screen => p.line.0 >= 0,
                    Change::History => p.line.0 < 0,
                    Change::Reset | Change::Alt(_) => true,
                }
            {
                view.anchor = Anchor::Lost;
            }
            view.invalidate();
        }
    }

    // The image store owns the prefix of the anchor list. A detach only
    // locks Graphics, so preserve IDs even if a view leaves during reflow.
    pub(super) fn append_anchors(&mut self, points: &mut Vec<Point>) {
        self.reflow.clear();
        for (id, view) in &self.views {
            if let Anchor::At(point) = view.anchor {
                self.reflow.push(id.clone());
                points.push(point);
            }
        }
    }

    pub(super) fn resized(&mut self, moved: &[Option<Point>]) -> usize {
        let placements = moved.len() - self.reflow.len();
        for (id, point) in self.reflow.drain(..).zip(&moved[placements..]) {
            if let Some(view) = self.views.get_mut(&id) {
                view.anchor = point.map_or(Anchor::Lost, Anchor::At);
            }
        }
        for view in self.views.values_mut() {
            view.invalidate();
        }
        placements
    }
}

/// Keep one per PTY. Terminal and graphics locks are always taken in that order.
/// No socket write, platform resize or client acknowledgement holds either lock.
pub struct Views {
    shared: Arc<Mutex<Shared>>,
    pending: Arc<AtomicBool>,
}

impl Views {
    pub fn new(pty: &Pty) -> Self {
        Self {
            shared: Arc::clone(&pty.graphics),
            pending: Arc::default(),
        }
    }

    fn check(&self, pty: &Pty) -> io::Result<()> {
        if !Arc::ptr_eq(&self.shared, &pty.graphics) {
            return Err(invalid("view belongs to another terminal"));
        }
        if self.pending.load(Ordering::Acquire) {
            return Err(io::Error::new(
                ErrorKind::WouldBlock,
                "terminal resize pending",
            ));
        }
        Ok(())
    }

    pub fn remove(&self, id: &str) {
        self.shared
            .lock()
            .expect("graphics")
            .observers
            .views
            .remove(id);
    }

    /// Positive deltas move into history. Zero explicitly resumes following.
    pub fn scroll(&self, pty: &Pty, id: &str, delta: i32) -> io::Result<()> {
        self.check(pty)?;
        let term = pty.term.lock();
        let mut graphics = pty.graphics();
        let view = graphics.observers.subscribe(id)?;
        let offset = if delta == 0 {
            0
        } else {
            view.anchor
                .offset()
                .saturating_add_signed(delta as isize)
                .min(term.history_size())
        };
        view.anchor = if offset == 0 {
            Anchor::Tail
        } else {
            Anchor::At(Point::new(Line(-(offset as i32)), Column(0)))
        };
        view.invalidate();
        Ok(())
    }

    /// Sets the view scroll anchor to an exact history line offset from the live tail.
    pub fn scroll_absolute(&self, pty: &Pty, id: &str, offset: usize) -> io::Result<()> {
        self.check(pty)?;
        let term = pty.term.lock();
        let mut graphics = pty.graphics();
        let view = graphics.observers.subscribe(id)?;
        let clamped = offset.min(term.history_size());
        view.anchor = if clamped == 0 {
            Anchor::Tail
        } else {
            Anchor::At(Point::new(Line(-(clamped as i32)), Column(0)))
        };
        view.invalidate();
        Ok(())
    }

    /// Returns one immutable raw RGBA lease for transport outside all locks.
    pub fn image(
        &self,
        pty: &Pty,
        id: &str,
        revision: u64,
        version: u64,
    ) -> io::Result<Arc<Vec<u8>>> {
        self.check(pty)?;
        let graphics = pty.graphics();
        let view = graphics.observers.lookup(id)?;
        if view.revision != Some(revision) {
            return Err(invalid("stale image revision"));
        }
        view.pixels
            .get(&version)
            .and_then(Weak::upgrade)
            .ok_or_else(|| {
                io::Error::new(ErrorKind::NotFound, "image unavailable; refresh viewport")
            })
    }

    pub fn resize(&self, pty: &mut Pty, id: &str, columns: u16, lines: u16) -> io::Result<()> {
        self.resize_checked(pty, id, columns, lines, None)
    }

    pub fn resize_with_check(
        &self,
        pty: &Pty,
        id: &str,
        columns: u16,
        lines: u16,
        check: super::pty::CommitCheck,
    ) -> io::Result<()> {
        self.resize_checked(pty, id, columns, lines, Some(check))
    }

    fn resize_checked(
        &self,
        pty: &Pty,
        id: &str,
        columns: u16,
        lines: u16,
        check: Option<super::pty::CommitCheck>,
    ) -> io::Result<()> {
        self.check(pty)?;
        pty.graphics().observers.lookup(id)?;
        if columns < 2 || lines == 0 || usize::from(columns) * usize::from(lines) > MAX_CELLS {
            return Err(invalid("invalid terminal dimensions"));
        }
        pty.resize_confirmed(columns, lines, &self.pending, check)
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message)
}
