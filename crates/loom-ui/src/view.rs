//! UI-side view ownership. A view keeps only the two capability slices and
//! therefore cannot terminate or own a PTY by construction.

use loom_api::{ControlTarget, Reply, ScrollAnchor, TerminalControl, TerminalViewSurface, ViewKey};
use loom_core::{FocusReport, ReadKey};

pub struct UiTerminalView<S, C> {
    surface: S,
    control: C,
}

impl<S, C> UiTerminalView<S, C>
where
    S: TerminalViewSurface,
    C: TerminalControl,
{
    pub fn new(surface: S, control: C) -> Self {
        Self { surface, control }
    }

    pub fn snapshot(&self, key: &ViewKey) -> Reply<loom_api::ViewportSnapshot> {
        self.surface.snapshot(key)
    }

    pub fn scroll(&self, key: &ViewKey, anchor: ScrollAnchor) -> Reply<()> {
        self.surface.scroll(key, anchor)
    }

    pub fn focus(&self, key: &ViewKey, report: &FocusReport, presented: &ReadKey) -> Reply<()> {
        self.surface.focus(key, report, presented)
    }

    pub fn input(&self, target: &ControlTarget, bytes: &[u8]) -> Reply<()> {
        self.control.input(target, bytes)
    }

    pub fn resize(&self, target: &ControlTarget, columns: u16, rows: u16) -> Reply<()> {
        self.control.resize(target, columns, rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn view_is_only_two_capability_handles() {
        // This generic view has no PTY, process, or kill/stop field. The
        // compile-time API surface is the ownership invariant under test.
        assert_eq!(size_of::<UiTerminalView<(), ()>>(), 0);
    }
}
