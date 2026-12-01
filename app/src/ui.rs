//! Drawing the window from a `View`. A render reports the areas it drew as
//! hit targets; it never decides what a click means, and it never reads
//! anything the view model did not put in front of it.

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

mod code_dialog;
mod home;
mod installed;
mod logs;
mod maintenance;
mod palette;
mod scene;
mod settings;
mod splash;
mod widgets;
pub use installed::{INSTALLED_ROWS, INSTALLED_VISIBLE};
pub use palette::window_background;
use palette::Palette;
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

impl Draw<'_> {}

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
