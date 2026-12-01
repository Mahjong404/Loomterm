use alacritty_terminal::{
    grid::Dimensions,
    index::{Boundary, Column, Direction, Line, Point, Side},
    term::search::{Match, RegexSearch},
};
use anyhow::{Context, ensure};

use super::Registry;

pub(super) struct Search {
    query: String,
    regex: RegexSearch,
    last: Option<Match>,
}

impl Registry {
    pub(crate) fn search(
        &mut self,
        id: &str,
        query: String,
        backwards: bool,
    ) -> anyhow::Result<bool> {
        ensure!(
            !query.is_empty() && query.len() <= 512,
            "Search requires 1 to 512 UTF-8 bytes"
        );
        let number = self.terminal_id(id)?;
        let terminal = self
            .terminals
            .get_mut(&number)
            .context("Unknown active Terminal ID")?;
        if terminal
            .search
            .as_ref()
            .is_none_or(|state| state.query != query)
        {
            let regex = literal_pattern(&query)?;
            terminal.search = Some(Search {
                query,
                regex,
                last: None,
            });
        }
        let state = terminal.search.as_mut().unwrap();
        let mut term = terminal.pty.term.lock();
        let top = Line(-(term.grid().display_offset() as i32));
        let direction = if backwards {
            Direction::Left
        } else {
            Direction::Right
        };
        let origin = match (&state.last, backwards) {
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
        let side = if backwards { Side::Right } else { Side::Left };
        state.last = term.search_next(&mut state.regex, origin, direction, side, None);
        if let Some(found) = &state.last {
            term.scroll_to_point(*found.start());
            drop(term);
            terminal.activity.mark();
            Ok(true)
        } else {
            Ok(false)
        }
    }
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
    use alacritty_terminal::{
        event::VoidListener,
        term::{Config, Term, test::TermSize},
        vte::ansi::Processor,
    };
    use super::*;

    #[test]
    fn literal_search_crosses_wrap_and_advances_past_the_match() {
        let mut term = Term::new(Config::default(), &TermSize::new(5, 4), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, b"1234a.b\r\naXb a.b");
        let mut regex = literal_pattern("a.b").unwrap();
        let first = term.search_next(&mut regex, Point::default(), Direction::Right, Side::Left, None).unwrap();
        assert_eq!(*first.start(), Point::new(Line(0), Column(4)));
        assert_eq!(*first.end(), Point::new(Line(1), Column(1)));
        let next = first.end().add(&term, Boundary::None, 1);
        let second = term.search_next(&mut regex, next, Direction::Right, Side::Left, None).unwrap();
        assert_eq!(*second.start(), Point::new(Line(2), Column(4)));
    }
}
