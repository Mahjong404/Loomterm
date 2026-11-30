use alacritty_terminal::vte::ansi::Rgb;

/// The RGB defaults a runtime uses when the VT stream has not overridden a color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalPalette {
    pub ansi: [Rgb; 16],
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
}

impl Default for TerminalPalette {
    fn default() -> Self {
        Self {
            ansi: [
                0x000000, 0xcd0000, 0x00cd00, 0xcdcd00, 0x0000ee, 0xcd00cd, 0x00cdcd, 0xe5e5e5,
                0x7f7f7f, 0xff0000, 0x00ff00, 0xffff00, 0x5c5cff, 0xff00ff, 0x00ffff, 0xffffff,
            ]
            .map(rgb),
            foreground: rgb(0xe5e5e5),
            background: rgb(0x000000),
            cursor: rgb(0xffffff),
        }
    }
}

impl TerminalPalette {
    pub(super) fn color(&self, index: usize) -> Rgb {
        match index {
            0..16 => self.ansi[index],
            256 => self.foreground,
            257 => self.background,
            258 => self.cursor,
            index => extended(index.min(255)),
        }
    }
}

const fn rgb(value: u32) -> Rgb {
    Rgb {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    }
}

/// Xterm's 6×6×6 color cube and 24-step gray ramp.
pub(super) fn extended(index: usize) -> Rgb {
    debug_assert!((16..256).contains(&index));
    if index < 232 {
        let step = |level| if level == 0 { 0 } else { 55 + 40 * level as u8 };
        let cube = index - 16;
        Rgb {
            r: step(cube / 36),
            g: step(cube / 6 % 6),
            b: step(cube % 6),
        }
    } else {
        let gray = 8 + 10 * (index - 232) as u8;
        Rgb {
            r: gray,
            g: gray,
            b: gray,
        }
    }
}
