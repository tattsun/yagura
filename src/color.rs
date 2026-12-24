//! Runtime color palette and resolution of terminal colors to RGB.

use alacritty_terminal::vte::ansi::{Color, NamedColor};

#[derive(Debug, Clone)]
pub struct Palette {
    pub bg: [u8; 3],
    pub fg: [u8; 3],
    pub cursor: [u8; 3],
    pub selection_bg: [u8; 3],
    pub preedit_bg: [u8; 3],
    pub tab_bar_bg: [u8; 3],
    pub tab_inactive_fg: [u8; 3],
    pub search_match_bg: [u8; 3],
    pub ansi: [[u8; 3]; 16],
}

impl Default for Palette {
    fn default() -> Self {
        // One Dark-ish.
        Self {
            bg: [0x1e, 0x21, 0x27],
            fg: [0xab, 0xb2, 0xbf],
            cursor: [0x52, 0x8b, 0xff],
            selection_bg: [0x3e, 0x44, 0x51],
            preedit_bg: [0x3a, 0x3f, 0x4b],
            tab_bar_bg: [0x14, 0x16, 0x1b],
            tab_inactive_fg: [0x6b, 0x72, 0x80],
            search_match_bg: [0xe5, 0xc0, 0x7b],
            ansi: [
                [0x1e, 0x21, 0x27], // black
                [0xe0, 0x6c, 0x75], // red
                [0x98, 0xc3, 0x79], // green
                [0xd1, 0x9a, 0x66], // yellow
                [0x61, 0xaf, 0xef], // blue
                [0xc6, 0x78, 0xdd], // magenta
                [0x56, 0xb6, 0xc2], // cyan
                [0xab, 0xb2, 0xbf], // white
                [0x5c, 0x63, 0x70], // bright black
                [0xe0, 0x6c, 0x75],
                [0x98, 0xc3, 0x79],
                [0xe5, 0xc0, 0x7b],
                [0x61, 0xaf, 0xef],
                [0xc6, 0x78, 0xdd],
                [0x56, 0xb6, 0xc2],
                [0xff, 0xff, 0xff],
            ],
        }
    }
}

fn dim(c: [u8; 3]) -> [u8; 3] {
    c.map(|v| (v as f32 * 0.66) as u8)
}

impl Palette {
    pub fn resolve(&self, color: Color) -> [u8; 3] {
        match color {
            Color::Spec(rgb) => [rgb.r, rgb.g, rgb.b],
            Color::Named(n) => self.named(n),
            Color::Indexed(i) => self.indexed(i),
        }
    }

    #[allow(unreachable_patterns)]
    fn named(&self, n: NamedColor) -> [u8; 3] {
        use NamedColor::*;
        match n {
            Black => self.ansi[0],
            Red => self.ansi[1],
            Green => self.ansi[2],
            Yellow => self.ansi[3],
            Blue => self.ansi[4],
            Magenta => self.ansi[5],
            Cyan => self.ansi[6],
            White => self.ansi[7],
            BrightBlack => self.ansi[8],
            BrightRed => self.ansi[9],
            BrightGreen => self.ansi[10],
            BrightYellow => self.ansi[11],
            BrightBlue => self.ansi[12],
            BrightMagenta => self.ansi[13],
            BrightCyan => self.ansi[14],
            BrightWhite => self.ansi[15],
            Foreground => self.fg,
            Background => self.bg,
            Cursor => self.cursor,
            BrightForeground => self.fg,
            DimForeground => dim(self.fg),
            DimBlack => dim(self.ansi[0]),
            DimRed => dim(self.ansi[1]),
            DimGreen => dim(self.ansi[2]),
            DimYellow => dim(self.ansi[3]),
            DimBlue => dim(self.ansi[4]),
            DimMagenta => dim(self.ansi[5]),
            DimCyan => dim(self.ansi[6]),
            DimWhite => dim(self.ansi[7]),
            _ => self.fg,
        }
    }

    pub fn indexed(&self, i: u8) -> [u8; 3] {
        match i {
            0..=15 => self.ansi[i as usize],
            16..=231 => {
                let n = i as u16 - 16;
                let comp = |c: u16| -> u8 {
                    if c == 0 {
                        0
                    } else {
                        (55 + 40 * c) as u8
                    }
                };
                [comp(n / 36), comp((n % 36) / 6), comp(n % 6)]
            }
            232..=255 => {
                let v = (8 + 10 * (i as u16 - 232)) as u8;
                [v, v, v]
            }
        }
    }
}
