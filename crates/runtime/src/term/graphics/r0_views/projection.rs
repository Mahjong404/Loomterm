//! Compare an explicit row range with an anchor following a cell of a logical
//! line. Use Alacritty's reflow callback on a text-only PTY. A full adapter
//! needs to multiplex these points with image placements and bound their count.

use super::*;
use crate::term::{
    clear,
    graphics::{PLACEHOLDER, unicode::runs_at},
    prompts,
};
use alacritty_terminal::{
    event::VoidListener,
    term::{Config, test::TermSize},
    vte::ansi::Processor,
};

#[derive(Debug, PartialEq, Eq, Default)]
enum Anchor {
    #[default]
    Tail,
    At(Point),
    Lost,
}

#[derive(Default)]
struct View {
    anchor: Anchor,
    query: String,
    controller: bool,
}

impl View {
    fn top(&self) -> Option<i32> {
        match self.anchor {
            Anchor::Tail => Some(0),
            Anchor::At(point) => Some(point.line.0.min(0)),
            Anchor::Lost => None,
        }
    }

    fn scroll_to<T>(&mut self, term: &Term<T>, offset: usize) {
        self.anchor = if offset == 0 {
            Anchor::Tail
        } else {
            Anchor::At(Point::new(
                Line(-(offset.min(term.history_size()) as i32)),
                Column(0),
            ))
        };
    }

    fn scroll<T>(&mut self, term: &Term<T>, delta: i32) {
        let top = self
            .top()
            .expect("lost anchors require explicit navigation");
        self.scroll_to(term, delta.saturating_sub(top).max(0) as usize);
    }

    fn jump_up<T>(&mut self, term: &Term<T>) {
        let current = -self.top().unwrap() as usize;
        if let Some(offset) = prompts::jump_from(term, current, true) {
            self.scroll_to(term, offset);
        }
    }

    // Search is deliberately limited to ASCII markers and short test histories.
    fn search<T>(&mut self, term: &Term<T>, query: &str) {
        self.query = query.to_string();
        for y in term.topmost_line().0..=term.bottommost_line().0 {
            if let Some(x) = row(term, y).find(query) {
                self.anchor = Anchor::At(Point::new(Line(y), Column(x)));
                return;
            }
        }
        panic!("missing {query}");
    }

    fn project<T>(&self, term: &Term<T>) -> Option<Frame> {
        assert_eq!(term.grid().display_offset(), 0);
        let top = self.top()?;
        let offset = -top as usize;
        assert!(offset <= term.history_size());
        Some(Frame {
            offset,
            text: (top..top + term.screen_lines() as i32)
                .map(|y| row(term, y))
                .collect(),
            runs: runs_at(term, offset),
        })
    }

    fn request_size(&self, columns: usize) -> Option<(usize, usize)> {
        self.controller.then_some((columns, SIZE.1))
    }
}

struct Frame {
    offset: usize,
    text: Vec<String>,
    runs: Vec<crate::term::graphics::Run>,
}

// The lock order is Term then observer state. Never hold observer state when
// asking the PTY to resize. Only the reading observer needs relocation.
struct Track(Arc<Mutex<View>>);

impl Callback for Track {
    fn command(&mut self, _: &[u8], _: Point) -> Answer {
        Answer::default()
    }

    fn scrolled(&mut self, region: &Range<Line>, lines: i32, oldest: Line) {
        let mut view = self.0.lock().unwrap();
        if let Anchor::At(mut at) = view.anchor {
            let with_history = region.start.0 == 0 && lines > 0;
            if region.contains(&at.line) || (with_history && at.line.0 < 0) {
                at.line.0 -= lines;
                view.anchor = if at.line < oldest || (!with_history && !region.contains(&at.line)) {
                    Anchor::Lost
                } else {
                    Anchor::At(at)
                };
            }
        }
    }

    fn changed(&mut self, _: Change) {
        let mut view = self.0.lock().unwrap();
        if matches!(view.anchor, Anchor::At(_)) {
            view.anchor = Anchor::Lost;
        }
    }

    fn anchors(&self) -> Vec<Point> {
        match self.0.lock().unwrap().anchor {
            Anchor::At(at) => vec![at],
            _ => Vec::new(),
        }
    }

    fn resized(&mut self, moved: &[Option<Point>], _: usize, _: usize) {
        if let [at] = moved {
            self.0.lock().unwrap().anchor = at.map_or(Anchor::Lost, Anchor::At);
        }
    }
}

#[test]
fn two_observers_one_live_grid() {
    let mut pty = child();
    let a = Arc::new(Mutex::new(View::default()));
    let mut b = View {
        controller: true,
        ..Default::default()
    };
    pty.term.lock().set_graphics(Box::new(Track(a.clone())));
    input(&pty, "0123456789012345678901234567890123456789anchor");
    for i in 0..9 {
        input(&pty, &format!("live{i}"));
    }
    let fixed = {
        let term = pty.term.lock();
        let mut a = a.lock().unwrap();
        a.scroll_to(&term, 2);
        a.scroll(&term, 1);
        assert_eq!(a.project(&term).unwrap().offset, 3);
        a.search(&term, "anchor!");
        b.search(&term, "live8!");
        assert_ne!(a.query, b.query);
        assert!(a.project(&term).unwrap().text[0].contains("anchor!"));
        assert!(
            b.project(&term)
                .unwrap()
                .text
                .iter()
                .any(|r| r.contains("live8!"))
        );
        b.scroll_to(&term, 0);
        a.top().unwrap()
    };
    for i in 9..12 {
        input(&pty, &format!("live{i}"));
        let term = pty.term.lock();
        let a = a.lock().unwrap();
        let frame = a.project(&term).unwrap();
        assert!(frame.text[0].contains("anchor!"));
        assert!(!row(&term, fixed).contains("anchor!"), "fixed range drift");
        assert!(
            b.project(&term)
                .unwrap()
                .text
                .iter()
                .any(|r| r.contains(&format!("live{i}!")))
        );
    }
    assert_eq!(a.lock().unwrap().request_size(32), None);
    assert_eq!(pty.term.lock().columns(), SIZE.0);
    assert!(pty.try_resize(b.request_size(32).unwrap(), CELL));
    {
        let term = pty.term.lock();
        let a = a.lock().unwrap();
        assert_eq!(term.columns(), 32);
        let Anchor::At(at) = a.anchor else {
            panic!("anchor lost during reflow")
        };
        assert_eq!(term.grid()[at].c, 'a');
        eprintln!("R0 reflow: original top={fixed}, now={at:?}");
        assert!(a.project(&term).unwrap().text[0].contains("anchor!"));
    }
    input(&pty, "burst");
    {
        let term = pty.term.lock();
        let a = a.lock().unwrap();
        assert_eq!(term.history_size(), 48);
        assert!(a.project(&term).is_none(), "eviction must be reported");
        assert_eq!(b.project(&term).unwrap().offset, 0);
        assert_eq!(b.query, "live8!");
    }
    pty.term
        .lock()
        .set_graphics(Box::new(super::super::Graphics::new(
            pty.pid,
            (32, 8),
            CELL,
        )));
    assert_eq!(Arc::strong_count(&a), 1);
    drop(a);
    input(&pty, "survivor");
    assert!(
        b.project(&pty.term.lock())
            .unwrap()
            .text
            .iter()
            .any(|r| r.contains("DONE_survivor!"))
    );
    stop(&pty);
}

#[test]
fn prompts_placeholders_and_history_clear_use_view_coordinates() {
    let mut term = Term::new(Config::default(), &TermSize::new(32, 3), VoidListener);
    let a = Arc::new(Mutex::new(View::default()));
    term.set_graphics(Box::new(Track(a.clone())));
    let b = View::default();
    let text = format!(
        "\x1b]133;A\x07P1\x1b]133;B\x07{PLACEHOLDER}\r\nword\r\nword\r\n\x1b]133;A\x07P2\x1b]133;B\x07\r\nword\r\nword\r\nword\r\nword"
    );
    let mut parser: Processor = Processor::new();
    parser.advance(&mut term, prompts::Prompts::default().pass(text.as_bytes()));
    {
        let mut a = a.lock().unwrap();
        a.jump_up(&term);
        assert!(a.project(&term).unwrap().text[0].starts_with("P2"));
        a.jump_up(&term);
        let frame = a.project(&term).unwrap();
        assert!(frame.text[0].starts_with("P1"));
        assert_eq!(frame.runs.len(), 1);
        assert_eq!(frame.runs[0].row, 0);
        assert!(b.project(&term).unwrap().runs.is_empty());
    }
    assert!(clear::history(&mut term, false).unwrap() > 0);
    assert_eq!(term.history_size(), 0);
    assert_eq!(a.lock().unwrap().anchor, Anchor::Lost);
    assert_eq!(b.project(&term).unwrap().offset, 0);
}
