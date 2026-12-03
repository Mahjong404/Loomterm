use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Line},
    term::{Term, cell::Flags},
};

/// Reads physical rows, skipping blank rows below the last text. An overlong reply is incomplete.
pub fn tail<T>(term: &Term<T>, count: usize, limit: usize) -> Option<String> {
    let grid = term.grid();
    let mut rows = Vec::new();
    let mut bytes = 0usize;
    let mut row = String::new();
    for line in (grid.topmost_line().0..=grid.bottommost_line().0).rev() {
        if rows.len() == count {
            break;
        }
        row.clear();
        for column in 0..grid.columns() {
            let cell = &grid[Line(line)][Column(column)];
            if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                row.push(cell.c);
                row.extend(cell.zerowidth().into_iter().flatten());
            }
        }
        let text = row.trim_end();
        if !rows.is_empty() || !text.is_empty() {
            bytes = bytes.checked_add(text.len() + usize::from(!rows.is_empty()))?;
            if bytes > limit {
                return None;
            }
            rows.push(text.to_owned());
        }
    }
    rows.reverse();
    Some(rows.join("\n"))
}
