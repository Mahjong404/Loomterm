#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Breakpoints {
    pub sidebar_overlay: bool,
    pub files_overlay: bool,
    pub vertical_split: bool,
}

impl Breakpoints {
    pub fn for_width(width: f32) -> Self {
        Self {
            sidebar_overlay: width <= 620.,
            files_overlay: width <= 875.,
            vertical_split: width <= 539.,
        }
    }
    pub(crate) fn hide_sidebar(self, show_right: bool) -> bool {
        self.sidebar_overlay && show_right
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnMetrics {
    pub sidebar: f32,
    pub files: f32,
    pub gap: f32,
}

impl Default for ColumnMetrics {
    fn default() -> Self {
        Self {
            sidebar: 266.,
            files: 215.,
            gap: 7.,
        }
    }
}

impl ColumnMetrics {
    pub(crate) fn fitted(self, available: f32) -> Self {
        Self {
            sidebar: clamp_sidebar_width(self.sidebar, available),
            files: self.files.clamp(180., (available * 0.42).clamp(215., 420.)),
            gap: self.gap,
        }
    }
    pub(crate) fn show_state(self, single_line: bool) -> bool {
        self.sidebar > if single_line { 305. } else { 259. }
    }
    pub(crate) fn center(
        self,
        available: f32,
        visible_left: bool,
        visible_right: bool,
        bp: Breakpoints,
    ) -> f32 {
        let left = if visible_left && !bp.sidebar_overlay {
            self.sidebar + self.gap
        } else {
            0.
        };
        let right = if visible_right && !bp.files_overlay {
            self.files + self.gap
        } else {
            0.
        };
        (available - left - right).max(0.)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Sidebar,
    Files,
}

/// Below the proportional minimum the sidebar is an overlay, not a column.
pub fn clamp_sidebar_width(requested: f32, available: f32) -> f32 {
    requested.clamp(204., (available * 0.42).clamp(204., 360.))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn breakpoints_follow_the_design_boundaries() {
        assert!(!Breakpoints::for_width(876.).files_overlay);
        assert!(Breakpoints::for_width(875.).files_overlay);
        assert!(!Breakpoints::for_width(621.).hide_sidebar(true));
        let compact = Breakpoints::for_width(620.);
        assert!(compact.hide_sidebar(true));
        assert!(!compact.hide_sidebar(false));
        assert!(!Breakpoints::for_width(540.).vertical_split);
        assert!(Breakpoints::for_width(539.).vertical_split);
        let columns = ColumnMetrics::default();
        assert_eq!(columns.center(600., true, true, compact), 600.);
        let wide = Breakpoints::for_width(1000.);
        assert!(Breakpoints::for_width(columns.center(1000., true, true, wide)).vertical_split);
    }
    #[test]
    fn sidebar_width_is_clamped_to_the_available_workspace() {
        assert_eq!(clamp_sidebar_width(500., 1000.), 360.);
        assert!((clamp_sidebar_width(300., 600.) - 252.).abs() < 0.01);
        assert_eq!(clamp_sidebar_width(100., 1200.), 204.);
        assert_eq!(clamp_sidebar_width(266., 420.), 204.);
    }
    #[test]
    fn label_visibility_tracks_the_rail_not_the_window() {
        let mut c = ColumnMetrics {
            sidebar: 259.,
            ..Default::default()
        };
        assert!(!c.show_state(false));
        c.sidebar = 305.;
        assert!(c.show_state(false));
        assert!(!c.show_state(true));
        c.sidebar = 306.;
        assert!(c.show_state(true));
    }
}
