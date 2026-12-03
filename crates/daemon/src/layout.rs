use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Horizontal,
    Vertical,
}

/// A Pane or two subtrees with the first subtree's share of the split.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout<Id> {
    Pane(Id),
    Split(Axis, f32, Box<Layout<Id>>, Box<Layout<Id>>),
}

/// Where a pane moves.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Toward {
    Left,
    Right,
    Up,
    Down,
}

/// A pane's box in the column, from 0 to 1 each way: left, top, right, bottom.
type Place = [f32; 4];

impl<Id: Copy + Eq> Layout<Id> {
    pub fn contains(&self, pane: Id) -> bool {
        match self {
            Self::Pane(id) => *id == pane,
            Self::Split(_, _, first, second) => first.contains(pane) || second.contains(pane),
        }
    }

    pub(crate) fn valid_ratios(&self) -> bool {
        match self {
            Self::Pane(_) => true,
            Self::Split(_, ratio, first, second) => {
                (0.0 < *ratio && *ratio < 1.0) && first.valid_ratios() && second.valid_ratios()
            }
        }
    }

    /// Splits pane `at` along `axis`, `new` after it; false when no pane is `at`.
    pub fn split(&mut self, at: Id, axis: Axis, new: Id) -> bool {
        match self {
            Layout::Pane(id) if *id == at => {
                *self = Layout::Split(
                    axis,
                    0.5,
                    Box::new(Layout::Pane(at)),
                    Box::new(Layout::Pane(new)),
                );
                true
            }
            Layout::Pane(_) => false,
            Layout::Split(_, _, first, second) => {
                first.split(at, axis, new) || second.split(at, axis, new)
            }
        }
    }

    /// Takes pane `gone` out; its half's other half fills the split. False when it is the last or absent.
    pub fn remove(&mut self, gone: Id) -> bool {
        let Layout::Split(_, _, first, second) = self else {
            return false;
        };
        let keep_first = match (first.as_ref(), second.as_ref()) {
            (Layout::Pane(id), _) if *id == gone => false,
            (_, Layout::Pane(id)) if *id == gone => true,
            _ => return first.remove(gone) || second.remove(gone),
        };
        let Layout::Split(_, _, first, second) = std::mem::replace(self, Layout::Pane(gone)) else {
            unreachable!();
        };
        *self = if keep_first { *first } else { *second };
        true
    }

    /// Its panes, left to right and top to bottom.
    pub fn order(&self) -> Vec<Id> {
        let mut ids = Vec::new();
        self.visit(&mut |id| ids.push(id));
        ids
    }

    pub fn first(&self) -> Id {
        let mut branch = self;
        while let Layout::Split(_, _, first, _) = branch {
            branch = first;
        }
        let Layout::Pane(id) = branch else {
            unreachable!()
        };
        *id
    }

    pub fn visit(&self, visit: &mut impl FnMut(Id)) {
        match self {
            Layout::Pane(id) => visit(*id),
            Layout::Split(_, _, first, second) => {
                first.visit(visit);
                second.visit(visit);
            }
        }
    }

    /// The split whose parts start with panes `key`, given the first's `share`; false when none is.
    pub fn resize(&mut self, key: (Id, Id), share: f32) -> bool {
        let Layout::Split(_, own, first, second) = self else {
            return false;
        };
        if (first.first(), second.first()) == key {
            if !share.is_finite() || !(0.0..=1.0).contains(&share) {
                return false;
            }
            *own = share;
            return true;
        }
        first.resize(key, share) || second.resize(key, share)
    }

    /// Panes `a` and `b` trade places.
    pub fn swap(&mut self, a: Id, b: Id) {
        match self {
            Layout::Pane(id) if *id == a => *id = b,
            Layout::Pane(id) if *id == b => *id = a,
            Layout::Pane(_) => {}
            Layout::Split(_, _, first, second) => {
                first.swap(a, b);
                second.swap(a, b);
            }
        }
    }

    /// Each pane's place in `inside`.
    fn places(&self, inside: Place, places: &mut Vec<(Id, Place)>) {
        let [left, top, right, bottom] = inside;
        match self {
            Layout::Pane(id) => places.push((*id, inside)),
            Layout::Split(axis, share, first, second) => {
                let (one, two) = match axis {
                    Axis::Horizontal => {
                        let cut = left + (right - left) * share;
                        ([left, top, cut, bottom], [cut, top, right, bottom])
                    }
                    Axis::Vertical => {
                        let cut = top + (bottom - top) * share;
                        ([left, top, right, cut], [left, cut, right, bottom])
                    }
                };
                first.places(one, places);
                second.places(two, places);
            }
        }
    }

    /// The pane beside `of` toward `toward`: of those across that edge and alongside it, the nearest, then the most alongside.
    pub fn neighbor(&self, of: Id, toward: Toward) -> Option<Id> {
        let mut places = Vec::new();
        self.places([0.0, 0.0, 1.0, 1.0], &mut places);
        let &(_, [left, top, right, bottom]) = places.iter().find(|(id, _)| *id == of)?;
        let beside = |[l, t, r, b]: Place| -> Option<(f32, f32)> {
            let (gap, along) = match toward {
                Toward::Left => (left - r, bottom.min(b) - top.max(t)),
                Toward::Right => (l - right, bottom.min(b) - top.max(t)),
                Toward::Up => (top - b, right.min(r) - left.max(l)),
                Toward::Down => (t - bottom, right.min(r) - left.max(l)),
            };
            (gap >= -1e-4 && along > 1e-4).then_some((gap, along))
        };
        places
            .iter()
            .filter(|(id, _)| *id != of)
            .filter_map(|(id, place)| Some((*id, beside(*place)?)))
            .min_by(|(_, (gap, along)), (_, (other_gap, other_along))| {
                gap.total_cmp(other_gap).then(other_along.total_cmp(along))
            })
            .map(|(id, _)| id)
    }
}
