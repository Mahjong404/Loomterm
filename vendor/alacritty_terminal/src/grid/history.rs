use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use parking_lot::Mutex;
use polling::Poller;

/// Coalesces history access notifications until the PTY worker observes them.
#[derive(Debug)]
pub(crate) struct HistoryActivity {
    poller: Weak<Poller>,
    changed: AtomicBool,
}

impl HistoryActivity {
    pub(crate) fn new(poller: &Arc<Poller>) -> Self {
        Self { poller: Arc::downgrade(poller), changed: AtomicBool::new(false) }
    }

    fn notify(&self) {
        if !self.changed.swap(true, Ordering::Relaxed) {
            if let Some(poller) = self.poller.upgrade() {
                let _ = poller.notify();
            }
        }
    }

    pub(crate) fn take(&self) -> bool {
        self.changed.swap(false, Ordering::Relaxed)
    }
}

/// Dirty bits are addressed by physical ring slot, so ordinary scroll only adds the new rows.
#[derive(Debug, Default)]
pub(super) struct History {
    dirty: Mutex<BTreeMap<usize, u64>>,
    activity: Option<Arc<HistoryActivity>>,
    rebuild: bool,
}

impl Clone for History {
    fn clone(&self) -> Self {
        // Storage clones materialize packed rows and have no worker of their own.
        Self::unindexed()
    }
}

impl History {
    pub(super) fn unindexed() -> Self {
        Self { rebuild: true, ..Self::default() }
    }

    pub(super) fn attach(&mut self, activity: Arc<HistoryActivity>) {
        self.activity = Some(activity);
        self.invalidate();
    }

    pub(super) fn touched(&self) {
        if let Some(activity) = &self.activity {
            activity.notify();
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.rebuild = true;
        self.dirty.get_mut().clear();
    }

    pub(super) fn clear(&mut self) {
        self.rebuild = false;
        self.dirty.get_mut().clear();
    }

    pub(super) fn decoded(&self, slot: usize) {
        if !self.rebuild {
            *self.dirty.lock().entry(slot / 64).or_default() |= 1 << (slot % 64);
        }
        self.touched();
    }

    pub(super) fn mark(&mut self, ranges: [Range<usize>; 2]) {
        if !self.rebuild {
            Self::insert(self.dirty.get_mut(), ranges);
        }
    }

    fn insert(dirty: &mut BTreeMap<usize, u64>, ranges: [Range<usize>; 2]) {
        for range in ranges.into_iter().filter(|range| !range.is_empty()) {
            for word in range.start / 64..=(range.end - 1) / 64 {
                *dirty.entry(word).or_default() |= mask(&range, word);
            }
        }
    }

    pub(super) fn pending(&mut self, ranges: [Range<usize>; 2]) -> bool {
        ranges.into_iter().filter(|range| !range.is_empty()).any(|range| {
            self.rebuild
                || self
                    .dirty
                    .get_mut()
                    .range(range.start / 64..=(range.end - 1) / 64)
                    .any(|(&word, &bits)| bits & mask(&range, word) != 0)
        })
    }

    pub(super) fn compact(
        &mut self,
        eligible: [Range<usize>; 2],
        all: [Range<usize>; 2],
        limit: usize,
        mut pack: impl FnMut(usize),
    ) -> usize {
        let dirty = self.dirty.get_mut();
        if std::mem::take(&mut self.rebuild) {
            Self::insert(dirty, all);
        }
        let mut examined = 0;
        for range in eligible.into_iter().filter(|range| !range.is_empty()) {
            let last = (range.end - 1) / 64;
            let mut next = range.start / 64;
            while let Some((&word, bits)) = dirty.range_mut(next..=last).next() {
                let mut candidates = *bits & mask(&range, word);
                while candidates != 0 && examined < limit {
                    let bit = candidates.trailing_zeros();
                    let selected = 1 << bit;
                    pack(word * 64 + bit as usize);
                    *bits &= !selected;
                    candidates &= !selected;
                    examined += 1;
                }
                if *bits == 0 {
                    dirty.remove(&word);
                }
                if examined == limit || word == last {
                    break;
                }
                next = word + 1;
            }
            if examined == limit {
                break;
            }
        }
        examined
    }
}

fn mask(range: &Range<usize>, word: usize) -> u64 {
    let start = word * 64;
    let low = range.start.saturating_sub(start);
    let high = (range.end - start).min(64);
    (u64::MAX << low) & (u64::MAX >> (64 - high))
}
