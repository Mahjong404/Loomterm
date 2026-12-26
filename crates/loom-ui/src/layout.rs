#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Breakpoints {
    pub sidebar_overlay: bool,
    pub files_overlay: bool,
    pub vertical_split: bool,
}

impl Breakpoints {
    pub fn for_width(width: f32) -> Self {
        Self {
            sidebar_overlay: width <= 620.0,
            files_overlay: width <= 875.0,
            vertical_split: width <= 539.0,
        }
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
            sidebar: 266.0,
            files: 215.0,
            gap: 7.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Sidebar,
    Files,
}

/// Keeps the repository rail within the design's absolute and proportional limits.
pub fn clamp_sidebar_width(requested: f32, available: f32) -> f32 {
    requested.clamp(204.0, 360.0_f32.min(available.max(204.0) * 0.42))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakpoints_follow_the_design_boundaries() {
        assert!(!Breakpoints::for_width(876.0).files_overlay);
        assert!(Breakpoints::for_width(875.0).files_overlay);
        assert!(!Breakpoints::for_width(621.0).sidebar_overlay);
        assert!(Breakpoints::for_width(620.0).sidebar_overlay);
        assert!(!Breakpoints::for_width(540.0).vertical_split);
        assert!(Breakpoints::for_width(539.0).vertical_split);
    }

    #[test]
    fn sidebar_width_is_clamped_to_the_available_workspace() {
        assert_eq!(clamp_sidebar_width(500.0, 1000.0), 360.0);
        assert!((clamp_sidebar_width(300.0, 600.0) - 252.0).abs() < 0.01);
        assert_eq!(clamp_sidebar_width(100.0, 1200.0), 204.0);
    }
}
