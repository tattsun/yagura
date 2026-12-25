//! Runtime color palette and resolution of terminal colors to RGB.

use alacritty_terminal::vte::ansi::{Color, NamedColor};

pub type Rgb = [u8; 3];

#[derive(Debug, Clone)]
pub struct Palette {
    pub bg: Rgb,
    pub fg: Rgb,
    /// None: it has the color of the place it is in, like everything around it.
    pub cursor: Option<Rgb>,
    pub selection_bg: Rgb,
    pub ansi: [Rgb; 16],
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            bg: [0x1e, 0x1a, 0x26],
            fg: [0xdd, 0xd6, 0xe8],
            cursor: None,
            selection_bg: [0x45, 0x3d, 0x55],
            ansi: [
                [0x2b, 0x25, 0x36], // black
                [0xef, 0x87, 0x94], // red
                [0x9f, 0xd2, 0x9a], // green
                [0xe6, 0xd0, 0x8a], // yellow
                [0x8f, 0xb2, 0xee], // blue
                [0xc3, 0xa2, 0xee], // magenta
                [0x79, 0xc6, 0xd8], // cyan
                [0xdd, 0xd6, 0xe8], // white
                [0x9a, 0x91, 0xac], // bright black
                [0xf7, 0xa3, 0xae],
                [0xb6, 0xe0, 0xb1],
                [0xf2, 0xe2, 0xaa],
                [0xad, 0xc7, 0xf5],
                [0xd6, 0xbf, 0xf6],
                [0x9d, 0xda, 0xe8],
                [0xff, 0xff, 0xff],
            ],
        }
    }
}

fn dim(c: Rgb) -> Rgb {
    c.map(|v| (v as f32 * 0.66) as u8)
}

impl Palette {
    pub fn resolve(&self, color: Color) -> Rgb {
        match color {
            Color::Spec(rgb) => [rgb.r, rgb.g, rgb.b],
            Color::Named(n) => self.named(n),
            Color::Indexed(i) => self.indexed(i),
        }
    }

    #[allow(unreachable_patterns)]
    fn named(&self, n: NamedColor) -> Rgb {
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
            Cursor => self.cursor.unwrap_or(self.fg),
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

    pub fn indexed(&self, i: u8) -> Rgb {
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
