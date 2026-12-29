//! Colour themes. The palette is read on every paint through `th()`, so a
//! change takes effect on the next repaint.

use serde::{Deserialize, Serialize};
use std::cell::Cell;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Base {
    #[default]
    Midnight,
    Graphite,
    Light,
    Sand,
}

impl Base {
    pub const ALL: [Base; 4] = [Base::Midnight, Base::Graphite, Base::Light, Base::Sand];

    pub fn label(self) -> &'static str {
        match self {
            Base::Midnight => "Midnight (dark)",
            Base::Graphite => "Graphite (dark)",
            Base::Light => "Light",
            Base::Sand => "Sand (light)",
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, Base::Midnight | Base::Graphite)
    }
}

// Agent colors stay independent of the user's accent and the activity heatmap.
// Use deeper shades against light surfaces to keep small chart marks visible.
impl crate::model::Provider {
    pub fn color(self) -> u32 {
        let (dark, light) = match self {
            Self::ClaudeCode => (0xFFFF914D, 0xFFD44904),
            Self::Codex => (0xFF34D399, 0xFF00845B),
            Self::OpenCode => (0xFFBD8AFF, 0xFF873DD1),
            Self::Freebuff => (0xFFFF6DA8, 0xFFCE206D),
            Self::Antigravity => (0xFF3DD5F3, 0xFF0084A7),
            Self::AntigravityCli => (0xFFB5DF45, 0xFF538607),
            Self::GeminiCli => (0xFF6397FF, 0xFF2B59D6),
        };
        if th().dark {
            dark
        } else {
            light
        }
    }
}

pub fn google_color() -> u32 {
    if th().dark {
        0xFFFFD44A
    } else {
        0xFFA77E00
    }
}

/// Accent swatches offered in the menu, besides a custom colour.
pub const ACCENTS: [(&str, u32); 6] = [
    ("Periwinkle", 0xFF8EA6FF),
    ("Teal", 0xFF2EB8A6),
    ("Violet", 0xFFA987F0),
    ("Coral", 0xFFF07F6A),
    ("Amber", 0xFFE0A63A),
    ("Rose", 0xFFE46FA8),
];

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub bg: u32,
    pub side: u32,
    pub card: u32,
    pub line: u32,
    pub hover: u32,
    pub sel: u32,
    pub field: u32,
    pub text: u32,
    pub dim: u32,
    pub faint: u32,
    pub accent: u32,
    pub danger: u32,
    pub good: u32,
    /// Menus, tooltips and toasts.
    pub raised: u32,
    pub raised_line: u32,
    /// The primary button.
    pub primary: u32,
    pub primary_hot: u32,
    pub primary_line: u32,
    /// The tile behind the logo bars.
    pub mark: u32,
    /// Hover wash over chart columns.
    pub wash: u32,
    /// Drop shadow colour (alpha is added per layer).
    pub shadow: u32,
}

/// `a` blended towards `b` by `t` (0..1), opaque.
pub fn blend(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let x = ((a >> s) & 0xFF) as f32;
        let y = ((b >> s) & 0xFF) as f32;
        ((x + (y - x) * t).round() as u32) << s
    };
    0xFF00_0000 | ch(16) | ch(8) | ch(0)
}

pub fn build(base: Base, accent: Option<u32>) -> Theme {
    let (dark, bg, side, card, line, hover, sel, field, text, dim, faint, default_accent) =
        match base {
            Base::Midnight => (
                true, 0xFF0D0F13, 0xFF12141A, 0xFF161920, 0xFF242833, 0xFF1C2029, 0xFF262C3A,
                0xFF1A1E26, 0xFFECEEF2, 0xFFB4BAC6, 0xFF858C9A, 0xFF8EA6FF,
            ),
            Base::Graphite => (
                true, 0xFF141414, 0xFF1A1A1A, 0xFF1F1F1F, 0xFF2E2E2E, 0xFF262626, 0xFF313131,
                0xFF232323, 0xFFF0F0F0, 0xFFBABABA, 0xFF8C8C8C, 0xFF2EB8A6,
            ),
            Base::Light => (
                false, 0xFFF5F6F8, 0xFFECEEF2, 0xFFFFFFFF, 0xFFDDE1E8, 0xFFEEF1F5, 0xFFE2E7F0,
                0xFFFFFFFF, 0xFF12151B, 0xFF434B59, 0xFF677083, 0xFF4F6BED,
            ),
            Base::Sand => (
                false, 0xFFF6F2EA, 0xFFEEE8DC, 0xFFFFFCF6, 0xFFE2DACB, 0xFFF1EBDF, 0xFFE8DFCE,
                0xFFFFFCF6, 0xFF231E16, 0xFF574E3F, 0xFF776D5B, 0xFFC0603A,
            ),
        };
    let accent = accent.unwrap_or(default_accent) | 0xFF00_0000;
    let (danger, good) = if dark {
        (0xFFF0716A, 0xFF4CC38A)
    } else {
        (0xFFD2433B, 0xFF1E9E63)
    };
    Theme {
        dark,
        bg,
        side,
        card,
        line,
        hover,
        sel,
        field,
        text,
        dim,
        faint,
        accent,
        danger,
        good,
        raised: if dark {
            blend(card, 0xFFFFFFFF, 0.05)
        } else {
            0xFFFFFFFF
        },
        raised_line: if dark {
            blend(line, 0xFFFFFFFF, 0.08)
        } else {
            blend(line, 0xFF000000, 0.06)
        },
        primary: blend(side, accent, if dark { 0.16 } else { 0.12 }),
        primary_hot: blend(side, accent, if dark { 0.24 } else { 0.2 }),
        primary_line: blend(side, accent, if dark { 0.32 } else { 0.35 }),
        mark: 0xFF1F2430,
        wash: if dark { 0x0CFFFFFF } else { 0x0A000000 },
        shadow: if dark { 0xFF000000 } else { 0xFF3A4252 },
    }
}

thread_local! {
    static CURRENT: Cell<Theme> = Cell::new(build(Base::Midnight, None));
}

pub fn th() -> Theme {
    CURRENT.with(|c| c.get())
}

pub fn set(t: Theme) {
    CURRENT.with(|c| c.set(t));
}

#[cfg(test)]
mod tests {
    #[test]
    fn distinct_provider_colors_in_every_theme() {
        use crate::model::Provider;
        let original = super::th();
        for base in super::Base::ALL {
            let t = super::build(base, None);
            super::set(t);
            let mut colors = vec![super::google_color()];
            for p in Provider::ALL {
                let c = p.color();
                for &other in &colors {
                    let distance: i32 = [0, 8, 16]
                        .into_iter()
                        .map(|shift| {
                            let a = ((c >> shift) & 255u32) as i32;
                            let b = ((other >> shift) & 255u32) as i32;
                            (a - b).pow(2)
                        })
                        .sum();
                    assert!(
                        distance >= 65 * 65,
                        "{base:?}: {p:?} too similar to {other:x}"
                    );
                }
                colors.push(c);
            }
        }
        super::set(original);
    }

    #[test]
    fn blends_halfway() {
        assert_eq!(super::blend(0xFF000000, 0xFFFFFFFF, 0.5), 0xFF808080);
    }

    #[test]
    fn light_themes_have_dark_text() {
        for b in super::Base::ALL {
            let t = super::build(b, None);
            assert_eq!(t.dark, b.is_dark());
            let lum = |c: u32| ((c >> 16) & 0xFF) + ((c >> 8) & 0xFF) + (c & 0xFF);
            assert_eq!(lum(t.text) > lum(t.bg), t.dark);
        }
    }
}
