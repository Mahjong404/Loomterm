/// Semantic colors are resolved once for each appearance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ThemeTokens {
    pub bg_window: u32,
    pub bg_surface: u32,
    pub bg_terminal: u32,
    pub border_subtle: u32,
    pub border_active: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub accent_primary: u32,
    pub accent_selected: u32,
    pub state_working: u32,
    pub state_blocked: u32,
    pub state_done: u32,
    pub state_error: u32,
}

impl ThemeTokens {
    pub const fn light() -> Self {
        Self {
            bg_window: 0xDFE3EB,
            bg_surface: 0xFAFBFD,
            bg_terminal: 0xFFFFFF,
            border_subtle: 0xE4E7EE,
            border_active: 0x929CD6,
            text_primary: 0x262B38,
            text_secondary: 0x677082,
            accent_primary: 0x4756BD,
            accent_selected: 0xE5E9FF,
            state_working: 0x146995,
            state_blocked: 0xA4590C,
            state_done: 0x167856,
            state_error: 0xB33753,
        }
    }

    pub const fn dark() -> Self {
        Self {
            bg_window: 0x13141A,
            bg_surface: 0x22242B,
            bg_terminal: 0x202229,
            border_subtle: 0x343741,
            border_active: 0x6E789E,
            text_primary: 0xE7E8ED,
            text_secondary: 0x9EA4B5,
            accent_primary: 0xAFBAFF,
            accent_selected: 0x363B58,
            state_working: 0x80C6ED,
            state_blocked: 0xF1BC77,
            state_done: 0x81D7AF,
            state_error: 0xF496A6,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MotionTokens {
    pub fast_ms: u16,
    pub normal_ms: u16,
    pub long_ms: u16,
}

impl MotionTokens {
    pub const STANDARD: Self = Self {
        fast_ms: 100,
        normal_ms: 160,
        long_ms: 220,
    };
}
