use std::{
    collections::{HashSet, VecDeque},
    fmt,
};

use anyhow::{Context as _, ensure};
use serde::{Deserialize, Serialize};

use super::{ImagePage, Surface, SurfaceChunk, SurfaceDelta, SurfaceHeader};

const RETAINED_SURFACES: usize = 4;
const RETAINED_BYTES: usize = 320 * 1024 * 1024;

#[derive(Debug)]
pub struct StaleCapture;

impl fmt::Display for StaleCapture {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("terminal surface capture expired")
    }
}

impl std::error::Error for StaleCapture {}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SurfaceUpdate {
    Current { revision: u64 },
    Snapshot { header: SurfaceHeader },
    Delta { delta: SurfaceDelta },
}

/// One immutable capture per visible Terminal and a small LRU of hidden Terminals.
#[derive(Default)]
pub struct Publisher {
    captures: VecDeque<(String, Surface, usize)>,
    revision: u64,
    focused: Option<String>,
    visible: HashSet<String>,
}

impl Publisher {
    pub(crate) fn focus(&mut self, terminal: Option<String>) {
        self.focused = terminal;
        self.trim(0, 0);
    }

    pub(crate) fn set_visible(&mut self, terminals: impl IntoIterator<Item = String>) {
        self.visible.clear();
        self.visible.extend(terminals);
        self.trim(0, 0);
    }

    /// Publish after releasing the Term lock. Revisions belong to this Publisher.
    pub fn publish(
        &mut self,
        terminal: &str,
        since: Option<u64>,
        mut capture: Surface,
    ) -> anyhow::Result<SurfaceUpdate> {
        let position = self.position(terminal);
        if let Some(index) = position {
            let (_, previous, _) = &self.captures[index];
            capture.header.revision = previous.header.revision;
            if capture == *previous {
                let revision = previous.header.revision;
                let update = if since == Some(revision) {
                    SurfaceUpdate::Current { revision }
                } else {
                    SurfaceUpdate::Snapshot {
                        header: capture.header,
                    }
                };
                self.touch(index);
                return Ok(update);
            }
        }

        let revision = self
            .revision
            .checked_add(1)
            .context("terminal surface revisions exhausted")?;
        capture.header.revision = revision;
        let bytes = capture_budget(&capture);
        // Reject before changing the previous capture. An outstanding page request
        // for a visible Terminal remains valid even when its replacement cannot fit.
        let pinned: usize = self
            .captures
            .iter()
            .filter(|(id, _, _)| id != terminal && self.protected(id))
            .map(|(_, _, bytes)| bytes)
            .sum();
        ensure!(
            bytes <= RETAINED_BYTES.saturating_sub(pinned),
            "visible Terminal captures exceed the Surface memory budget"
        );
        let previous = position.and_then(|index| self.captures.remove(index));
        let delta = previous
            .as_ref()
            .filter(|(_, snapshot, _)| since == Some(snapshot.header.revision))
            .and_then(|(_, snapshot, _)| capture.delta(snapshot));
        let update = match delta {
            Some(delta) => SurfaceUpdate::Delta { delta },
            None => SurfaceUpdate::Snapshot {
                header: capture.header.clone(),
            },
        };
        self.trim(usize::from(!self.protected(terminal)), bytes);
        let id = previous.map_or_else(|| terminal.to_owned(), |(id, _, _)| id);
        self.captures.push_back((id, capture, bytes));
        self.revision = revision;
        Ok(update)
    }

    /// For a row request, `start` is its first column. The returned offsets are absolute.
    pub fn page(
        &mut self,
        terminal: &str,
        revision: u64,
        start: usize,
        row: Option<usize>,
    ) -> anyhow::Result<SurfaceChunk> {
        let index = self.position(terminal).ok_or(StaleCapture)?;
        let (_, snapshot, _) = &self.captures[index];
        ensure!(snapshot.header.revision == revision, StaleCapture);
        let chunk = match row {
            Some(row) => snapshot.row_chunk(row, start)?,
            None => snapshot.chunk(start)?,
        };
        self.touch(index);
        Ok(chunk)
    }

    pub fn cached(&mut self, terminal: &str, since: Option<u64>) -> anyhow::Result<SurfaceUpdate> {
        let index = self.position(terminal).ok_or(StaleCapture)?;
        let header = &self.captures[index].1.header;
        let update = if since == Some(header.revision) {
            SurfaceUpdate::Current {
                revision: header.revision,
            }
        } else {
            SurfaceUpdate::Snapshot {
                header: header.clone(),
            }
        };
        self.touch(index);
        Ok(update)
    }

    pub fn image_page(
        &self,
        terminal: &str,
        revision: u64,
        version: u64,
        offset: usize,
    ) -> anyhow::Result<ImagePage> {
        let index = self.position(terminal).ok_or(StaleCapture)?;
        let surface = &self.captures[index].1;
        ensure!(
            surface.header.revision >= revision && surface.pixels.contains_key(&version),
            StaleCapture
        );
        ImagePage::encode(&surface.pixels, version, offset)
    }

    fn position(&self, terminal: &str) -> Option<usize> {
        self.captures.iter().position(|(id, _, _)| id == terminal)
    }

    fn protected(&self, id: &str) -> bool {
        self.visible.contains(id) || self.focused.as_deref() == Some(id)
    }

    fn trim(&mut self, incoming_hidden: usize, incoming_bytes: usize) {
        let mut hidden = incoming_hidden;
        let mut total = incoming_bytes;
        for (id, _, bytes) in &self.captures {
            hidden += usize::from(!self.protected(id));
            total += bytes;
        }
        let visible = &self.visible;
        let focused = self.focused.as_deref();
        self.captures.retain(|(id, _, bytes)| {
            if (hidden > RETAINED_SURFACES || total > RETAINED_BYTES)
                && !visible.contains(id)
                && focused != Some(id.as_str())
            {
                total -= bytes;
                hidden -= 1;
                false
            } else {
                true
            }
        });
    }

    fn touch(&mut self, index: usize) {
        if index + 1 < self.captures.len() {
            let entry = self
                .captures
                .remove(index)
                .expect("validated capture index");
            self.captures.push_back(entry);
        }
    }
}

fn capture_budget(capture: &Surface) -> usize {
    // Charge the bounded allowance for dynamic cell extras to avoid another walk
    // through all cells. Each pixel allocation is keyed once per surface version.
    let header = &capture.header;
    std::mem::size_of::<Surface>()
        + capture.cells.capacity() * std::mem::size_of::<super::SurfaceCell>()
        + super::MAX_SURFACE_EXTRA.min(capture.cells.len() * super::MAX_CELL_EXTRA)
        + header.color_overrides.capacity() * std::mem::size_of::<(usize, [u8; 3])>()
        + header.images.capacity() * std::mem::size_of::<super::ImagePlacement>()
        + header.search.as_ref().map_or(0, |search| {
            std::mem::size_of::<super::SurfaceSearch>()
                + search.query.capacity()
                + search.matches.capacity() * std::mem::size_of::<super::SurfaceMatch>()
        })
        + capture
            .pixels
            .values()
            .map(|pixels| pixels.capacity())
            .sum::<usize>()
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::{
        event::VoidListener,
        term::{Config, Term, test::TermSize},
        vte::ansi::Processor,
    };

    use super::*;

    fn view(bytes: &[u8]) -> Surface {
        let mut term = Term::new(Config::default(), &TermSize::new(12, 3), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, bytes);
        Surface::capture(&term, 0).unwrap()
    }

    fn snapshot(update: SurfaceUpdate) -> u64 {
        let SurfaceUpdate::Snapshot { header } = update else {
            panic!("{update:?}")
        };
        header.revision
    }

    #[test]
    fn revisions_and_pages_are_scoped_to_the_capture_and_terminal() {
        let mut publisher = Publisher::default();
        let first = snapshot(publisher.publish("a", None, view(b"old")).unwrap());
        let other = snapshot(publisher.publish("b", Some(first), view(b"old")).unwrap());
        assert_ne!(first, other);
        assert!(publisher.page("b", first, 0, None).is_err());
        assert_eq!(
            publisher.page("a", first, 0, None).unwrap().cells[0].glyph,
            'o'
        );
        assert_eq!(
            publisher.publish("a", Some(first), view(b"old")).unwrap(),
            SurfaceUpdate::Current { revision: first },
        );
        let SurfaceUpdate::Delta { delta } =
            publisher.publish("a", Some(first), view(b"new")).unwrap()
        else {
            panic!("expected a row patch")
        };
        assert_eq!(delta.rows, [0]);
        assert_eq!(delta.base_revision, first);
        assert!(publisher.page("a", first, 0, None).is_err());
        assert_eq!(
            publisher
                .page("a", delta.header.revision, 0, Some(0))
                .unwrap()
                .cells[0]
                .glyph,
            'n'
        );
        assert_eq!(
            snapshot(publisher.publish("a", Some(first), view(b"new")).unwrap()),
            delta.header.revision
        );
    }

    #[test]
    fn captures_are_bounded_and_expired_pages_never_reappear() {
        let mut publisher = Publisher::default();
        let first = snapshot(publisher.publish("a", None, view(b"a")).unwrap());
        let second = snapshot(publisher.publish("b", None, view(b"b")).unwrap());
        for index in 2..RETAINED_SURFACES {
            publisher
                .publish(&index.to_string(), None, view(b"x"))
                .unwrap();
        }
        publisher.page("a", first, 0, None).unwrap();
        publisher.publish("extra", None, view(b"x")).unwrap();
        assert_eq!(publisher.captures.len(), RETAINED_SURFACES);
        assert!(publisher.page("b", second, 0, None).is_err());
        assert!(publisher.page("a", first, 0, None).is_ok());
        assert_eq!(
            publisher.cached("a", Some(first)).unwrap(),
            SurfaceUpdate::Current { revision: first }
        );
        let replacement = snapshot(publisher.publish("a", None, view(b"new")).unwrap());
        assert!(replacement > first);
        assert!(publisher.page("a", first, 0, None).is_err());
    }

    #[test]
    fn six_visible_captures_keep_their_text_and_image_pages_across_focus_changes() {
        use std::sync::Arc;
        let mut publisher = Publisher::default();
        let visible: Vec<_> = (0..6).map(|i| format!("visible-{i}")).collect();
        publisher.set_visible(visible.clone());
        let mut revisions = Vec::new();
        for (i, id) in visible.iter().enumerate() {
            let mut capture = view(b"pane");
            capture.pixels.insert(1, Arc::new(vec![i as u8; 4]));
            revisions.push(snapshot(publisher.publish(id, None, capture).unwrap()));
        }
        for i in 0..8 {
            publisher.focus(Some(visible[i % visible.len()].clone()));
            publisher
                .publish(&format!("hidden-{i}"), None, view(b"h"))
                .unwrap();
        }
        assert_eq!(publisher.captures.len(), visible.len() + RETAINED_SURFACES);
        let image = super::super::ImageRef {
            version: 1,
            animation: None,
            width: 1,
            height: 1,
        };
        for (i, (id, revision)) in visible.iter().zip(revisions).enumerate() {
            assert_eq!(
                publisher.page(id, revision, 0, Some(0)).unwrap().cells[0].glyph,
                'p'
            );
            let page = publisher.image_page(id, revision, 1, 0).unwrap();
            assert_eq!(page.decode(image, 0).unwrap(), vec![i as u8; 4]);
        }
        // Detach removes both kinds of interest and immediately trims cold captures.
        publisher.focus(None);
        publisher.set_visible([]);
        assert_eq!(publisher.captures.len(), RETAINED_SURFACES);
    }

    #[test]
    fn budget_rejection_preserves_previous_visible_revision_and_pages() {
        let mut publisher = Publisher::default();
        publisher.set_visible(["a".to_owned(), "b".to_owned()]);
        publisher.publish("a", None, view(b"pinned")).unwrap();
        let previous = snapshot(publisher.publish("b", None, view(b"old")).unwrap());
        // Fill the accounting allowance without allocating hundreds of MiB in a unit test.
        publisher.captures[0].2 = RETAINED_BYTES - capture_budget(&view(b"old"));
        let mut next = view(b"new");
        next.pixels.insert(7, std::sync::Arc::new(vec![1; 4096]));
        assert!(publisher.publish("b", Some(previous), next).is_err());
        assert_eq!(publisher.revision, previous);
        assert_eq!(
            publisher.page("b", previous, 0, None).unwrap().cells[0].glyph,
            'o'
        );
        publisher.set_visible(["b".to_owned()]);
        let changed = snapshot(publisher.publish("b", None, view(b"new")).unwrap());
        assert!(changed > previous);
    }
}
