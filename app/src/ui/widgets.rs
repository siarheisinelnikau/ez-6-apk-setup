//! The widgets every screen is built from: buttons, fields, switches, the
//! progress bar and the scroll thumb, with the helpers they share.

use super::*;

impl Draw<'_> {
    pub(super) fn t<'a>(&self, english: &'a str, russian: &'a str) -> &'a str {
        self.language.text(english, russian)
    }

    pub(super) fn hit(&mut self, action: Action, area: A) {
        self.hits.push(Hit { area, action });
    }

    pub(super) fn surround(&mut self, area: A, radius: f32, action: Action) {
        if self.focus == Some(action) {
            let p = self.palette;
            self.canvas.panel(area, radius, 0, Some(p.text));
        }
    }

    pub(super) fn text(
        &mut self,
        area: A,
        text: &str,
        size: u8,
        bold: bool,
        color: Color,
        align: Align,
    ) {
        self.canvas.text(area, text, size, bold, color, align);
    }

    pub(super) fn card(&mut self, area: A) {
        self.canvas
            .panel(area, 16., self.palette.panel, Some(self.palette.outline));
    }

    pub(super) fn field(&mut self, area: A, action: Action, text: &str, placeholder: &str) {
        let p = self.palette;
        let focused = self.focus == Some(action);
        self.canvas.panel(
            area,
            8.,
            if focused { p.raised } else { p.window },
            Some(if focused { p.accent } else { p.outline }),
        );
        let (shown, color) = if text.is_empty() {
            (placeholder, p.muted)
        } else {
            (text, p.text)
        };
        self.text(area.inset(12., 0.), shown, 14, false, color, Left);
        self.hit(action, area);
    }

    pub(super) fn choice(&mut self, area: A, action: Action, text: &str, active: bool, size: u8) {
        self.button(area, action, text, active, true, size);
    }

    pub(super) fn button(
        &mut self,
        area: A,
        action: Action,
        text: &str,
        primary: bool,
        enabled: bool,
        size: u8,
    ) {
        let p = self.palette;
        let hot = enabled && self.hot == Some(action);
        let pressed = enabled && self.pressed == Some(action);
        let (fill, ink, edge) = if !enabled {
            (p.panel, blend(p.muted, p.window, 170), p.outline)
        } else if primary {
            (
                if hot {
                    blend(rgb(0xffffff), p.accent, 35)
                } else {
                    p.accent
                },
                p.accent_ink,
                p.accent,
            )
        } else {
            (if hot { p.raised } else { p.panel }, p.text, p.outline)
        };
        let fill = if pressed {
            blend(p.window, fill, 45)
        } else {
            fill
        };
        let label = A::new(
            area.x + 5.,
            area.y + (if pressed { 1. } else { 0. }),
            area.w - 10.,
            area.h,
        );
        self.canvas.panel(area, 8., fill, Some(edge));
        self.text(label, text, size, true, ink, Center);
        if enabled {
            self.surround(area.inset(3., 3.), 5., action);
            self.hit(action, area);
        }
    }

    pub(super) fn icon_button(
        &mut self,
        area: A,
        action: Action,
        icon: Icon,
        selected: bool,
        enabled: bool,
    ) {
        let p = self.palette;
        let pressed = enabled && self.pressed == Some(action);
        let surface = if selected {
            p.accent
        } else if pressed {
            blend(p.accent, p.panel, 36)
        } else if enabled && self.hot == Some(action) {
            p.raised
        } else if enabled {
            p.panel
        } else {
            p.window
        };
        self.canvas.panel(
            area,
            11.,
            surface,
            Some(if selected { p.accent } else { p.outline }),
        );
        let color = if selected {
            p.accent_ink
        } else if enabled {
            p.text
        } else {
            blend(p.muted, p.window, 170)
        };
        let (x, y) = area.center();
        self.icon(icon, (x, y + (if pressed { 1. } else { 0. })), color);
        if enabled {
            self.surround(area.inset(3., 3.), 8., action);
            self.hit(action, area);
        }
    }

    pub(super) fn check_mark(&mut self, area: A, checked: bool) {
        let p = self.palette;
        self.canvas.panel(
            area,
            4.,
            if checked { p.accent } else { p.window },
            Some(if checked { p.accent } else { p.muted }),
        );
        if checked {
            let a = (area.x + 4., area.y + 9.);
            let b = (area.x + 8., area.y + 13.);
            let c = (area.x + 14., area.y + 5.);
            self.line(a, b, p.accent_ink, 1.8);
            self.line(b, c, p.accent_ink, 1.8);
        }
    }

    pub(super) fn switch(&mut self, area: A, hit_area: A, action: Action, on: bool) {
        let p = self.palette;
        let radius = area.h / 2.;
        self.canvas
            .panel(area, radius, if on { p.accent } else { p.outline }, None);
        let knob_x = if on {
            area.right() - radius
        } else {
            area.x + radius
        };
        let (_, y) = area.center();
        self.circle(
            knob_x,
            y,
            radius - 3.,
            if on { p.accent_ink } else { p.muted },
        );
        self.surround(area.inset(2., 2.), radius.min(8.), action);
        self.hit(action, hit_area);
    }

    pub(super) fn progress(&mut self, area: A, fraction: f32) {
        let p = self.palette;
        self.canvas.panel(area, 2.5, p.outline, None);
        let width = area.w * fraction.clamp(0., 1.);
        if width > 0. {
            self.canvas
                .panel(A::new(area.x, area.y, width, area.h), 2.5, p.accent, None);
        }
    }

    pub(super) fn scrollbar(
        &mut self,
        bar: Scrollbar,
        drag: Action,
        back: Action,
        forward: Action,
    ) {
        let p = self.palette;
        let Scrollbar { track, thumb, .. } = bar;
        self.canvas.panel(track, 2., p.outline, None);
        self.canvas.panel(
            thumb,
            2.,
            if self.hot == Some(drag) {
                p.accent
            } else {
                p.muted
            },
            None,
        );
        let left = track.x - 5.;
        let width = track.w + 10.;
        self.hit(drag, A::new(left, thumb.y, width, thumb.h));
        if thumb.y > track.y {
            self.hit(back, A::new(left, track.y, width, thumb.y - track.y));
        }
        if thumb.bottom() < track.bottom() {
            self.hit(
                forward,
                A::new(left, thumb.bottom(), width, track.bottom() - thumb.bottom()),
            );
        }
    }

    pub(super) fn logo(&mut self, area: A) {
        if let Some(icon) = self.brand_icon {
            self.canvas.brand_icon(area, icon);
            return;
        }
        let p = self.palette;
        self.canvas.panel(
            area,
            10.,
            p.accent_panel,
            Some(blend(p.accent, p.outline, 82)),
        );
        let (x, y) = area.center();
        self.canvas
            .panel(A::new(x - 12., y - 9., 24., 16.), 3., 0, Some(p.accent));
        self.line((x - 6., y + 11.), (x + 6., y + 11.), p.accent, 1.5);
        self.line((x, y - 5.), (x, y + 3.), p.accent, 1.5);
        self.line((x - 3., y), (x, y + 3.), p.accent, 1.5);
        self.line((x, y + 3.), (x + 3., y), p.accent, 1.5);
    }
}
