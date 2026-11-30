//! The colours a theme is made of and the vector glyphs the widgets draw.

use super::*;

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub(super) window: Color,
    pub(super) panel: Color,
    pub(super) raised: Color,
    pub(super) outline: Color,
    pub(super) text: Color,
    pub(super) muted: Color,
    pub(super) accent: Color,
    pub(super) accent_ink: Color,
    pub(super) accent_panel: Color,
    pub(super) hero_top: Color,
    pub(super) good: Color,
    pub(super) warning: Color,
    pub(super) bad: Color,
}

impl Palette {
    pub(super) fn for_theme(theme: Theme) -> Self {
        // Graphite and Amber palette roles follow Desktop Radio (GPLv3).
        let graphite = Self {
            window: rgb(0x10151e),
            panel: rgb(0x182130),
            raised: rgb(0x202c3f),
            outline: rgb(0x2c3b51),
            text: rgb(0xeff4fc),
            muted: rgb(0xb1c1d6),
            accent: rgb(0xadc9fa),
            accent_ink: rgb(0x162b4d),
            accent_panel: rgb(0x253a5a),
            hero_top: rgb(0x24344d),
            good: rgb(0xa2dac1),
            warning: rgb(0xf2cc90),
            bad: rgb(0xf5ada5),
        };
        match theme {
            Theme::Graphite => graphite,
            Theme::Amber => Self {
                accent: rgb(0xf6cf80),
                accent_ink: rgb(0x352407),
                accent_panel: rgb(0x463623),
                hero_top: rgb(0x362d28),
                ..graphite
            },
        }
    }
}

pub fn window_background(theme: Theme) -> Color {
    Palette::for_theme(theme).window
}

impl Draw<'_> {
    pub(super) fn icon(&mut self, icon: Icon, (x, y): (f32, f32), color: Color) {
        let mut line = |a: (f32, f32), b: (f32, f32)| {
            self.icon_line(x, y, a, b, color);
        };
        match icon {
            Icon::Close => {
                line((-5., -5.), (5., 5.));
                line((-5., 5.), (5., -5.));
            }
        }
    }

    fn icon_line(&mut self, x: f32, y: f32, a: (f32, f32), b: (f32, f32), color: Color) {
        self.line((x + a.0, y + a.1), (x + b.0, y + b.1), color, 1.55);
    }

    pub(super) fn line(&mut self, a: (f32, f32), b: (f32, f32), color: Color, width: f32) {
        self.canvas.line(a, b, color, width);
    }

    pub(super) fn circle(&mut self, x: f32, y: f32, radius: f32, color: Color) {
        self.canvas.circle(x, y, radius, color);
    }
}
