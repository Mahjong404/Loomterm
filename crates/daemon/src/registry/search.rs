use alacritty_terminal::{
    grid::Dimensions,
    index::{Boundary, Column, Direction, Line, Point},
    sync::FairMutex,
    term::{
        Term, TermMode,
        cell::Flags,
        search::{Match, RegexSearch},
    },
};
use anyhow::{Context, ensure};
use std::{sync::Arc, time::Instant};

use super::Registry;

pub(super) struct Search {
    query: String,
    last: Option<Match>,
}

pub(crate) struct Task {
    grid: Arc<FairMutex<Term<loomterm_runtime::term::Listener>>>,
    epoch: u64,
    state: Search,
    backwards: bool,
}

pub(crate) struct Found {
    epoch: u64,
    state: Search,
}

impl Registry {
    pub(crate) fn prepare_search(
        &self,
        id: &str,
        query: String,
        backwards: bool,
    ) -> anyhow::Result<Task> {
        ensure!(
            !query.is_empty() && query.len() <= 512,
            "Search requires 1 to 512 UTF-8 bytes"
        );
        let number = self.terminal_id(id)?;
        let terminal = self
            .terminals
            .get(&number)
            .context("Unknown active Terminal ID")?;
        ensure!(!terminal.stopping, "Terminal is stopping");
        let last = terminal
            .search
            .as_ref()
            .filter(|s| s.query == query)
            .and_then(|s| s.last.clone());
        Ok(Task {
            grid: terminal.pty.term.clone(),
            epoch: terminal.search_epoch,
            state: Search { query, last },
            backwards,
        })
    }

    pub(crate) fn finish_search(&mut self, id: &str, found: Found) -> anyhow::Result<bool> {
        let number = self.terminal_id(id)?;
        let terminal = self
            .terminals
            .get_mut(&number)
            .context("Terminal closed during search")?;
        ensure!(
            !terminal.stopping
                && found.epoch == terminal.search_epoch
                && !terminal
                    .activity
                    .pending
                    .load(std::sync::atomic::Ordering::Acquire),
            "Terminal changed during search"
        );
        let matched = found.state.last.is_some();
        if let Some(hit) = &found.state.last {
            let mut term = terminal.pty.term.lock();
            let point = *hit.start();
            ensure!(
                point == point.grid_clamp(&*term, Boundary::Grid),
                "Search result left the grid"
            );
            term.scroll_to_point(point);
            drop(term);
            terminal.activity.mark();
        }
        terminal.search = Some(found.state);
        Ok(matched)
    }
}

impl Task {
    pub(crate) fn run(mut self, deadline: Instant) -> anyhow::Result<Found> {
        let mut regex = literal_pattern(&self.state.query)?;
        let backwards = self.backwards;
        let term = self.grid.lock();
        let top = Line(-(term.grid().display_offset() as i32));
        let direction = if backwards {
            Direction::Left
        } else {
            Direction::Right
        };
        let origin = match (&self.state.last, backwards) {
            (Some(last), false) => {
                last.end()
                    .grid_clamp(&*term, Boundary::Grid)
                    .add(&*term, Boundary::None, 1)
            }
            (Some(last), true) => {
                last.start()
                    .grid_clamp(&*term, Boundary::Grid)
                    .sub(&*term, Boundary::None, 1)
            }
            (None, false) => Point::new(top, Column(0)),
            (None, true) => Point::new(top + term.screen_lines() - 1, term.last_column()),
        };
        drop(term);
        self.state.last = scan(
            &self.grid,
            &mut regex,
            self.state.query.chars().count(),
            origin,
            direction,
            deadline,
        )?;
        Ok(Found {
            epoch: self.epoch,
            state: self.state,
        })
    }
}

const PAGE_CELLS: usize = 8192;

fn scan<T>(
    grid: &FairMutex<Term<T>>,
    regex: &mut RegexSearch,
    characters: usize,
    origin: Point,
    direction: Direction,
    deadline: Instant,
) -> anyhow::Result<Option<Match>> {
    let shape = |term: &Term<T>| {
        (
            term.columns(),
            term.total_lines(),
            term.topmost_line(),
            term.mode().contains(TermMode::ALT_SCREEN),
        )
    };
    let term = grid.lock();
    let geometry = shape(&term);
    let origin = origin.grid_clamp(&*term, Boundary::Grid);
    let (columns, rows, top, _) = geometry;
    drop(term);
    let count = rows * columns;
    let forward = direction == Direction::Right;
    let index = |flat| if forward { flat } else { count - 1 - flat };
    let point = |i| {
        let flat: usize = index(i);
        Point::new(top + flat / columns, Column(flat % columns))
    };
    let start = index((origin.line.0 - top.0) as usize * columns + origin.column.0);
    for range in [start..count, 0..start] {
        for first in (range.start..range.end).step_by(PAGE_CELLS) {
            ensure!(
                Instant::now() < deadline,
                "Terminal search deadline expired"
            );
            let term = grid.lock();
            ensure!(
                shape(&term) == geometry,
                "Terminal geometry changed during search"
            );
            let primary_end = (first + PAGE_CELLS).min(range.end);
            // A single wide character can use a leading wrap spacer plus two cells.
            let mut end = (primary_end - 1 + characters * 3).min(count - 1);
            // Alacritty skips wide-character spacers while searching. Pick an inclusive
            // end the iterator actually visits so it cannot wrap past the page limit.
            while end + 1 < count {
                let p = point(end);
                let flags = term.grid()[p].flags;
                let skipped = if forward {
                    flags.intersects(Flags::WIDE_CHAR | Flags::LEADING_WIDE_CHAR_SPACER)
                } else {
                    flags.contains(Flags::WIDE_CHAR_SPACER)
                        || (flags.contains(Flags::WIDE_CHAR)
                            && p.column == Column(0)
                            && p.line > top
                            && term.grid()[p.sub(&*term, Boundary::Grid, 1)]
                                .flags
                                .contains(Flags::LEADING_WIDE_CHAR_SPACER))
                };
                if !skipped {
                    break;
                }
                end += 1;
            }
            let mut cursor = first;
            while cursor < primary_end {
                let result = if forward {
                    term.regex_search_right(regex, point(cursor), point(end))
                } else {
                    term.regex_search_left(regex, point(cursor), point(end))
                };
                let Some(hit) = result else { break };
                let near = if forward { hit.start() } else { hit.end() };
                let i = index((near.line.0 - top.0) as usize * columns + near.column.0);
                if (first..primary_end).contains(&i) {
                    return Ok(Some(hit));
                }
                if i >= primary_end {
                    break;
                }
                let far = if forward { hit.end() } else { hit.start() };
                cursor = (cursor + 1)
                    .max(index((far.line.0 - top.0) as usize * columns + far.column.0) + 1);
            }
        }
    }
    Ok(None)
}

fn literal_pattern(query: &str) -> anyhow::Result<RegexSearch> {
    let mut pattern = String::with_capacity(query.len());
    for c in query.chars() {
        if r"\.+*?()|[]{}^$".contains(c) {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    RegexSearch::new(&pattern).context("compile Terminal search")
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::{
        event::VoidListener,
        index::Side,
        term::{Config, Term, test::TermSize},
        vte::ansi::Processor,
    };

    #[test]
    fn literal_search_crosses_wrap_and_advances_past_the_match() {
        let mut term = Term::new(Config::default(), &TermSize::new(5, 4), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, b"1234a.b\r\naXb a.b");
        let mut regex = literal_pattern("a.b").unwrap();
        let first = term
            .search_next(
                &mut regex,
                Point::default(),
                Direction::Right,
                Side::Left,
                None,
            )
            .unwrap();
        assert_eq!(*first.start(), Point::new(Line(0), Column(4)));
        assert_eq!(*first.end(), Point::new(Line(1), Column(1)));
        let next = first.end().add(&term, Boundary::None, 1);
        let second = term
            .search_next(&mut regex, next, Direction::Right, Side::Left, None)
            .unwrap();
        assert_eq!(*second.start(), Point::new(Line(2), Column(4)));
    }

    #[test]
    fn paged_search_matches_engine_across_a_batch_and_in_reverse() {
        use std::time::Duration;
        let mut term = Term::new(Config::default(), &TermSize::new(256, 40), VoidListener);
        let mut parser: Processor = Processor::new();
        let mut bytes = vec![b'x'; PAGE_CELLS - 1];
        bytes.extend_from_slice("a.界 A.界".as_bytes());
        parser.advance(&mut term, &bytes);
        let grid = FairMutex::new(term);
        for direction in [Direction::Right, Direction::Left] {
            for origin in [
                Point::default(),
                Point::new(Line(32), Column(6)),
                Point::new(Line(39), Column(255)),
            ] {
                let side = if direction == Direction::Right {
                    Side::Left
                } else {
                    Side::Right
                };
                let expected = grid.lock().search_next(
                    &mut literal_pattern("a.界").unwrap(),
                    origin,
                    direction,
                    side,
                    None,
                );
                let found = scan(
                    &grid,
                    &mut literal_pattern("a.界").unwrap(),
                    3,
                    origin,
                    direction,
                    Instant::now() + Duration::from_secs(2),
                )
                .unwrap();
                assert_eq!(
                    found, expected,
                    "origin {origin:?}, direction {direction:?}"
                );
            }
        }
    }
}
