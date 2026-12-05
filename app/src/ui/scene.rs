//! The small picture beside a step, drawn from what the step is and how it
//! ended.

use super::{Center, Draw, A};
use crate::canvas::{blend, with_opacity, Color};
use crate::maintenance::{Outcome, StepKind};

impl Draw<'_> {
    pub(super) fn step_scene(
        &mut self,
        area: A,
        kind: StepKind,
        outcome: Outcome,
        t: f32,
        demo: bool,
    ) {
        let p = self.palette;
        let t = t.clamp(0., 1.);
        let color = match outcome {
            Outcome::Pending => p.accent,
            Outcome::Skipped => p.muted,
            Outcome::Unavailable => p.warning,
            Outcome::Success | Outcome::AlreadyPresent => p.good,
            Outcome::Failure | Outcome::Denied => p.bad,
        };
        self.canvas.panel(area, 10., p.window, Some(p.outline));
        let mid_y = area.y + area.h * 0.45;
        if outcome == Outcome::Unavailable {
            let (x, _) = area.center();
            self.circle(x, mid_y, 17., blend(color, p.panel, (36. + 24. * t) as u32));
            for offset in [-4., 4.] {
                self.line(
                    (x + offset, mid_y - 6.),
                    (x + offset, mid_y + 6.),
                    color,
                    2.,
                );
            }
            self.scene_caption(area, x, self.t("Unavailable", "Недоступно"));
            return;
        }
        let (left, right) = (area.x + area.w * 0.21, area.x + area.w * 0.79);
        let scale = (area.h / 112.).clamp(0.58, 1.1);
        match kind {
            StepKind::Vin => {
                let (center, _) = area.center();
                for index in 0..4 {
                    let slot = A::new(center + (index as f32 - 2.) * 34., mid_y - 16., 28., 32.);
                    let filled = t * 4. >= (index + 1) as f32;
                    self.canvas.panel(
                        slot,
                        6.,
                        p.raised,
                        Some(if filled { color } else { p.outline }),
                    );
                    let digit = ["1", "2", "3", "4"][index];
                    if filled {
                        self.text(slot, digit, 14, true, color, Center);
                    }
                }
                self.scene_caption(
                    area,
                    center,
                    self.t("VIN entry example", "Пример ввода VIN"),
                );
            }
            StepKind::Connection | StepKind::Reconnect => {
                let device_mode = t >= 0.55;
                self.scene_screen(left, mid_y, 52. * scale, 33. * scale, p.outline);
                self.scene_screen(
                    right,
                    mid_y,
                    74. * scale,
                    37. * scale,
                    if device_mode { color } else { p.outline },
                );
                if device_mode {
                    let link_t = ((t - 0.55) / 0.45).clamp(0., 1.);
                    self.scene_link(
                        right - 38. * scale,
                        left + 28. * scale,
                        mid_y,
                        color,
                        link_t,
                        outcome,
                    );
                    self.circle(left, mid_y, (link_t * 4.).max(1.), color);
                }
                let role = if device_mode {
                    "DEVICE"
                } else if t >= 0.25 {
                    "PIN"
                } else {
                    "HOST"
                };
                self.text(
                    A::new(right - 31. * scale, mid_y - 11., 62. * scale, 22.),
                    role,
                    10,
                    true,
                    if device_mode { color } else { p.muted },
                    Center,
                );
                self.scene_caption(area, left, self.t("PC", "ПК"));
                self.scene_caption(area, right, self.t("USB mode change", "Смена режима USB"));
            }
            StepKind::Discovery => {
                self.scene_link(
                    left + 28. * scale,
                    right - 35. * scale,
                    mid_y,
                    color,
                    t,
                    outcome,
                );
                self.scene_screen(left, mid_y, 52. * scale, 33. * scale, p.outline);
                self.scene_screen(right, mid_y, 64. * scale, 38. * scale, color);
                self.circle(left, mid_y, 3. * scale, color);
                self.scene_result(right, mid_y, scale, color, outcome, t);
                self.scene_caption(area, left, self.t("PC", "ПК"));
                self.scene_caption(area, right, self.t("Head unit", "ГУ"));
            }
            StepKind::AdbClient => {
                let pc = right - 6. * scale;
                self.scene_link(
                    left + 23. * scale,
                    pc - 61. * scale,
                    mid_y,
                    color,
                    t,
                    outcome,
                );
                for (index, label) in ["EXE", "DLL", "DLL"].iter().enumerate() {
                    let file = A::new(
                        left - 21. * scale,
                        mid_y + (index as f32 - 1.5) * 19. * scale,
                        42. * scale,
                        17. * scale,
                    );
                    let loaded = t >= 0.16 * (index + 1) as f32;
                    let edge = if loaded { color } else { p.outline };
                    self.canvas.panel(file, 4., p.raised, Some(edge));
                    self.text(file, label, 9, true, edge, Center);
                }
                self.scene_screen(pc, mid_y, 122. * scale, 47. * scale, color);
                self.text(
                    A::new(pc - 54. * scale, mid_y - 11., 77. * scale, 21.),
                    "adb version",
                    10,
                    true,
                    color,
                    Center,
                );
                self.scene_result(pc + 37. * scale, mid_y, scale, color, outcome, t);
                self.scene_caption(area, left, self.t("ADB files", "Файлы ADB"));
                self.scene_caption(area, pc, self.t("PC", "ПК"));
            }
            StepKind::AdbReady | StepKind::InstallerCheck | StepKind::InstallerVerify => {
                let (x, _) = area.center();
                self.scene_screen(x, mid_y, 152. * scale, 47. * scale, color);
                let adb = kind == StepKind::AdbReady;
                let label = if kind == StepKind::InstallerCheck && !demo {
                    self.t("ADB policy", "Допуск ADB")
                } else if !adb {
                    self.t("Installer API", "API установки")
                } else if outcome == Outcome::Success {
                    "device"
                } else {
                    self.t("ADB status", "Статус ADB")
                };
                self.text(
                    A::new(x - 62. * scale, mid_y - 11., 86. * scale, 21.),
                    label,
                    12,
                    true,
                    color,
                    Center,
                );
                self.scene_result(x + 47. * scale, mid_y, scale, color, outcome, t);
                if t < 0.75 {
                    self.progress(
                        A::new(x + 33. * scale, mid_y - 3., 25. * scale, 5.),
                        (t / 0.75).clamp(0., 1.),
                    );
                }
                let caption = if adb {
                    self.t("PC", "ПК")
                } else {
                    self.t("Head unit", "ГУ")
                };
                self.scene_caption(area, x, caption);
            }
            StepKind::InstallerRestart => {
                let (x, _) = area.center();
                let fade = 1. - 0.75 * (t * std::f32::consts::PI).sin().max(0.);
                self.scene_screen(
                    x,
                    mid_y,
                    122. * scale,
                    55. * scale,
                    blend(color, p.outline, (fade * 155.) as u32),
                );
                let radius = 13. * scale;
                self.canvas
                    .arc((x, mid_y), radius, (-90., 360.), p.outline, 2. * scale);
                if t < 0.92 || outcome == Outcome::Pending {
                    self.canvas.arc(
                        (x, mid_y),
                        radius,
                        (t * 520. - 90., 65. + 225. * t),
                        color,
                        2.4 * scale,
                    );
                    self.circle(x, mid_y, 2.3 * scale, color);
                } else {
                    self.scene_result(x, mid_y, scale, color, outcome, t);
                }
                self.scene_caption(area, x, self.t("Head unit", "ГУ"));
            }
            StepKind::InstallerPrepare | StepKind::Transfer => {
                let preparing = kind == StepKind::InstallerPrepare;
                let link_left = left + 29. * scale;
                let link_right = right - 35. * scale;
                let blocked = matches!(outcome, Outcome::Failure | Outcome::Denied);
                let travel = if blocked { 0.7 } else { 1. };
                let x = link_left + (link_right - link_left) * (t / 0.78).min(1.) * travel;
                let lift = ((t / 0.78).min(1.) * std::f32::consts::PI).sin() * 14. * scale;
                self.scene_link(link_left, link_right, mid_y, color, 0., outcome);
                self.scene_screen(left, mid_y, 52. * scale, 33. * scale, p.outline);
                self.scene_screen(
                    right,
                    mid_y,
                    67. * scale,
                    40. * scale,
                    if blocked { p.outline } else { color },
                );
                if outcome != Outcome::AlreadyPresent && (t < 0.9 || outcome != Outcome::Success) {
                    let tile = A::new(
                        x - 15. * scale,
                        mid_y - 15. * scale - lift,
                        30. * scale,
                        30. * scale,
                    );
                    self.canvas
                        .panel(tile, 6., blend(color, p.panel, 44), Some(color));
                    self.text(
                        tile,
                        if preparing {
                            self.t("SYS", "ГУ")
                        } else {
                            "APK"
                        },
                        (10. * scale).max(7.) as u8,
                        true,
                        color,
                        Center,
                    );
                }
                if t >= 0.82 {
                    self.scene_result(right, mid_y, scale, color, outcome, t);
                }
                let label = if preparing {
                    self.t("System", "Система")
                } else {
                    self.t("Package", "APK-файл")
                };
                self.scene_caption(area, left, label);
                self.scene_caption(area, right, self.t("Head unit", "ГУ"));
            }
            StepKind::ApkRead => {
                let tile = A::new(
                    left - 24. * scale,
                    mid_y - 24. * scale,
                    48. * scale,
                    48. * scale,
                );
                self.canvas.panel(tile, 6., p.raised, Some(color));
                self.text(tile, "APK", 12, true, color, Center);
                let sheet = A::new(
                    right - 40. * scale,
                    mid_y - 26. * scale,
                    80. * scale,
                    52. * scale,
                );
                self.canvas.panel(sheet, 6., p.raised, Some(p.outline));
                for (index, width) in [0.75, 0.58, 0.68].into_iter().enumerate() {
                    let reveal = (t * 3. - index as f32).clamp(0., 1.);
                    let y = sheet.y + (14. + index as f32 * 11.) * scale;
                    self.line(
                        (sheet.x + 10. * scale, y),
                        (sheet.x + (10. + 65. * width * reveal) * scale, y),
                        color,
                        2. * scale,
                    );
                }
                self.scene_caption(area, left, self.t("APK file", "APK-файл"));
                self.scene_caption(area, right, self.t("Manifest", "Манифест"));
            }
            StepKind::Inventory => {
                let (x, _) = area.center();
                self.scene_screen(x, mid_y, 164. * scale, 60. * scale, color);
                for index in 0..4 {
                    let tile = A::new(
                        x + (index as f32 - 2.) * 34. * scale,
                        mid_y - 13. * scale,
                        27. * scale,
                        26. * scale,
                    );
                    let active = t * 4. >= (index + 1) as f32;
                    let fill = if active {
                        blend(color, p.raised, 52)
                    } else {
                        p.raised
                    };
                    self.canvas
                        .panel(tile, 5., fill, Some(if active { color } else { p.outline }));
                }
                self.scene_caption(area, x, self.t("Installed apps", "Приложения на ГУ"));
            }
            StepKind::Admission => {
                let (x, _) = area.center();
                let radius = 22. * scale;
                self.canvas
                    .arc((x, mid_y), radius, (-90., 360.), p.outline, 2. * scale);
                self.canvas
                    .arc((x, mid_y), radius, (-90., t * 360.), color, 3. * scale);
                self.scene_result(x, mid_y, scale, color, outcome, t);
                self.scene_caption(area, x, self.t("Approval check", "Проверка допуска"));
            }
            StepKind::Install => {
                let (x, _) = area.center();
                self.scene_screen(x, mid_y, 168. * scale, 61. * scale, color);
                let tile = A::new(
                    x - 54. * scale,
                    mid_y - 17. * scale,
                    34. * scale,
                    34. * scale,
                );
                self.canvas.panel(
                    tile,
                    6.,
                    blend(color, p.raised, (t * 97.) as u32),
                    Some(color),
                );
                self.progress(A::new(x - 9. * scale, mid_y - 2., 60. * scale, 5.), t);
                self.scene_result(
                    x + 58. * scale,
                    mid_y - 10. * scale,
                    scale * 0.75,
                    color,
                    outcome,
                    t,
                );
                self.scene_caption(area, x, self.t("Installation", "Установка"));
            }
            StepKind::AppCheck => {
                let shift = 13. * scale * (1. - t);
                for (x, label) in [
                    (left + shift, "APK"),
                    (right - shift, self.t("Head unit", "ГУ")),
                ] {
                    let area = A::new(
                        x - 31. * scale,
                        mid_y - 17. * scale,
                        62. * scale,
                        34. * scale,
                    );
                    self.canvas.panel(area, 6., p.raised, Some(color));
                    self.text(area, label, 11, true, color, Center);
                }
                let (x, _) = area.center();
                self.scene_result(x, mid_y, scale, color, outcome, t);
                self.scene_caption(
                    area,
                    x,
                    self.t("Match package versions", "Сверка версий пакета"),
                );
            }
            StepKind::Summary => {
                let (x, _) = area.center();
                for index in 0..3 {
                    let amount = ((t * 3. - index as f32) * 2.).clamp(0., 1.);
                    let y = mid_y + (index as f32 - 1.) * 17. * scale;
                    let line = A::new(x - 64. * scale, y - 7. * scale, 128. * scale, 14. * scale);
                    self.canvas.panel(line, 4., p.raised, Some(p.outline));
                    if amount > 0. {
                        let tone = blend(color, p.raised, (amount * 255.) as u32);
                        self.circle(line.x + 9. * scale, y, 3. * scale, tone);
                        self.line(
                            (line.x + 20. * scale, y),
                            (line.x + (20. + 87. * amount) * scale, y),
                            tone,
                            2. * scale,
                        );
                    }
                }
                self.scene_caption(area, x, self.t("Package results", "Результаты по пакетам"));
            }
        }
    }

    fn scene_screen(&mut self, x: f32, y: f32, width: f32, height: f32, edge: Color) {
        let p = self.palette;
        let screen = A::new(x - width * 0.5, y - height * 0.5, width, height);
        self.canvas.panel(screen, 7., p.raised, Some(edge));
        self.canvas.panel(screen.inset(4., 4.), 4., p.window, None);
        self.line(
            (x - width * 0.12, screen.bottom() + 3.),
            (x + width * 0.12, screen.bottom() + 3.),
            edge,
            1.4,
        );
    }

    fn scene_link(
        &mut self,
        left: f32,
        right: f32,
        y: f32,
        color: Color,
        t: f32,
        outcome: Outcome,
    ) {
        let p = self.palette;
        self.line((left, y), (right, y), p.outline, 1.3);
        let distance = (right - left)
            * if outcome == Outcome::Failure {
                0.48
            } else {
                1.
            };
        let x = left + distance * t;
        if t > 0. {
            self.line((left, y), (x, y), blend(color, p.outline, 140), 1.7);
            self.circle(x, y, 7., with_opacity(color, 0.24));
            self.circle(x, y, 3.3, color);
        }
    }

    fn scene_result(&mut self, x: f32, y: f32, scale: f32, color: Color, outcome: Outcome, t: f32) {
        if t < 0.75 {
            return;
        }
        let s = scale;
        match outcome {
            Outcome::Success | Outcome::AlreadyPresent => {
                self.line((x - 6. * s, y), (x - 2. * s, y + 4. * s), color, 2.2 * s);
                self.line(
                    (x - 2. * s, y + 4. * s),
                    (x + 7. * s, y - 5. * s),
                    color,
                    2.2 * s,
                );
            }
            Outcome::Failure | Outcome::Denied => {
                self.line(
                    (x - 5. * s, y - 5. * s),
                    (x + 5. * s, y + 5. * s),
                    color,
                    2. * s,
                );
                self.line(
                    (x - 5. * s, y + 5. * s),
                    (x + 5. * s, y - 5. * s),
                    color,
                    2. * s,
                );
            }
            Outcome::Pending | Outcome::Skipped | Outcome::Unavailable => {
                self.circle(x, y, 2.7 * s, color);
            }
        }
    }

    fn scene_caption(&mut self, area: A, center: f32, label: &str) {
        self.text(
            A::new(center - 63., area.bottom() - 21., 126., 15.),
            label,
            10,
            false,
            self.palette.muted,
            Center,
        );
    }
}
