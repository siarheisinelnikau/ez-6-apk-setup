use crate::apk;
use crate::appearance::{Language, Theme};
use crate::canvas::{
    blend, rgb, with_opacity,
    Align::{self, *},
    Area, BrandIcon, Canvas, Color,
};
use crate::maintenance::{
    Outcome, Progress, StepKind, INSTALLER_CHECK, INVENTORY, RECONNECT, STEPS, USB_DEVICE,
};
use crate::model::{format_size, ApkNotice, CodeLength, Device, DeviceNotice};
use crate::pin;

mod installed;
mod scene;
mod splash;
pub use installed::{INSTALLED_ROWS, INSTALLED_VISIBLE};
pub use splash::StartupArt;

pub const WIDTH: i32 = 1096;
pub const HEIGHT: i32 = 654;
pub const WORKSPACE_TOP: f32 = 24.;
const LEFT_WIDTH: f32 = 648.;
const CONTENT_WIDTH: f32 = 24. + LEFT_WIDTH + 24.;
const LOGS_WIDTH: f32 = WIDTH as f32 - CONTENT_WIDTH - 24.;
const PANEL_BOTTOM: f32 = 572.;
const FOOTER_Y: f32 = 596.;
pub const WINDOW_GRIP: Area = Area::new(CONTENT_WIDTH, FOOTER_Y, 224., 40.);

const PIN_CARD: Area = Area::new(24., WORKSPACE_TOP, LEFT_WIDTH, 132.);
pub const DEVICE_CARD: Area = Area::new(24., 168., LEFT_WIDTH, 72.);
const CURRENT_CARD: Area = Area::new(24., 252., LEFT_WIDTH, 143.);
pub const APPS_CARD: Area = Area::new(24., 407., LEFT_WIDTH, PANEL_BOTTOM - 407.);
pub const APPS_VISIBLE: usize = 4;
const APK_ROW_SPACING: f32 = 28.;
pub const APPS_ROWS: Area = Area::new(
    40.,
    444.,
    LEFT_WIDTH - 32.,
    APPS_VISIBLE as f32 * APK_ROW_SPACING,
);
pub const LOGS_CARD: Area = Area::new(
    CONTENT_WIDTH,
    WORKSPACE_TOP,
    LOGS_WIDTH,
    PANEL_BOTTOM - WORKSPACE_TOP,
);
const LOGS_ROWS: Area = Area::new(
    CONTENT_WIDTH + 14.,
    70.,
    LOGS_WIDTH - 28.,
    PANEL_BOTTOM - 84.,
);
pub const LOG_COLUMNS: usize = 44;
const LOG_LINE: f32 = 16.;
const PROGRESS_ROWS: usize = 6;

pub fn log_rows(confirming: bool) -> Area {
    let extra = if confirming { 110. } else { 0. };
    Area::new(
        LOGS_ROWS.x,
        LOGS_ROWS.y + extra,
        LOGS_ROWS.w,
        LOGS_ROWS.h - extra,
    )
}

pub fn logs_visible(confirming: bool) -> usize {
    (log_rows(confirming).h / LOG_LINE) as usize
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Settings,
    Installed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Close,
    DeviceSettings,
    AppSettings,
    OpenInstalled,
    InstalledRefresh,
    InstalledSelect(usize),
    InstalledBackup,
    InstalledRemove,
    InstalledConfirm,
    InstalledCancel,
    InstalledShowBackups,
    Language(Language),
    Theme(Theme),
    StartupCheck,
    RefreshDevice,
    AddApks,
    RemoveApk(usize),
    SaveSettings,
    CopyLogs,
    ClearLogs,
    ConfirmClearLogs,
    CancelClearLogs,
    UpdateCheck,
    UpdateInstall,
    Vin(usize),
    Password,
    /// The prefix the engineering menu code is calculated with.
    Prefix,
    OpenProgress,
    OpenCode,
    /// Copy one of the three offered engineering menu codes.
    CopyPin(usize),
    DialogClose,
    ProgressResult(Outcome),
    ProgressNext,
    ProgressShowSummary,
    ProgressRetry,
    ProgressReset,
    #[cfg(debug_assertions)]
    ProgressMode,
    ProgressInspect(usize),
    EnterVin,
    OpenApkList,
    ReplayScene,
    CheckProgressAdb,
    CancelProgressCheck,
    CodeLength(CodeLength),
    ServiceCode,
    CodePaste,
    CodeClear,
    ScrollApps(i32),
    ScrollThumbApps,
    ScrollInstalled(i32),
    ScrollThumbInstalled,
    ScrollLogs(i32),
    ScrollThumbLogs,
}

impl Action {
    pub fn is_text_input(self) -> bool {
        matches!(
            self,
            Self::Vin(_) | Self::ServiceCode | Self::Password | Self::Prefix
        )
    }

    pub fn tabbable(self) -> bool {
        !matches!(
            self,
            Self::ScrollThumbApps
                | Self::ScrollThumbInstalled
                | Self::ScrollThumbLogs
                | Self::ScrollApps(_)
                | Self::ScrollInstalled(_)
                | Self::ScrollLogs(_)
        )
    }

    pub fn is_scroll_thumb(self) -> bool {
        matches!(
            self,
            Self::ScrollThumbApps | Self::ScrollThumbInstalled | Self::ScrollThumbLogs
        )
    }
}

pub struct Hit {
    pub area: Area,
    pub action: Action,
}

pub struct Scrollbar {
    pub track: Area,
    pub thumb: Area,
    pub last: usize,
}

impl Scrollbar {
    pub fn new(area: Area, count: usize, visible: usize, top: usize) -> Option<Self> {
        let last = count.saturating_sub(visible);
        if last == 0 {
            return None;
        }
        let track = Area::new(area.right() - 4., area.y + 3., 4., area.h - 9.);
        let length = (track.h * visible as f32 / count as f32).max(21.);
        let offset = (track.h - length) * top.min(last) as f32 / last as f32;
        let thumb = Area::new(track.x, track.y + offset, track.w, length);
        Some(Self { track, thumb, last })
    }

    pub fn top_for(&self, pointer_y: f32, grab_offset: f32) -> usize {
        let travel = self.track.h - self.thumb.h;
        let fraction = ((pointer_y - grab_offset - self.track.y) / travel).clamp(0., 1.);
        (fraction * self.last as f32).round() as usize
    }
}

#[derive(Clone, Default)]
pub enum UpdateDisplay {
    #[default]
    Blank,
    Checking,
    Current,
    Unpublished,
    Unconfigured,
    Failed,
    Available(String),
    Downloading(u8),
    Restarting,
    InstallFailed,
    RestartFailed,
}

#[derive(Clone, Copy)]
struct Palette {
    window: Color,
    panel: Color,
    raised: Color,
    outline: Color,
    text: Color,
    muted: Color,
    accent: Color,
    accent_ink: Color,
    accent_panel: Color,
    hero_top: Color,
    good: Color,
    warning: Color,
    bad: Color,
}

impl Palette {
    fn for_theme(theme: Theme) -> Self {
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

pub struct ModalFrame {
    pub entrance: f32,
    pub emphasis: f32,
    pub completion: f32,
    pub scene: f32,
}

#[derive(Clone, Copy)]
pub struct ProgressView<'a> {
    pub state: Progress,
    pub demo: bool,
    pub can_return_home: bool,
    pub checking: bool,
    pub installing: bool,
    pub checked_device: Option<&'a Device>,
    pub inspected_step: Option<usize>,
    pub check_cancelled: bool,
    pub package_checking: bool,
    pub package_report: Option<&'a apk::PackageReport>,
}

pub enum DialogView<'a> {
    Progress(ProgressView<'a>),
    ServiceCode {
        length: CodeLength,
        code: &'a str,
        paste_failed: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogCopyFeedback {
    Copied,
    Failed,
}

pub struct View<'a> {
    pub page: Page,
    pub startup: bool,
    pub startup_art: Option<&'a StartupArt>,
    pub brand_icon: Option<&'a BrandIcon>,
    pub language: Language,
    pub theme: Theme,
    pub dialog: Option<DialogView<'a>>,
    pub motion: ModalFrame,
    pub progress: Progress,
    /// Whether the workflow on screen is the demo rather than a head unit run.
    pub demo: bool,
    pub code_length: CodeLength,
    pub vin_digits: &'a [u8],
    /// The engineering menu codes for the three days around today on the head
    /// unit's clock, for the VIN that is typed in.
    pub pins: &'a pin::Pins,
    pub password: &'a str,
    pub prefix: &'a str,
    /// Which of the three offered codes is on the clipboard right now.
    pub copied_pin: Option<usize>,
    pub settings_saved: bool,
    pub device: &'a Device,
    pub removal: &'a crate::removal::State,
    pub device_notice: Option<DeviceNotice>,
    pub scanning: bool,
    pub opening_settings: bool,
    pub check_on_startup: bool,
    pub apks: &'a [apk::Apk],
    pub reading_apks: bool,
    pub package_report: Option<&'a apk::PackageReport>,
    pub summary: Option<ApkNotice>,
    pub logs: &'a [String],
    pub logs_top: usize,
    pub log_copy_feedback: Option<LogCopyFeedback>,
    pub confirm_clear_logs: bool,
    pub apps_top: usize,
    pub update: &'a UpdateDisplay,
    pub hot: Option<Action>,
    pub pressed: Option<Action>,
    pub focus: Option<Action>,
}

pub fn render(canvas: &mut Canvas, view: &View<'_>) -> Vec<Hit> {
    let palette = Palette::for_theme(view.theme);
    canvas.clear(palette.window);
    let mut draw = Draw {
        canvas,
        hits: Vec::new(),
        hot: view.hot,
        pressed: view.pressed,
        focus: view.focus,
        brand_icon: view.brand_icon,
        palette,
        language: view.language,
    };
    if view.startup {
        draw.splash(view.motion.scene, view.startup_art);
    } else {
        match &view.dialog {
            Some(DialogView::Progress(progress)) => {
                draw.maintenance_workspace(*progress, &view.motion);
                if progress.can_return_home {
                    draw.choice(
                        A::new(24., FOOTER_Y, 158., 40.),
                        Action::DialogClose,
                        draw.t("Back to home", "На главную"),
                        false,
                        12,
                    );
                }
            }
            dialog => {
                match view.page {
                    Page::Home => draw.home(view),
                    Page::Settings => draw.settings(view),
                    Page::Installed => draw.installed(view),
                }
                draw.footer(view);
                if let Some(DialogView::ServiceCode {
                    length,
                    code,
                    paste_failed,
                }) = dialog
                {
                    draw.hits.clear();
                    draw.service_code_overlay(*length, code, *paste_failed, &view.motion);
                }
                draw.card(LOGS_CARD);
            }
        }
        if view.motion.entrance < 1.
            && !matches!(&view.dialog, Some(DialogView::ServiceCode { .. }))
        {
            draw.canvas.panel(
                A::new(24., LOGS_CARD.y, LEFT_WIDTH, LOGS_CARD.h),
                16.,
                with_opacity(palette.window, 0.35 * (1. - view.motion.entrance)),
                None,
            );
        }
        draw.logs(view);
        draw.logo(A::new(WINDOW_GRIP.x, FOOTER_Y + 6., 28., 28.));
        draw.text(
            A::new(WINDOW_GRIP.x + 38., FOOTER_Y, WINDOW_GRIP.w - 38., 40.),
            "EZ-6 APK Setup",
            14,
            true,
            palette.muted,
            Left,
        );
    }
    if !view.startup || view.motion.scene >= 0.10 {
        draw.icon_button(
            A::new(WIDTH as f32 - 64., FOOTER_Y, 40., 40.),
            Action::Close,
            Icon::Close,
            false,
        );
    }
    if view.startup {
        draw.open_splash(view.motion.scene);
    }
    draw.hits
}

type A = Area;

struct Draw<'d> {
    canvas: &'d mut Canvas,
    hits: Vec<Hit>,
    hot: Option<Action>,
    pressed: Option<Action>,
    focus: Option<Action>,
    brand_icon: Option<&'d BrandIcon>,
    palette: Palette,
    language: Language,
}

impl Draw<'_> {
    fn t<'a>(&self, english: &'a str, russian: &'a str) -> &'a str {
        self.language.text(english, russian)
    }

    fn hit(&mut self, action: Action, area: A) {
        self.hits.push(Hit { area, action });
    }

    fn surround(&mut self, area: A, radius: f32, action: Action) {
        if self.focus == Some(action) {
            let p = self.palette;
            self.canvas.panel(area, radius, 0, Some(p.text));
        }
    }

    fn text(&mut self, area: A, text: &str, size: u8, bold: bool, color: Color, align: Align) {
        self.canvas.text(area, text, size, bold, color, align);
    }

    fn card(&mut self, area: A) {
        self.canvas
            .panel(area, 16., self.palette.panel, Some(self.palette.outline));
    }

    fn field(&mut self, area: A, action: Action, text: &str, placeholder: &str) {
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

    fn choice(&mut self, area: A, action: Action, text: &str, active: bool, size: u8) {
        self.button(area, action, text, active, true, size);
    }

    fn button(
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

    fn icon_button(&mut self, area: A, action: Action, icon: Icon, selected: bool) {
        let p = self.palette;
        let pressed = self.pressed == Some(action);
        let surface = if selected {
            p.accent
        } else if pressed {
            blend(p.accent, p.panel, 36)
        } else if self.hot == Some(action) {
            p.raised
        } else {
            p.panel
        };
        self.canvas.panel(
            area,
            11.,
            surface,
            Some(if selected { p.accent } else { p.outline }),
        );
        let color = if selected { p.accent_ink } else { p.text };
        let (x, y) = area.center();
        self.icon(icon, (x, y + (if pressed { 1. } else { 0. })), color);
        self.surround(area.inset(3., 3.), 8., action);
        self.hit(action, area);
    }

    fn switch(&mut self, area: A, hit_area: A, action: Action, on: bool) {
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

    fn logo(&mut self, area: A) {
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

    fn home(&mut self, view: &View<'_>) {
        self.pin(view);
        self.device(view);
        self.current_step(view.progress, view.demo, &view.motion);
        self.apps(view);
    }

    fn pin(&mut self, view: &View<'_>) {
        let p = self.palette;
        self.canvas.gradient_panel(
            PIN_CARD,
            16.,
            p.hero_top,
            p.panel,
            blend(p.accent, p.outline, 56),
        );
        self.text(
            A::new(42., PIN_CARD.y + 12., 246., 24.),
            self.t("Head unit setup", "Подключение ГУ"),
            16,
            true,
            p.text,
            Left,
        );
        self.text(
            A::new(299., PIN_CARD.y + 15., 191., 20.),
            self.t("Head unit time · UTC+8", "Время ГУ · UTC+8"),
            12,
            false,
            p.muted,
            Right,
        );
        self.choice(
            A::new(PIN_CARD.right() - 166., PIN_CARD.y + 9., 149., 32.),
            Action::OpenCode,
            &format!(
                "{} · {}",
                self.t("Enter code", "Ввести код"),
                view.code_length
                    .exact()
                    .map_or(self.t("Any", "Любая").to_owned(), |n| n.to_string())
            ),
            false,
            12,
        );
        self.text(
            A::new(42., PIN_CARD.y + 43., 175., 20.),
            self.t("Last 4 VIN digits", "Последние 4 цифры VIN"),
            12,
            false,
            p.muted,
            Left,
        );
        let first_missing = view
            .vin_digits
            .iter()
            .position(|digit| !digit.is_ascii_digit());
        for (index, digit) in view.vin_digits.iter().enumerate() {
            let area = A::new(42. + index as f32 * 43., PIN_CARD.y + 70., 36., 42.);
            let action = Action::Vin(index);
            let focused = view.focus == Some(action);
            let needed = !view.demo
                && view.progress.kind() == Some(StepKind::Vin)
                && first_missing == Some(index);
            self.canvas.panel(
                area,
                7.,
                if focused { p.raised } else { p.window },
                Some(if focused || needed {
                    p.accent
                } else {
                    p.outline
                }),
            );
            let shown = if digit.is_ascii_digit() {
                (*digit as char).to_string()
            } else {
                "–".to_owned()
            };
            self.text(area, &shown, 19, true, p.text, Center);
            self.hit(action, area);
        }
        self.line(
            (231., PIN_CARD.y + 45.),
            (231., PIN_CARD.bottom() - 20.),
            p.outline,
            1.,
        );
        // A code printed for yesterday keeps working until the head unit
        // rolls its own date over, so the three days are offered together.
        let vin_ready = view.vin_digits.iter().all(u8::is_ascii_digit);
        let labels = [
            self.t("Yesterday", "Вчера"),
            self.t("Today", "Сегодня"),
            self.t("Tomorrow", "Завтра"),
        ];
        let code_width = (PIN_CARD.right() - 18. - 251. - 14.) / 3.;
        for (index, ((date, value), label)) in view.pins.items.iter().zip(labels).enumerate() {
            let x = 251. + index as f32 * (code_width + 7.);
            let today = index == 1;
            let short_date = date.get(5..).unwrap_or(date);
            self.text(
                A::new(x, PIN_CARD.y + 43., code_width, 20.),
                &format!("{label} · {short_date}"),
                12,
                today,
                p.muted,
                Center,
            );
            let area = A::new(x, PIN_CARD.y + 70., code_width, 42.);
            let copied = view.copied_pin == Some(index);
            let hovered = vin_ready && self.hot == Some(Action::CopyPin(index));
            self.canvas.panel(
                area,
                7.,
                if copied || today {
                    p.accent_panel
                } else {
                    p.window
                },
                Some(if copied {
                    p.accent
                } else if today || hovered {
                    blend(p.accent, p.outline, 92)
                } else {
                    p.outline
                }),
            );
            let shown = if vin_ready { value.as_str() } else { "—" };
            // A twelve character code of a newer firmware is twice as wide as
            // the eight character one this box was laid out for, so the code
            // shrinks until it fits instead of losing its end to an ellipsis.
            let size = self.canvas.fitting_size(shown, 21, true, area.w - 16.);
            self.text(
                area,
                shown,
                size,
                true,
                if !vin_ready {
                    p.muted
                } else if today || copied {
                    p.accent
                } else {
                    p.text
                },
                Center,
            );
            if vin_ready {
                self.hit(Action::CopyPin(index), area);
            }
        }
    }

    fn device(&mut self, view: &View<'_>) {
        let p = self.palette;
        self.card(DEVICE_CARD);
        let (ink, title, detail) = match view.device {
            Device::Checking => (
                p.muted,
                self.t("Checking connection", "Проверка подключения"),
                self.t("Looking for ADB.", "Проверяем доступность ADB."),
            ),
            Device::Unavailable => (
                p.bad,
                self.t("ADB unavailable", "ADB недоступен"),
                self.t(
                    "Select Refresh to look for ADB again.",
                    "Нажмите «Обновить», чтобы повторить поиск ADB.",
                ),
            ),
            Device::ScanFailed => (
                p.bad,
                self.t("ADB check failed", "Ошибка опроса ADB"),
                self.t("See Log for details.", "Подробности в журнале."),
            ),
            Device::Disconnected => (
                p.muted,
                self.t("Head unit disconnected", "ГУ не подключено"),
                self.t(
                    "Enable USB Device on the head unit and connect the cable.",
                    "Включите USB Device на ГУ и подключите кабель.",
                ),
            ),
            Device::Multiple => (
                p.warning,
                self.t(
                    "Multiple devices connected",
                    "Подключено несколько устройств",
                ),
                self.t(
                    "Leave only one head unit connected.",
                    "Оставьте подключённым одно головное устройство.",
                ),
            ),
            Device::Unauthorized => (
                p.warning,
                self.t("ADB reports unauthorized", "ADB сообщает unauthorized"),
                self.t(
                    "Check the head unit connection and refresh the status.",
                    "Проверьте подключение ГУ и обновите статус.",
                ),
            ),
            Device::Offline => (
                p.warning,
                self.t("Device is offline", "Устройство не отвечает"),
                self.t(
                    "Reconnect the cable and refresh the status.",
                    "Переподключите кабель и обновите статус.",
                ),
            ),
            Device::Ready(_) => (
                p.good,
                self.t("Head unit connected", "ГУ подключено"),
                self.t(
                    "Change the language and time zone in Head unit settings.",
                    "Язык и часовой пояс доступны в настройках ГУ.",
                ),
            ),
        };
        let detail = if view.opening_settings {
            self.t(
                "Opening system settings on the head unit…",
                "Открываем системные настройки на экране ГУ…",
            )
        } else {
            match view.device_notice {
                Some(DeviceNotice::ConnectOne) => self.t(
                    "Connect one head unit over ADB and select Refresh.",
                    "Подключите одно ГУ по ADB и нажмите «Обновить».",
                ),
                Some(DeviceNotice::SettingsOpened) => self.t(
                    "Settings opened on the head unit.",
                    "Настройки открыты на экране ГУ.",
                ),
                Some(DeviceNotice::SettingsFailed) => self.t(
                    "Could not open settings. See Log for details.",
                    "Не удалось открыть настройки ГУ. Подробности в журнале.",
                ),
                None => detail,
            }
        };
        let refresh = A::new(DEVICE_CARD.right() - 110., DEVICE_CARD.y + 18., 92., 36.);
        let settings = A::new(refresh.x - 152., refresh.y, 144., refresh.h);
        let text_width = settings.x - 78.;
        self.circle(49., DEVICE_CARD.y + 24., 4., ink);
        self.text(
            A::new(64., DEVICE_CARD.y + 11., text_width, 25.),
            title,
            15,
            true,
            p.text,
            Left,
        );
        for (row, text) in wrap_line(detail, 49).iter().take(2).enumerate() {
            self.text(
                A::new(64., DEVICE_CARD.y + 36. + row as f32 * 15., text_width, 16.),
                text,
                12,
                false,
                p.muted,
                Left,
            );
        }
        self.button(
            settings,
            Action::DeviceSettings,
            if view.opening_settings {
                self.t("Opening…", "Открываем…")
            } else {
                self.t("Language, time zone", "Язык, часовой пояс")
            },
            false,
            !view.scanning && !view.opening_settings,
            12,
        );
        self.button(
            refresh,
            Action::RefreshDevice,
            if view.scanning {
                self.t("Checking…", "Проверяем…")
            } else {
                self.t("Refresh", "Обновить")
            },
            false,
            !view.scanning && !view.opening_settings,
            13,
        );
    }

    fn apps(&mut self, view: &View<'_>) {
        let p = self.palette;
        self.card(APPS_CARD);
        self.text(
            A::new(42., APPS_CARD.y + 6., 105., 25.),
            self.t("APK files", "Файлы APK"),
            15,
            true,
            p.text,
            Left,
        );
        let detail = match view.summary {
            _ if view.reading_apks => self
                .t("Reading APK manifests…", "Читаем манифесты APK…")
                .to_owned(),
            Some(ApkNotice::PickerFailed) => self
                .t(
                    "Could not open the APK picker.",
                    "Не удалось открыть окно выбора APK.",
                )
                .to_owned(),
            Some(ApkNotice::Imported { added, skipped }) => format!(
                "{} {added} · {} {skipped}",
                self.t("Added", "Добавлено"),
                self.t("Skipped", "Пропущено")
            ),
            None => self
                .t("Installation unavailable", "Установка недоступна")
                .to_owned(),
        };
        self.text(
            A::new(150., APPS_CARD.y + 7., 207., 23.),
            &detail,
            11,
            false,
            p.warning,
            Left,
        );
        if !view.apks.is_empty() {
            let size: u64 = view.apks.iter().map(|apk| apk.size).sum();
            self.text(
                A::new(360., APPS_CARD.y + 7., 151., 23.),
                &format!(
                    "{} {} · {}",
                    self.t("Files:", "Файлов:"),
                    view.apks.len(),
                    format_size(size, self.language)
                ),
                11,
                false,
                p.muted,
                Right,
            );
        }
        self.button(
            A::new(APPS_CARD.right() - 154., APPS_CARD.y + 4., 136., 29.),
            Action::AddApks,
            self.t("Add APKs…", "Добавить APK…"),
            false,
            !view.reading_apks,
            12,
        );
        if view.apks.is_empty() {
            self.canvas.panel(APPS_ROWS, 8., p.window, Some(p.outline));
            self.text(
                APPS_ROWS.inset(12., 0.),
                self.t(
                    "Add APKs to inspect package names and versions.",
                    "Добавьте APK, чтобы проверить имена пакетов и версии.",
                ),
                12,
                false,
                p.muted,
                Center,
            );
            return;
        }

        let scrollbar = Scrollbar::new(APPS_ROWS, view.apks.len(), APPS_VISIBLE, view.apps_top);
        for (index, item) in view
            .apks
            .iter()
            .enumerate()
            .skip(view.apps_top)
            .take(APPS_VISIBLE)
        {
            let row = A::new(
                APPS_ROWS.x,
                APPS_ROWS.y + (index - view.apps_top) as f32 * APK_ROW_SPACING,
                APPS_ROWS.w - 14.,
                25.,
            );
            self.canvas.panel(row, 7., p.window, Some(p.outline));
            self.text(
                A::new(row.x + 11., row.y, 192., row.h),
                &item.name,
                12,
                true,
                p.text,
                Left,
            );
            let (label, tone) = match &item.metadata {
                Ok(metadata) => {
                    if let Some(report) = view.package_report {
                        let (detail, color) = match report.status(item) {
                            apk::Installed::Match => (
                                self.t("Version matches", "Версия совпадает").to_owned(),
                                p.good,
                            ),
                            apk::Installed::Missing => (
                                self.t("Missing on head unit", "Нет на ГУ").to_owned(),
                                p.warning,
                            ),
                            apk::Installed::Different(version) => (
                                format!("{} {version}", self.t("On head unit:", "На ГУ:")),
                                p.warning,
                            ),
                            apk::Installed::Unknown => (
                                self.t("Version unconfirmed", "Версия не подтверждена")
                                    .to_owned(),
                                p.muted,
                            ),
                        };
                        (format!("{} · {detail}", metadata.package), color)
                    } else {
                        let label = match metadata.version() {
                            Some(version) => format!("{} · {version}", metadata.package),
                            None => format!(
                                "{} · {}",
                                metadata.package,
                                self.t("version unknown", "версия не указана")
                            ),
                        };
                        (label, p.muted)
                    }
                }
                Err(_) => (
                    self.t("Unreadable APK · see Log", "Ошибка APK · см. журнал")
                        .to_owned(),
                    p.bad,
                ),
            };
            self.text(
                A::new(row.x + 216., row.y, row.w - 331., row.h),
                &label,
                11,
                false,
                tone,
                Left,
            );
            self.text(
                A::new(row.right() - 107., row.y, 68., row.h),
                &item.size_text(self.language),
                11,
                false,
                p.muted,
                Right,
            );
            self.icon_button(
                A::new(row.right() - 29., row.y + 2., 23., 21.),
                Action::RemoveApk(index),
                Icon::Close,
                false,
            );
        }
        if let Some(scrollbar) = scrollbar {
            self.scrollbar(
                scrollbar,
                Action::ScrollThumbApps,
                Action::ScrollApps(-(APPS_VISIBLE as i32)),
                Action::ScrollApps(APPS_VISIBLE as i32),
            );
        }
    }

    fn scrollbar(&mut self, bar: Scrollbar, drag: Action, back: Action, forward: Action) {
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

    fn logs(&mut self, view: &View<'_>) {
        let p = self.palette;
        let y = LOGS_CARD.y + 10.;
        let clear = A::new(LOGS_ROWS.right() - 69., y, 69., 30.);
        let copy = A::new(clear.x - 100., y, 94., 30.);
        self.text(
            A::new(LOGS_ROWS.x, y, copy.x - LOGS_ROWS.x - 8., 30.),
            self.t("Command log", "Команды и ответы"),
            17,
            true,
            p.text,
            Left,
        );
        if !view.logs.is_empty() && !view.confirm_clear_logs {
            self.choice(
                copy,
                Action::CopyLogs,
                match view.log_copy_feedback {
                    Some(LogCopyFeedback::Copied) => self.t("Copied", "Скопировано"),
                    Some(LogCopyFeedback::Failed) => self.t("Retry Copy", "Повторить"),
                    None => self.t("Copy", "Копировать"),
                },
                false,
                11,
            );
            let hot = self.hot == Some(Action::ClearLogs);
            self.text(
                clear.inset(4., 0.),
                self.t("Clear…", "Очистить…"),
                10,
                false,
                if hot { p.text } else { p.muted },
                Right,
            );
            self.surround(clear, 6., Action::ClearLogs);
            self.hit(Action::ClearLogs, clear);
        }
        let rows = log_rows(view.confirm_clear_logs);
        let count = logs_visible(view.confirm_clear_logs);
        let scrollbar = Scrollbar::new(rows, view.logs.len(), count, view.logs_top);
        for (position, entry) in view.logs.iter().enumerate().skip(view.logs_top).take(count) {
            let y = rows.y + (position - view.logs_top) as f32 * LOG_LINE;
            let (time, message) = entry.split_once(' ').unwrap_or(("", entry.as_str()));
            self.text(
                A::new(rows.x, y, 48., LOG_LINE),
                time,
                10,
                false,
                p.muted,
                Left,
            );
            let command = message.starts_with("> ");
            self.text(
                A::new(rows.x + 51., y, rows.w - 65., LOG_LINE),
                message,
                11,
                command,
                if command { p.accent } else { p.text },
                Left,
            );
        }
        if view.logs.is_empty() {
            self.text(
                rows.inset(0., 40.),
                self.t("No log entries yet", "Записей пока нет"),
                14,
                false,
                p.muted,
                Center,
            );
        }
        if view.confirm_clear_logs {
            self.clear_log_confirmation();
        }
        if view.log_copy_feedback == Some(LogCopyFeedback::Failed) {
            self.text(
                A::new(LOGS_ROWS.x, LOGS_CARD.bottom() - 21., LOGS_ROWS.w, 16.),
                self.t(
                    "Could not copy the log. Try again.",
                    "Не удалось скопировать журнал. Повторите.",
                ),
                11,
                false,
                p.bad,
                Left,
            );
        }
        if let Some(bar) = scrollbar {
            self.scrollbar(
                bar,
                Action::ScrollThumbLogs,
                Action::ScrollLogs(-(count as i32)),
                Action::ScrollLogs(count as i32),
            );
        }
    }

    fn clear_log_confirmation(&mut self) {
        let p = self.palette;
        let area = A::new(LOGS_ROWS.x, LOGS_ROWS.y - 4., LOGS_ROWS.w, 107.);
        self.canvas.panel(area, 10., p.raised, Some(p.outline));
        self.text(
            A::new(area.x + 13., area.y + 10., area.w - 26., 29.),
            self.t("Clear the command log?", "Очистить журнал команд?"),
            13,
            true,
            p.text,
            Left,
        );
        self.choice(
            A::new(area.x + 13., area.y + 55., 106., 34.),
            Action::CancelClearLogs,
            self.t("Cancel", "Отмена"),
            false,
            12,
        );
        self.choice(
            A::new(area.right() - 119., area.y + 55., 106., 34.),
            Action::ConfirmClearLogs,
            self.t("Clear log", "Очистить"),
            false,
            12,
        );
    }

    fn settings(&mut self, view: &View<'_>) {
        let p = self.palette;
        let appearance = A::new(24., 66., 282., 245.);
        let engineering = A::new(318., appearance.y, LEFT_WIDTH - 294., appearance.h);
        let updates = A::new(24., 324., LEFT_WIDTH, PANEL_BOTTOM - 324.);
        let engineering_x = engineering.x + 18.;
        let engineering_width = engineering.w - 36.;
        let update_width = updates.w - 36.;
        self.text(
            A::new(24., WORKSPACE_TOP, LEFT_WIDTH, 32.),
            self.t("Preferences", "Параметры установщика"),
            23,
            true,
            p.text,
            Left,
        );
        self.card(appearance);
        self.card(engineering);
        self.text(
            A::new(42., appearance.y + 15., appearance.w - 36., 24.),
            self.t("Appearance", "Внешний вид"),
            16,
            true,
            p.text,
            Left,
        );
        self.text(
            A::new(42., appearance.y + 48., appearance.w - 36., 20.),
            self.t("Language", "Язык"),
            12,
            true,
            p.muted,
            Left,
        );
        for (index, (language, label)) in [
            (Language::English, "English"),
            (Language::Russian, "Русский"),
        ]
        .into_iter()
        .enumerate()
        {
            self.choice(
                A::new(42. + index as f32 * 127., appearance.y + 72., 119., 36.),
                Action::Language(language),
                label,
                view.language == language,
                13,
            );
        }
        self.text(
            A::new(42., appearance.y + 118., appearance.w - 36., 20.),
            self.t("Theme", "Тема"),
            12,
            true,
            p.muted,
            Left,
        );
        for (index, (theme, label)) in [
            (Theme::Graphite, self.t("Graphite", "Графит")),
            (Theme::Amber, self.t("Amber", "Янтарь")),
        ]
        .into_iter()
        .enumerate()
        {
            self.choice(
                A::new(42. + index as f32 * 127., appearance.y + 142., 119., 36.),
                Action::Theme(theme),
                label,
                view.theme == theme,
                13,
            );
        }

        self.text(
            A::new(engineering_x, engineering.y + 15., engineering_width, 24.),
            self.t("Service code", "Сервисный код"),
            16,
            true,
            p.text,
            Left,
        );
        self.text(
            A::new(engineering_x, engineering.y + 48., engineering_width, 20.),
            self.t("Code prefix", "Префикс кода"),
            12,
            true,
            p.muted,
            Left,
        );
        self.field(
            A::new(engineering_x, engineering.y + 72., engineering_width, 36.),
            Action::Prefix,
            view.prefix,
            self.t("No prefix", "Пустой префикс"),
        );
        self.text(
            A::new(engineering_x, engineering.y + 118., engineering_width, 20.),
            self.t("ADB shell password", "Пароль ADB shell"),
            12,
            true,
            p.muted,
            Left,
        );
        self.field(
            A::new(engineering_x, engineering.y + 142., engineering_width, 36.),
            Action::Password,
            view.password,
            self.t("No password", "Без пароля"),
        );
        self.text(
            A::new(engineering_x, engineering.y + 182., engineering_width, 18.),
            self.t("Service code length", "Длина сервисного кода"),
            12,
            true,
            p.muted,
            Left,
        );
        self.code_length_options(
            A::new(engineering_x, engineering.y + 205., engineering_width, 29.),
            view.code_length,
        );
        self.card(updates);
        self.text(
            A::new(42., updates.y + 16., 315., 25.),
            self.t("Updates", "Обновления"),
            16,
            true,
            p.text,
            Left,
        );
        self.text(
            A::new(updates.right() - 286., updates.y + 18., 268., 23.),
            &format!(
                "{} {}",
                self.t("Installed version", "Установлена версия"),
                env!("CARGO_PKG_VERSION")
            ),
            12,
            false,
            p.muted,
            Right,
        );
        self.text(
            A::new(42., updates.y + 55., update_width - 54., 28.),
            self.t(
                "Check for updates on startup",
                "Проверять обновления при запуске",
            ),
            14,
            false,
            p.text,
            Left,
        );
        self.switch(
            A::new(updates.right() - 60., updates.y + 58., 42., 22.),
            A::new(42., updates.y + 50., update_width, 40.),
            Action::StartupCheck,
            view.check_on_startup,
        );
        self.line(
            (42., updates.y + 95.),
            (updates.right() - 18., updates.y + 95.),
            p.outline,
            1.,
        );

        let (status, color) = match view.update {
            UpdateDisplay::Blank => (
                self.t(
                    "Check for a newer version.",
                    "Проверьте, доступна ли новая версия.",
                )
                .to_owned(),
                p.muted,
            ),
            UpdateDisplay::Checking => (
                self.t("Checking for updates…", "Проверяем обновления…")
                    .to_owned(),
                p.muted,
            ),
            UpdateDisplay::Current => (
                self.t(
                    "You have the latest version.",
                    "Установлена последняя версия.",
                )
                .to_owned(),
                p.good,
            ),
            UpdateDisplay::Unpublished => (
                self.t(
                    "No compatible releases are available yet.",
                    "Подходящих релизов пока нет.",
                )
                .to_owned(),
                p.muted,
            ),
            UpdateDisplay::Unconfigured => (
                self.t(
                    "This build has no release repository configured.",
                    "Репозиторий релизов не настроен для этой сборки.",
                )
                .to_owned(),
                p.warning,
            ),
            UpdateDisplay::Failed => (
                self.t(
                    "Could not check for updates. See Log for details.",
                    "Ошибка проверки. Подробности в журнале.",
                )
                .to_owned(),
                p.bad,
            ),
            UpdateDisplay::Available(version) => (
                format!(
                    "{} {version}",
                    self.t("Update available", "Доступна версия")
                ),
                p.good,
            ),
            UpdateDisplay::Downloading(percent) => (
                format!(
                    "{} {percent}%",
                    self.t("Downloading update…", "Загрузка обновления…")
                ),
                p.text,
            ),
            UpdateDisplay::Restarting => (self.t("Restarting…", "Перезапуск…").to_owned(), p.text),
            UpdateDisplay::InstallFailed | UpdateDisplay::RestartFailed => (
                self.t(
                    "Could not install the update. See Log for details.",
                    "Ошибка установки. Подробности в журнале.",
                )
                .to_owned(),
                p.bad,
            ),
        };
        self.text(
            A::new(42., updates.y + 110., update_width, 23.),
            &status,
            13,
            false,
            color,
            Left,
        );
        let busy = matches!(
            view.update,
            UpdateDisplay::Checking | UpdateDisplay::Downloading(_) | UpdateDisplay::Restarting
        );
        let available = matches!(
            view.update,
            UpdateDisplay::Available(_) | UpdateDisplay::InstallFailed
        );
        self.button(
            A::new(42., updates.y + 151., 204., 38.),
            Action::UpdateCheck,
            self.t("Check for updates", "Проверить обновления"),
            false,
            !busy,
            13,
        );
        if available {
            self.choice(
                A::new(257., updates.y + 151., 214., 38.),
                Action::UpdateInstall,
                self.t("Download and install", "Скачать и установить"),
                true,
                13,
            );
        }
        if let UpdateDisplay::Downloading(percent) = view.update {
            self.progress(
                A::new(42., updates.y + 207., update_width, 5.),
                f32::from(*percent) / 100.,
            );
        }
    }

    fn progress(&mut self, area: A, fraction: f32) {
        let p = self.palette;
        self.canvas.panel(area, 2.5, p.outline, None);
        let width = area.w * fraction.clamp(0., 1.);
        if width > 0. {
            self.canvas
                .panel(A::new(area.x, area.y, width, area.h), 2.5, p.accent, None);
        }
    }

    fn footer(&mut self, view: &View<'_>) {
        let p = self.palette;
        self.line((24., 582.), (PIN_CARD.right(), 582.), p.outline, 1.);
        if view.page == Page::Installed {
            self.button(
                A::new(24., FOOTER_Y, 158., 40.),
                Action::OpenInstalled,
                self.t("Back to home", "На главную"),
                false,
                !matches!(view.removal.phase, crate::removal::Phase::Running { .. }),
                12,
            );
            return;
        }
        let settings_label = match (view.page, view.update) {
            (Page::Settings, _) => self.t("Back to home", "На главную"),
            (_, UpdateDisplay::Available(_)) => self.t("Update available", "Доступно обновление"),
            _ => self.t("Preferences…", "Параметры…"),
        };
        self.choice(
            A::new(24., FOOTER_Y, 158., 40.),
            Action::AppSettings,
            settings_label,
            view.page == Page::Settings,
            12,
        );
        if view.page == Page::Settings {
            if !view.settings_saved {
                self.text(
                    A::new(198., FOOTER_Y + 2., 295., 34.),
                    self.t(
                        "Could not save preferences.",
                        "Не удалось сохранить параметры.",
                    ),
                    13,
                    false,
                    p.bad,
                    Left,
                );
                self.choice(
                    A::new(PIN_CARD.right() - 162., FOOTER_Y, 162., 40.),
                    Action::SaveSettings,
                    self.t("Save preferences", "Сохранить"),
                    false,
                    13,
                );
            }
            return;
        }
        if view.page == Page::Home {
            self.choice(
                A::new(194., FOOTER_Y, 158., 40.),
                Action::OpenInstalled,
                self.t("Installed apps", "Приложения на ГУ"),
                false,
                12,
            );
            self.choice(
                A::new(PIN_CARD.right() - 210., FOOTER_Y, 210., 40.),
                Action::OpenProgress,
                self.t("Maintenance steps…", "Этапы обслуживания…"),
                true,
                13,
            );
        }
    }

    fn current_step(&mut self, progress: Progress, demo: bool, motion: &ModalFrame) {
        let p = self.palette;
        self.card(CURRENT_CARD);
        let scene = A::new(CURRENT_CARD.right() - 270., CURRENT_CARD.y + 9., 252., 94.);
        let text_width = scene.x - 57.;
        let neighbor_width = (CURRENT_CARD.w - 50.) * 0.5;
        if let Some(index) = progress.current() {
            let step = &STEPS[index];
            let outcome = progress.outcome();
            let (status, color) = self.step_status(outcome, true);
            let mode = if demo {
                self.t("Demo · ", "Демо · ")
            } else {
                ""
            };
            let meta = format!(
                "{mode}{} {}/{} · {status}",
                self.t("Step", "Этап"),
                index + 1,
                STEPS.len()
            );
            self.text(
                A::new(42., CURRENT_CARD.y + 7., text_width, 18.),
                &meta,
                11,
                true,
                color,
                Left,
            );
            self.text(
                A::new(42., CURRENT_CARD.y + 28., text_width, 25.),
                self.t(step.name.0, step.name.1),
                17,
                true,
                p.text,
                Left,
            );
            for (line, text) in self.t(step.purpose.0, step.purpose.1).lines().enumerate() {
                self.text(
                    A::new(
                        42.,
                        CURRENT_CARD.y + 54. + line as f32 * 16.,
                        text_width,
                        16.,
                    ),
                    text,
                    12,
                    false,
                    p.muted,
                    Left,
                );
            }
            self.step_scene(scene, step.kind, outcome, motion.scene);
            self.hit(Action::ReplayScene, scene);
        } else {
            self.text(
                A::new(42., CURRENT_CARD.y + 20., text_width, 26.),
                self.t("Report ready", "Итог готов"),
                17,
                true,
                p.good,
                Left,
            );
            self.text(
                A::new(42., CURRENT_CARD.y + 55., text_width, 24.),
                self.t(
                    "Open the steps to review the results.",
                    "Откройте этапы, чтобы посмотреть результаты.",
                ),
                12,
                false,
                p.muted,
                Left,
            );
            self.step_scene(scene, StepKind::Summary, Outcome::Success, motion.scene);
        }
        let divider = CURRENT_CARD.y + 111.;
        self.progress(A::new(42., divider - 7., text_width, 4.), motion.completion);
        self.line(
            (42., divider),
            (CURRENT_CARD.right() - 18., divider),
            p.outline,
            1.,
        );
        self.step_neighbor(
            A::new(42., divider + 6., neighbor_width, 21.),
            progress.previous(),
            self.t("Previous", "Предыдущий"),
            Left,
        );
        self.step_neighbor(
            A::new(
                CURRENT_CARD.right() - 18. - neighbor_width,
                divider + 6.,
                neighbor_width,
                21.,
            ),
            progress.next(),
            self.t("Next", "Следующий"),
            Right,
        );
    }

    fn step_neighbor(&mut self, area: A, step: Option<usize>, caption: &str, align: Align) {
        let p = self.palette;
        if let Some(index) = step {
            let step = &STEPS[index];
            let action = Action::ProgressInspect(index);
            let label = format!("{caption} · {}", self.t(step.name.0, step.name.1));
            let color = if self.hot == Some(action) {
                p.accent
            } else {
                p.text
            };
            self.text(area.inset(3., 0.), &label, 11, false, color, align);
            self.surround(area, 5., action);
            self.hit(action, area);
        } else {
            self.text(
                area.inset(3., 0.),
                &format!("{caption} · —"),
                11,
                false,
                p.muted,
                align,
            );
        }
    }

    fn step_status(&self, outcome: Outcome, current: bool) -> (&'static str, Color) {
        let p = self.palette;
        match outcome {
            Outcome::Pending if current => (self.t("Current", "Текущий"), p.accent),
            Outcome::Pending => (self.t("Waiting", "Ожидание"), p.muted),
            Outcome::Success => (self.t("Completed", "Готово"), p.good),
            Outcome::AlreadyPresent => (self.t("Already present", "Уже установлено"), p.good),
            Outcome::Skipped => (self.t("Skipped", "Пропущено"), p.muted),
            Outcome::Unavailable => (self.t("Unavailable", "Недоступно"), p.warning),
            Outcome::Failure => (self.t("Failed", "Сбой"), p.bad),
            Outcome::Denied => (self.t("Blocked", "Отклонено"), p.bad),
        }
    }

    fn service_code_overlay(
        &mut self,
        length: CodeLength,
        code: &str,
        paste_failed: bool,
        motion: &ModalFrame,
    ) {
        let p = self.palette;
        self.canvas.panel(
            A::new(0., 0., CONTENT_WIDTH, HEIGHT as f32),
            0.,
            with_opacity(rgb(0x070a0e), 0.70 * motion.entrance),
            None,
        );
        let (width, height) = (552., 326.);
        let area = A::new(
            (CONTENT_WIDTH - width) * 0.5,
            (HEIGHT as f32 - height) * 0.5 + 14. * (1. - motion.entrance),
            width,
            height,
        );
        self.canvas
            .gradient_panel(area, 18., p.raised, p.panel, blend(p.accent, p.outline, 90));
        self.code_dialog(area, length, code, paste_failed);
        self.icon_button(
            A::new(area.right() - 55., area.y + 17., 35., 35.),
            Action::DialogClose,
            Icon::Close,
            false,
        );
    }

    fn maintenance_workspace(&mut self, view: ProgressView<'_>, motion: &ModalFrame) {
        let steps = A::new(24., LOGS_CARD.y, LEFT_WIDTH, LOGS_CARD.h);
        self.card(steps);
        self.card(LOGS_CARD);
        self.maintenance_steps(steps, view, motion);
    }

    fn maintenance_steps(&mut self, area: A, view: ProgressView<'_>, motion: &ModalFrame) {
        let ProgressView {
            state: progress,
            demo,
            checking,
            installing,
            checked_device,
            inspected_step: inspected,
            check_cancelled,
            package_checking,
            package_report,
            ..
        } = view;
        let p = self.palette;
        let x = area.x + 22.;
        let y = area.y;
        let width = area.w - 44.;
        let list_width = 224.;
        let title = if demo {
            self.t("Maintenance demo", "Демо обслуживания")
        } else {
            self.t("Live checks", "Рабочие проверки")
        };
        self.text(
            A::new(x, y + 17., width - 176., 32.),
            title,
            23,
            true,
            p.text,
            Left,
        );
        #[cfg(debug_assertions)]
        if view.can_return_home {
            let label = if demo {
                self.t("Live checks", "К проверкам")
            } else {
                self.t("Try demo", "Открыть демо")
            };
            self.choice(
                A::new(area.right() - 144., y + 18., 122., 33.),
                Action::ProgressMode,
                label,
                false,
                12,
            );
        }
        let description = if demo {
            self.t(
                "Explore the simulated steps and their outcomes.",
                "Симуляция этапов и их результатов.",
            )
        } else {
            self.t(
                "VIN, ADB connection and package versions.",
                "VIN, связь с ГУ и сверка версий пакетов.",
            )
        };
        self.text(
            A::new(x, y + 54., width - 168., 23.),
            description,
            12,
            false,
            p.muted,
            Left,
        );
        self.text(
            A::new(area.right() - 182., y + 54., 160., 23.),
            &format!(
                "{} {}/{}",
                self.t("Completed", "Пройдено"),
                progress.completed(),
                STEPS.len()
            ),
            13,
            true,
            p.accent,
            Right,
        );
        self.progress(A::new(x, y + 83., width, 5.), motion.completion);

        let index = inspected.or(progress.current()).unwrap_or(STEPS.len() - 1);
        let start = index / PROGRESS_ROWS * PROGRESS_ROWS;
        for (step_index, step) in STEPS.iter().enumerate().skip(start).take(PROGRESS_ROWS) {
            let row = A::new(
                x,
                y + 107. + (step_index - start) as f32 * 53.,
                list_width,
                47.,
            );
            let active = progress.current() == Some(step_index);
            let selected = index == step_index;
            let (status, tone) = self.step_status(progress.status(step_index), active);
            let action = Action::ProgressInspect(step_index);
            let fill = if self.pressed == Some(action) {
                blend(tone, p.window, 52)
            } else if active {
                blend(tone, p.panel, 26)
            } else if self.hot == Some(action) {
                p.raised
            } else {
                p.window
            };
            let edge = if selected {
                blend(tone, p.outline, (145. + 40. * motion.emphasis) as u32)
            } else {
                p.outline
            };
            self.canvas.panel(row, 8., fill, Some(edge));
            self.surround(row.inset(2., 2.), 7., action);
            let badge = A::new(row.x + 10., row.y + 11., 24., 24.);
            self.canvas.panel(badge, 6., blend(tone, fill, 52), None);
            self.text(badge, &(step_index + 1).to_string(), 12, true, tone, Center);
            self.text(
                A::new(row.x + 44., row.y + 4., row.w - 53., 19.),
                self.t(step.name.0, step.name.1),
                12,
                selected,
                p.text,
                Left,
            );
            self.text(
                A::new(row.x + 44., row.y + 24., row.w - 53., 18.),
                status,
                11,
                false,
                tone,
                Left,
            );
            self.hit(action, row);
        }

        if STEPS.len() > PROGRESS_ROWS {
            let back = start.saturating_sub(PROGRESS_ROWS);
            let forward = start + PROGRESS_ROWS;
            self.button(
                A::new(x, y + 427., 36., 31.),
                Action::ProgressInspect(back),
                "←",
                false,
                start > 0,
                14,
            );
            self.button(
                A::new(x + list_width - 36., y + 427., 36., 31.),
                Action::ProgressInspect(forward.min(STEPS.len() - 1)),
                "→",
                false,
                forward < STEPS.len(),
                14,
            );
            self.text(
                A::new(x + 47., y + 427., list_width - 94., 31.),
                &format!(
                    "{} / {}",
                    start / PROGRESS_ROWS + 1,
                    STEPS.len().div_ceil(PROGRESS_ROWS)
                ),
                12,
                false,
                p.muted,
                Center,
            );
        }

        let detail = A::new(
            x + list_width + 14.,
            y + 107.,
            width - list_width - 14.,
            360.,
        );
        let step = &STEPS[index];
        let selected_current = progress.current() == Some(index);
        let outcome = progress.status(index);
        self.canvas.panel(detail, 12., p.raised, Some(p.outline));
        let dx = detail.x + 16.;
        let dw = detail.w - 32.;
        self.text(
            A::new(dx, detail.y + 10., dw - 115., 27.),
            self.t(step.name.0, step.name.1),
            15,
            true,
            p.text,
            Left,
        );
        self.choice(
            A::new(detail.right() - 126., detail.y + 11., 110., 25.),
            Action::ReplayScene,
            self.t("Replay scene", "Повторить сцену"),
            false,
            11,
        );
        let purpose = if !demo && step.kind == StepKind::Summary {
            self.t(
                "Review matches, missing apps, other versions\nand packages that could not be verified.",
                "Посмотрите, какие версии совпали, чего нет\nна ГУ и какие пакеты не удалось сверить.",
            )
        } else {
            self.t(step.purpose.0, step.purpose.1)
        };
        for (line, text) in purpose
            .lines()
            .flat_map(|line| wrap_line(line, 47))
            .take(3)
            .enumerate()
        {
            self.text(
                A::new(dx, detail.y + 40. + line as f32 * 16., dw, 17.),
                &text,
                12,
                false,
                p.muted,
                Left,
            );
        }
        self.step_scene(
            A::new(dx, detail.y + 90., dw, 127.),
            step.kind,
            outcome,
            motion.scene,
        );

        let adb_step = !demo && step.kind.can_check_adb();
        let ((en, ru), color) = match outcome {
            Outcome::Pending if adb_step && selected_current && check_cancelled => {
                (("Check cancelled.", "Проверка отменена."), p.muted)
            }
            Outcome::Pending if adb_step && selected_current && checking => {
                (step.pending, p.accent)
            }
            Outcome::Pending if adb_step => {
                (("Waiting to check ADB.", "Ожидает проверки ADB."), p.muted)
            }
            Outcome::Pending if selected_current && package_checking => (
                (
                    "Reading installed versions…",
                    "Читаем версии пакетов на ГУ…",
                ),
                p.accent,
            ),
            Outcome::Pending => (step.pending, p.muted),
            Outcome::Success => (step.success, p.good),
            Outcome::AlreadyPresent if adb_step => (step.success, p.good),
            Outcome::AlreadyPresent if step.kind == StepKind::InstallerCheck => (
                (
                    "The installer API is already responding.",
                    "API установки уже отвечает.",
                ),
                p.good,
            ),
            Outcome::AlreadyPresent => (
                (
                    "The expected apps are already present.",
                    "Ожидаемые приложения уже на ГУ.",
                ),
                p.good,
            ),
            Outcome::Skipped => (("This step was skipped.", "Этот этап пропущен."), p.muted),
            Outcome::Unavailable => (
                (
                    "A supported firmware installer is required.",
                    "Нужен поддерживаемый интерфейс установки.",
                ),
                p.warning,
            ),
            Outcome::Failure => (step.failure, p.bad),
            Outcome::Denied if adb_step => (step.failure, p.bad),
            Outcome::Denied => (
                (
                    "The firmware blocked this package.",
                    "Прошивка отклонила пакет.",
                ),
                p.bad,
            ),
        };
        let message = self.t(en, ru);
        let notice = A::new(dx, detail.y + 229., dw, 114.);
        self.canvas.panel(
            notice,
            8.,
            blend(color, p.panel, 15),
            Some(blend(color, p.outline, 42)),
        );
        let message_lines = wrap_line(message, 40);
        for (line, text) in message_lines.iter().enumerate() {
            self.text(
                A::new(
                    notice.x + 11.,
                    notice.y + 9. + line as f32 * 17.,
                    notice.w - 22.,
                    18.,
                ),
                text,
                12,
                true,
                color,
                Left,
            );
        }
        let package_details = !demo
            && matches!(
                step.kind,
                StepKind::Inventory | StepKind::AppCheck | StepKind::Summary
            );
        let package_counts = package_report.filter(|_| package_details).map(|report| {
            format!(
                "{} {} · {} {}\n{} {} · {} {}",
                self.t("Matching", "Совпало"),
                report.matched,
                self.t("missing", "нет на ГУ"),
                report.missing,
                self.t("Other version", "Другая версия"),
                report.different,
                self.t("unknown", "неизвестно"),
                report.unknown
            )
        });
        let hint = if package_details {
            package_counts.as_deref().or_else(|| {
                if step.kind == StepKind::Summary {
                    Some(self.t(
                        "Installed versions have yet to be verified.",
                        "Сверка версий на ГУ не завершена.",
                    ))
                } else {
                    (outcome == Outcome::Failure)
                        .then_some(self.t("See the log for details.", "Причина указана в журнале."))
                }
            })
        } else if !demo && selected_current && step.kind.can_check_adb() {
            if checking {
                checked_device
                    .map(|device| self.adb_check_detail(device))
                    .or(Some(self.t(
                        "Checking every second for up to 45 seconds.",
                        "Опрос каждую секунду, до 45 секунд.",
                    )))
            } else if outcome == Outcome::Failure {
                checked_device.map(|device| self.adb_check_detail(device))
            } else {
                None
            }
        } else {
            match outcome {
                Outcome::Denied => Some(self.t(
                    "Choose a package approved by the manufacturer.",
                    "Выберите пакет, разрешённый производителем.",
                )),
                Outcome::Failure if matches!(step.kind, StepKind::AppCheck | StepKind::Install) => {
                    Some(self.t(
                        "Check package compatibility and the message on the head unit.",
                        "Проверьте совместимость и сообщение на ГУ.",
                    ))
                }
                _ => None,
            }
        };
        if let Some(hint) = hint {
            for (line, text) in hint
                .lines()
                .flat_map(|line| wrap_line(line, 47))
                .take(3)
                .enumerate()
            {
                self.text(
                    A::new(
                        notice.x + 11.,
                        notice.y + 51. + line as f32 * 17.,
                        notice.w - 22.,
                        18.,
                    ),
                    &text,
                    11,
                    false,
                    p.muted,
                    Left,
                );
            }
        }

        let secondary = A::new(x, y + 490., 146., 42.);
        let primary = A::new(area.right() - 182., y + 490., 160., 42.);
        if progress.current().is_none() {
            self.choice(
                secondary,
                Action::ProgressReset,
                self.t("Start over", "Начать заново"),
                false,
                13,
            );
            self.choice(
                primary,
                Action::DialogClose,
                self.t("Done", "Готово"),
                true,
                13,
            );
        } else if progress.outcome().succeeded() {
            self.choice(
                secondary,
                Action::DialogClose,
                self.t("Cancel", "Отмена"),
                false,
                13,
            );
            let label = if progress.next().is_none() {
                self.t("Finish", "Завершить")
            } else {
                self.t("Next step", "Следующий этап")
            };
            self.choice(primary, Action::ProgressNext, label, true, 13);
        } else {
            match progress.outcome() {
                Outcome::Unavailable => {
                    self.choice(
                        secondary,
                        Action::DialogClose,
                        self.t("Close", "Закрыть"),
                        false,
                        13,
                    );
                    self.choice(
                        primary,
                        Action::ProgressNext,
                        self.t("Verify versions", "К сверке версий"),
                        true,
                        13,
                    );
                }
                Outcome::Pending | Outcome::Failure
                    if !demo
                        && matches!(
                            progress.kind(),
                            Some(StepKind::Inventory | StepKind::AppCheck)
                        ) =>
                {
                    let cancel = if package_checking {
                        Action::CancelProgressCheck
                    } else {
                        Action::ProgressShowSummary
                    };
                    let label = if package_checking {
                        self.t("Cancel", "Отмена")
                    } else {
                        self.t("View report", "К итогу")
                    };
                    self.choice(secondary, cancel, label, false, 13);
                    let retry = progress.outcome() == Outcome::Failure;
                    self.button(
                        primary,
                        if retry {
                            Action::ProgressRetry
                        } else {
                            Action::CheckProgressAdb
                        },
                        if package_checking {
                            self.t("Checking…", "Проверяем…")
                        } else if retry {
                            self.t("Repeat version check", "Повторить сверку")
                        } else {
                            self.t("Read versions", "Сверить версии")
                        },
                        true,
                        !package_checking,
                        13,
                    );
                }
                Outcome::Pending if !demo && progress.kind() == Some(StepKind::Vin) => {
                    self.choice(
                        primary,
                        Action::EnterVin,
                        self.t("Enter VIN", "Ввести VIN"),
                        true,
                        13,
                    );
                }
                Outcome::Pending | Outcome::Failure
                    if !demo && progress.kind() == Some(StepKind::ApkRead) =>
                {
                    self.choice(
                        secondary,
                        Action::DialogClose,
                        self.t("Close", "Закрыть"),
                        false,
                        13,
                    );
                    self.choice(
                        primary,
                        Action::OpenApkList,
                        self.t("Open APK list", "К списку APK"),
                        true,
                        13,
                    );
                }
                Outcome::Pending if !demo && progress.kind() == Some(StepKind::Reconnect) => {
                    self.choice(
                        secondary,
                        Action::CancelProgressCheck,
                        self.t("Cancel", "Отмена"),
                        false,
                        13,
                    );
                    self.button(
                        primary,
                        Action::CheckProgressAdb,
                        if checking {
                            self.t("Waiting for the head unit…", "Ждём ГУ…")
                        } else {
                            self.t("Restore USB and check", "Проверить USB и API")
                        },
                        true,
                        checking,
                        13,
                    );
                }
                Outcome::Pending
                    if !demo && progress.kind().is_some_and(StepKind::is_install_stage) =>
                {
                    self.choice(
                        secondary,
                        Action::CancelProgressCheck,
                        self.t("Cancel", "Отмена"),
                        false,
                        13,
                    );
                    let label = match progress.kind() {
                        Some(StepKind::InstallerPrepare) => {
                            self.t("Prepare the installer", "Подготовить установщик")
                        }
                        Some(StepKind::InstallerRestart) => {
                            self.t("Restart the head unit", "Перезагрузить ГУ")
                        }
                        Some(StepKind::InstallerVerify) => {
                            self.t("Verify the installer", "Проверить установщик")
                        }
                        Some(StepKind::Admission) => self.t("Check approval", "Проверить допуск"),
                        Some(StepKind::Transfer) => self.t("Transfer APKs", "Передать APK"),
                        Some(StepKind::Install) => self.t("Install APKs", "Установить APK"),
                        _ => self.t("Install", "Установить"),
                    };
                    self.button(
                        primary,
                        Action::CheckProgressAdb,
                        label,
                        true,
                        !installing,
                        13,
                    );
                }
                Outcome::Pending if !demo => {
                    let cancel = if checking {
                        Action::CancelProgressCheck
                    } else {
                        Action::DialogClose
                    };
                    self.choice(secondary, cancel, self.t("Cancel", "Отмена"), false, 13);
                    self.button(
                        primary,
                        Action::CheckProgressAdb,
                        if checking {
                            self.t("Checking…", "Проверяем…")
                        } else {
                            self.t("Check ADB", "Проверить ADB")
                        },
                        true,
                        !checking,
                        13,
                    );
                }
                Outcome::Pending => {
                    self.choice(
                        secondary,
                        Action::ProgressResult(Outcome::Failure),
                        self.t("Simulate failure", "Показать сбой"),
                        false,
                        13,
                    );
                    if progress.kind() == Some(StepKind::Admission) {
                        self.choice(
                            A::new(x + 155., y + 490., 164., 42.),
                            Action::ProgressResult(Outcome::Denied),
                            self.t("Blocked by firmware", "Отклонено прошивкой"),
                            false,
                            12,
                        );
                    }
                    if progress.kind() == Some(StepKind::Inventory) {
                        self.choice(
                            A::new(x + 168., y + 490., 154., 42.),
                            Action::ProgressResult(Outcome::AlreadyPresent),
                            self.t("Already present", "Уже установлено"),
                            false,
                            12,
                        );
                    }
                    let installer = progress.kind() == Some(StepKind::InstallerCheck);
                    if installer {
                        self.choice(
                            A::new(x + 168., y + 490., 154., 42.),
                            Action::ProgressResult(Outcome::AlreadyPresent),
                            self.t("API is responding", "API уже отвечает"),
                            false,
                            12,
                        );
                    }
                    self.choice(
                        primary,
                        Action::ProgressResult(Outcome::Success),
                        if installer {
                            self.t("Needs preparation", "Нужна подготовка")
                        } else {
                            self.t("Simulate success", "Показать успех")
                        },
                        true,
                        13,
                    );
                }
                Outcome::Failure => {
                    self.choice(
                        secondary,
                        Action::DialogClose,
                        self.t("Cancel", "Отмена"),
                        false,
                        13,
                    );
                    let retry = match progress.retry_start() {
                        Some(USB_DEVICE) => self.t("Retry connection", "Повторить подключение"),
                        Some(INSTALLER_CHECK) => {
                            self.t("Recheck installer", "Проверить установщик")
                        }
                        Some(RECONNECT) => self.t("Restore USB and check", "Проверить USB и API"),
                        Some(INVENTORY) => self.t("Recheck apps", "Перепроверить APK"),
                        _ => self.t("Retry", "Повторить"),
                    };
                    self.choice(primary, Action::ProgressRetry, retry, true, 12);
                }
                Outcome::Denied => {
                    self.choice(
                        secondary,
                        Action::ProgressReset,
                        self.t("Review APKs", "К проверке APK"),
                        false,
                        13,
                    );
                    self.choice(
                        primary,
                        Action::DialogClose,
                        self.t("Close", "Закрыть"),
                        true,
                        13,
                    );
                }
                Outcome::Success | Outcome::AlreadyPresent | Outcome::Skipped => {}
            }
        }
    }

    fn adb_check_detail(&self, device: &Device) -> &'static str {
        match device {
            Device::Ready(_) => self.t("ADB is connected.", "Подключение ADB подтверждено."),
            Device::Unauthorized => self.t(
                "ADB status is unauthorized.",
                "ADB сообщает статус unauthorized.",
            ),
            Device::Multiple => self.t(
                "Disconnect the extra devices and retry.",
                "Оставьте подключённым одно ГУ и повторите.",
            ),
            Device::Unavailable => self.t(
                "ADB is unavailable. See Log for details.",
                "ADB недоступен. Подробности в журнале.",
            ),
            Device::ScanFailed => self.t(
                "ADB check failed. See Log for details.",
                "Ошибка опроса ADB. Подробности в журнале.",
            ),
            Device::Offline => self.t(
                "ADB is offline. Wait for the head unit to reconnect.",
                "ADB не отвечает. Дождитесь подключения ГУ.",
            ),
            _ => self.t(
                "ADB did not find a device. Check the cable and USB mode.",
                "ADB не нашёл устройство. Проверьте кабель и режим USB.",
            ),
        }
    }

    fn code_dialog(&mut self, area: A, length: CodeLength, code: &str, paste_failed: bool) {
        let p = self.palette;
        let x = area.x + 24.;
        let y = area.y;
        let width = area.w - 48.;
        self.text(
            A::new(x, y + 19., width - 46., 31.),
            self.t("Service code", "Сервисный код"),
            23,
            true,
            p.text,
            Left,
        );
        self.text(
            A::new(x, y + 55., width, 24.),
            self.t(
                "Enter the code supplied by your service provider.",
                "Введите код, выданный сервисом.",
            ),
            13,
            false,
            p.muted,
            Left,
        );
        self.text(
            A::new(x, y + 92., width, 22.),
            self.t("Code length", "Длина кода"),
            12,
            true,
            p.muted,
            Left,
        );
        self.code_length_options(A::new(x, y + 117., width, 37.), length);
        self.field(
            A::new(x, y + 174., width - 120., 41.),
            Action::ServiceCode,
            code,
            self.t("Letters and digits", "Буквы и цифры"),
        );
        self.choice(
            A::new(area.right() - 132., y + 174., 108., 41.),
            Action::CodePaste,
            self.t("Paste", "Вставить"),
            false,
            13,
        );
        let (hint, color) = match length.exact() {
            _ if paste_failed => (
                self.t(
                    "Paste a code of up to 32 letters and digits.",
                    "В буфере должен быть код из букв и цифр длиной до 32.",
                )
                .to_owned(),
                p.bad,
            ),
            _ if code.is_empty() => (
                self.t(
                    "The code clears when you close this dialog.",
                    "Код очищается при закрытии окна.",
                )
                .to_owned(),
                p.muted,
            ),
            Some(expected) if code.len() != expected => (
                format!(
                    "{} {} / {expected}",
                    self.t("Characters:", "Символов:"),
                    code.len()
                ),
                p.warning,
            ),
            _ => (
                self.t(
                    "Length matches the selected format.",
                    "Длина соответствует выбранному формату.",
                )
                .to_owned(),
                p.good,
            ),
        };
        self.text(
            A::new(x, y + 222., width, 23.),
            &hint,
            13,
            false,
            color,
            Left,
        );
        self.button(
            A::new(x, y + 263., 131., 40.),
            Action::CodeClear,
            self.t("Clear code", "Очистить"),
            false,
            !code.is_empty() || paste_failed,
            13,
        );
        self.choice(
            A::new(area.right() - 155., y + 263., 131., 40.),
            Action::DialogClose,
            self.t("Done", "Готово"),
            true,
            13,
        );
    }

    fn code_length_options(&mut self, area: A, selected: CodeLength) {
        let options = [
            (CodeLength::Six, "6"),
            (CodeLength::Eight, "8"),
            (CodeLength::Twelve, "12"),
            (CodeLength::Any, self.t("Any", "Любая")),
        ];
        let width = (area.w - 24.) / 4.;
        for (index, (option, label)) in options.into_iter().enumerate() {
            self.choice(
                A::new(area.x + index as f32 * (width + 8.), area.y, width, area.h),
                Action::CodeLength(option),
                label,
                option == selected,
                12,
            );
        }
    }

    fn icon(&mut self, icon: Icon, (x, y): (f32, f32), color: Color) {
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

    fn line(&mut self, a: (f32, f32), b: (f32, f32), color: Color, width: f32) {
        self.canvas.line(a, b, color, width);
    }

    fn circle(&mut self, x: f32, y: f32, radius: f32, color: Color) {
        self.canvas.circle(x, y, radius, color);
    }
}

#[derive(Clone, Copy)]
enum Icon {
    Close,
}

pub(crate) fn wrap_line(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let size = word.chars().count();
        if size > width {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            let characters: Vec<_> = word.chars().collect();
            let mut chunks = characters.chunks(width).peekable();
            while let Some(chunk) = chunks.next() {
                if chunks.peek().is_some() {
                    lines.push(chunk.iter().collect());
                } else {
                    line.extend(chunk);
                }
            }
            continue;
        }
        if !line.is_empty() && line.chars().count() + 1 + size > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}
