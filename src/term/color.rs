//! ANSI 16-color, 256-color, TrueColor, and SGR attribute helpers.

use vte::Params;

use crate::types::{theme, CellFlags, RgbColor};

/// Convert an xterm 256-color palette index into a 24-bit `RgbColor`.
pub(crate) fn color_256(idx: u8) -> RgbColor {
    match idx {
        0..=15 => theme::ANSI_16[idx as usize],
        16..=231 => {
            const LEVELS: [u8; 6] = [0x00, 0x5F, 0x87, 0xAF, 0xD7, 0xFF];
            let n = idx - 16;
            let r = n / 36;
            let g = (n / 6) % 6;
            let b = n % 6;
            RgbColor::new(LEVELS[r as usize], LEVELS[g as usize], LEVELS[b as usize])
        }
        232..=255 => {
            let v = 8 + (idx - 232) * 10;
            RgbColor::new(v, v, v)
        }
    }
}

/// Parse an extended SGR color (38 or 48), supporting both semicolon-separated
/// (`38;5;n`, `38;2;r;g;b`) and colon-separated (`38:5:n`, `38:2:r:g:b`, `38:2::r:g:b`)
/// forms.
fn parse_extended_color<'a, I>(subparams: &[u16], iter: &mut I) -> Option<RgbColor>
where
    I: Iterator<Item = &'a [u16]>,
{
    if subparams.len() > 1 {
        // Colon-separated subparameter form: e.g. [38, 5, n] or [38, 2, r, g, b] or [38, 2, cs, r, g, b]
        match subparams[1] {
            5 => subparams.get(2).map(|&n| color_256(n.min(255) as u8)),
            2 => {
                if subparams.len() >= 6 {
                    // ISO 8613-6 form with colorspace ID: 38:2:<cs>:r:g:b
                    Some(RgbColor::new(
                        subparams[3].min(255) as u8,
                        subparams[4].min(255) as u8,
                        subparams[5].min(255) as u8,
                    ))
                } else if subparams.len() >= 5 {
                    Some(RgbColor::new(
                        subparams[2].min(255) as u8,
                        subparams[3].min(255) as u8,
                        subparams[4].min(255) as u8,
                    ))
                } else {
                    None
                }
            }
            _ => None,
        }
    } else {
        // Semicolon-separated form: consume following parameters
        let mode = iter.next().and_then(|p| p.first().copied())?;
        match mode {
            5 => {
                let idx = iter.next().and_then(|p| p.first().copied())?;
                Some(color_256(idx.min(255) as u8))
            }
            2 => {
                let r = iter.next().and_then(|p| p.first().copied())?;
                let g = iter.next().and_then(|p| p.first().copied())?;
                let b = iter.next().and_then(|p| p.first().copied())?;
                Some(RgbColor::new(
                    r.min(255) as u8,
                    g.min(255) as u8,
                    b.min(255) as u8,
                ))
            }
            _ => None,
        }
    }
}

/// Apply CSI SGR (`m`) parameters to the current foreground, background, and style flags.
pub(crate) fn apply_sgr(
    params: &Params,
    fg: &mut RgbColor,
    bg: &mut Option<RgbColor>,
    flags: &mut CellFlags,
) {
    if params.is_empty() {
        *fg = theme::FG_DEFAULT;
        *bg = None;
        *flags = CellFlags::default();
        return;
    }

    let mut iter = params.iter();
    while let Some(sub) = iter.next() {
        let code = sub.first().copied().unwrap_or(0);
        match code {
            0 => {
                *fg = theme::FG_DEFAULT;
                *bg = None;
                *flags = CellFlags::default();
            }
            1 => flags.bold = true,
            2 => flags.dim = true,
            3 => flags.italic = true,
            4 => flags.underline = true,
            7 => flags.inverse = true,
            22 => {
                flags.bold = false;
                flags.dim = false;
            }
            23 => flags.italic = false,
            24 => flags.underline = false,
            27 => flags.inverse = false,
            30..=37 => *fg = theme::ANSI_16[(code - 30) as usize],
            38 => {
                if let Some(color) = parse_extended_color(sub, &mut iter) {
                    *fg = color;
                }
            }
            39 => *fg = theme::FG_DEFAULT,
            40..=47 => *bg = Some(theme::ANSI_16[(code - 40) as usize]),
            48 => {
                if let Some(color) = parse_extended_color(sub, &mut iter) {
                    *bg = Some(color);
                }
            }
            49 => *bg = None,
            90..=97 => *fg = theme::ANSI_16[(code - 90 + 8) as usize],
            100..=107 => *bg = Some(theme::ANSI_16[(code - 100 + 8) as usize]),
            _ => {}
        }
    }
}
