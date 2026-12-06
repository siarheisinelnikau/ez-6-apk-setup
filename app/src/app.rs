//! The window and everything the operator does to it.
//!
//! `App` is the window: the Win32 handle, the timers, the state below, and
//! nothing car-specific. What the window does lives beside it in this
//! directory — `head_unit` runs the ADB commands, `actions` decides what a
//! click means, `render` draws, and `view_model` says what is drawn.
//!
//! The window, hit testing, and on-demand drawing follow Desktop Radio (GPLv3).

use std::{
    collections::BTreeMap,
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context, Result};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{
        Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND},
        Gdi::*,
    },
    System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetLocalTime},
    UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

use crate::removal::{self, Phase};
use crate::{
    adb::{self, Adb},
    apk::{Apk, Metadata, PackageReport},
    appearance::{Language, Theme},
    canvas::{Area, BrandIcon, Canvas, GdiPlus, Surface},
    http::wide,
    maintenance::{
        steps::{text, StepView},
        Outcome, Policy, Preparation, Progress, StepKind, ADB_READY, APK_READ, APP_CHECK,
        DISCOVERY, INSTALL, INVENTORY, PREPARATION, RECONNECT, STEPS, SUMMARY, USB_DEVICE,
    },
    model::{ApkNotice, CodeLength, Device, DeviceNotice, Event, Settings},
    pin,
    ui::{
        self, Action, DialogView, Hit, LogCopyFeedback, ModalFrame, Page, ProgressView, Scrollbar,
        StartupArt, UpdateDisplay, View,
    },
    updates::{self, Check, Release},
};

use clipboard::{escape_log_field, stamp, write_clipboard_text};
use mode::{Launch, Mode};
use screenshots::preview;
#[cfg(feature = "dev-tools")]
use screenshots::screenshot;
use startup::{animations_enabled, pick_apks};
#[cfg(feature = "dev-tools")]
use state::RenderStats;
use state::{
    AdbCheck, Animation, ClipboardWrite, Dialog, Events, Maintenance, Motion, PackageRequest,
    PendingLogCopy, RenderDiagnostic, StartupReveal,
};

mod actions;
mod clipboard;
mod entry;
mod head_unit;
mod input;
mod instance;
mod log;
mod messages;
mod mode;
mod pages;
mod removal_page;
mod render;
mod screenshots;
mod startup;
mod state;
#[cfg(test)]
mod tests;
mod view_model;

pub use entry::{report_failure, run};

const WAKE: u32 = WM_APP + 1;
const PICK_APKS: u32 = WM_APP + 2;
const CLOCK_TIMER: usize = 1;
const SAVE_TIMER: usize = 2;
const RENDER_TIMER: usize = 3;
const MOTION_TIMER: usize = 4;
const ADB_POLL_TIMER: usize = 5;
const SPLASH_TIMER: usize = 6;
const LOG_COPY_TIMER: usize = 7;
const SPLASH_WATCHDOG_TIMER: usize = 8;
/// One-shot: how long a copied engineering menu code stays highlighted.
const PIN_COPY_TIMER: usize = 9;
const SPLASH_DURATION: Duration = Duration::from_millis(850);
const SPLASH_ENTRANCE_DURATION: Duration = Duration::from_millis(330);
const STARTUP_REVEAL_DURATION: Duration = Duration::from_millis(240);
const PAGE_DURATION: Duration = Duration::from_millis(240);
const MOTION_DURATION: Duration = Duration::from_millis(960);
const ADB_WAIT: Duration = Duration::from_secs(45);

struct App {
    window: HWND,
    surface: Option<Surface>,
    brand_icon: Option<BrandIcon>,
    startup: bool,
    startup_art: Option<StartupArt>,
    startup_reveal: Option<StartupReveal>,
    splash_first_presented_at: Option<Instant>,
    sender: Events,
    events: Receiver<Event>,
    release: Option<Release>,
    update_cancel: Option<Arc<AtomicBool>>,
    update_restart: Option<updates::Restart>,
    adb: Option<Adb>,
    /// The emulated head unit, when the window was started with one. It owns
    /// the folder the head unit remembers everything in, so the window owns
    /// it: dropping it while a command is still running would pull the ground
    /// out from under it.
    emulator: Option<crate::adb::emulator::Head>,
    removal: removal::State,
    scanning: bool,
    opening_settings: bool,
    device_notice: Option<DeviceNotice>,
    apks: Vec<Apk>,
    reading_apks: bool,
    /// The installed apps list was asked for while the head unit was busy;
    /// it is read once the head unit is free.
    removal_deferred: bool,
    next_package_request: u64,
    next_install_request: u64,
    /// The operator asked to close while the head unit was still answering.
    /// The click is remembered so the window can go away on its own once the
    /// running operation reports back.
    close_requested: bool,
    settings: Settings,
    settings_saved: bool,
    save_pending: bool,
    vin_digits: [u8; 4],
    pins: pin::Pins,
    pin_date: time::Date,
    device: Device,
    page: Page,
    summary: Option<ApkNotice>,
    logs: Vec<String>,
    logs_top: usize,
    log_copy_feedback: Option<LogCopyFeedback>,
    /// Which of the three offered engineering menu codes is on the clipboard.
    copied_pin: Option<usize>,
    pending_log_copy: Option<PendingLogCopy>,
    confirm_clear_logs: bool,
    apps_top: usize,
    hits: Vec<Hit>,
    hot: Option<Action>,
    focus: Option<Action>,
    pressed: Option<Action>,
    drag: Option<(Action, f32)>,
    scale: f32,
    dirty: bool,
    high_surrogate: Option<u16>,
    update: UpdateDisplay,
    dialog: Option<Dialog>,
    animation: Option<Animation>,
    animate: bool,
    maintenance: Maintenance,
    inspected_step: Option<usize>,
    launch: Launch,
    diagnostic: Option<RenderDiagnostic>,
}

thread_local! {
    static APP: std::cell::RefCell<Option<App>> = const { std::cell::RefCell::new(None) };
}

fn run_message_loop(mut app: App) -> Result<()> {
    let window = app.window;
    let diagnostic = app.diagnostic.is_some();
    let show_splash = app.settings.show_splash_on_launch;
    app.startup = show_splash;
    if !show_splash {
        let (en, ru) = app.launch.greeting();
        app.log_text(en, ru);
    }
    APP.with(|state| *state.borrow_mut() = Some(app));
    let mut message = MSG::default();
    let status = unsafe {
        // The engineering menu codes roll over on the head unit's own day, so
        // the window is redrawn when that day changes even if nobody touches
        // it. Missing the change is not worth failing the start over.
        SetTimer(window, CLOCK_TIMER, 30_000, None);
        if show_splash && SetTimer(window, SPLASH_WATCHDOG_TIMER, 5_000, None) == 0 {
            with_app(App::finish_splash);
        }
        if diagnostic {
            ShowWindow(window, SW_HIDE);
            ShowWindow(window, SW_SHOWNOACTIVATE);
        } else {
            ShowWindow(window, SW_SHOW);
        }
        InvalidateRect(window, null(), 0);
        UpdateWindow(window);
        if diagnostic && !show_splash {
            with_app(|app| app.schedule_render_sample(650));
        }
        loop {
            let status = GetMessageW(&mut message, null_mut(), 0, 0);
            if status <= 0 {
                break status;
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    };
    let app = APP.with(|state| state.borrow_mut().take());
    if status < 0 {
        bail!(
            "Read the window message queue: {}",
            std::io::Error::last_os_error()
        );
    }
    if diagnostic {
        ensure!(
            message.wParam == 0 && app.is_none_or(|app| app.diagnostic.is_none()),
            "The render diagnostics did not complete successfully"
        );
    } else {
        ensure!(
            message.wParam == 0,
            "The updated window could not confirm startup"
        );
    }
    Ok(())
}

fn with_app<R>(handle: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|state| state.try_borrow_mut().ok()?.as_mut().map(handle))
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == instance::ACTIVATE {
        instance::activate(hwnd);
        return 0;
    }
    if message == WM_DESTROY {
        PostQuitMessage(0);
        return 0;
    }
    if message == PICK_APKS {
        if let Some(Some(language)) = with_app(|app| {
            (!app.reading_apks && app.dialog.is_none()).then_some(app.settings.language)
        }) {
            let paths = pick_apks(hwnd, language);
            with_app(|app| app.add_apks(paths));
        }
        return 0;
    }
    if message == WM_ERASEBKGND {
        return 1;
    }
    with_app(|app| app.message(hwnd, message, w, l))
        .flatten()
        .unwrap_or_else(|| DefWindowProcW(hwnd, message, w, l))
}

impl App {
    fn new(window: HWND, settings: Settings) -> Self {
        let (sender, events) = mpsc::channel();
        let mut app = Self {
            window,
            surface: None,
            brand_icon: None,
            startup: false,
            startup_art: None,
            startup_reveal: None,
            splash_first_presented_at: None,
            sender: Events {
                sender,
                window: window as usize,
            },
            events,
            release: None,
            update_cancel: None,
            update_restart: None,
            adb: None,
            emulator: None,
            removal: removal::State::default(),
            scanning: false,
            opening_settings: false,
            device_notice: None,
            apks: Vec::new(),
            reading_apks: false,
            removal_deferred: false,
            next_package_request: 0,
            next_install_request: 0,
            close_requested: false,
            settings,
            settings_saved: true,
            save_pending: false,
            vin_digits: [b' '; 4],
            // The codes are rebuilt from the VIN as soon as the saved
            // preferences are read; these are only what the first frame shows.
            pins: pin::pins(pin::china_date(), "", 0, pin::BASE_LENGTH),
            pin_date: pin::china_date(),
            device: Device::Checking,
            page: Page::Home,
            summary: None,
            logs: Vec::new(),
            logs_top: 0,
            log_copy_feedback: None,
            copied_pin: None,
            pending_log_copy: None,
            confirm_clear_logs: false,
            apps_top: 0,
            hits: Vec::new(),
            hot: None,
            focus: None,
            pressed: None,
            drag: None,
            scale: 1.,
            dirty: true,
            high_surrogate: None,
            update: UpdateDisplay::Blank,
            dialog: None,
            animation: None,
            animate: !window.is_null() && animations_enabled(),
            maintenance: Maintenance::default(),
            inspected_step: None,
            launch: Launch::HeadUnit,
            diagnostic: None,
        };
        app.load_vin();
        app
    }

    fn load_vin(&mut self) {
        self.vin_digits = [b' '; 4];
        if self.settings.vin.len() <= self.vin_digits.len() {
            for (slot, byte) in self.vin_digits.iter_mut().zip(self.settings.vin.bytes()) {
                if byte.is_ascii_digit() {
                    *slot = byte;
                }
            }
        }
        self.refresh_pins(pin::china_date());
        self.sync_vin_step();
    }

    /// The engineering menu code changes with the day on the head unit's own
    /// clock, so the three offered codes are rebuilt whenever the VIN, the
    /// prefix, the selected length, or that day changes.
    fn refresh_pins(&mut self, date: time::Date) {
        self.pin_date = date;
        // An "any length" preference is about accepting a code somebody else
        // issued; the code this car's own menu asks for follows the firmware
        // the prefix stands for.
        let length = self
            .settings
            .code_length
            .exact()
            .unwrap_or_else(|| pin::length_for_prefix(&self.settings.prefix));
        self.pins = pin::pins(date, &self.settings.prefix, self.vin_value(), length);
    }

    /// The head unit counts its day in China time, so the offered codes have
    /// to follow that clock rather than the one on the PC.
    fn tick_clock(&mut self) {
        let today = pin::china_date();
        if today == self.pin_date {
            return;
        }
        self.refresh_pins(today);
        self.mark_dirty();
    }

    fn sync_vin_step(&mut self) {
        let ready = self.vin_ready();
        let from = self.motion_frame().completion;
        if self.maintenance.mode.sync_vin(ready) {
            self.cancel_adb_check();
            self.cancel_package_check();
            self.cancel_install_stage();
            self.maintenance.package_report = None;
            self.maintenance.adb = None;
            self.maintenance.target_serial = None;
            self.maintenance.install_transport = None;
            self.start_motion(Motion::Step { from });
        }
    }

    fn vin_ready(&self) -> bool {
        self.vin_digits.iter().all(|digit| digit.is_ascii_digit())
    }

    /// The four VIN digits the head unit asks for, read as the number its
    /// engineering menu uses.
    fn vin_value(&self) -> u16 {
        self.vin_digits.iter().fold(0_u16, |value, digit| {
            value * 10 + digit.saturating_sub(b'0') as u16
        })
    }

    fn receive(&mut self) {
        let mut changed = false;
        while let Ok(event) = self.events.try_recv() {
            self.apply(event);
            changed = true;
        }
        if changed {
            self.mark_dirty();
        }
    }

    fn apply(&mut self, event: Event) {
        match event {
            Event::Log(entry) => self.log(entry),
            Event::PolicyReadRetry { request, attempt } => {
                if let Some(active) = self.maintenance.install.as_mut().filter(|active| {
                    active.id == request
                        && active.policy_attempt.is_some()
                        && !active.cancelled.load(Ordering::Acquire)
                }) {
                    active.policy_attempt = Some(attempt);
                    self.log_text(
                        &format!("< Policy flag unreadable. Reading again, attempt {attempt}/3."),
                        &format!("< Флаг не прочитан. Повторяем чтение, попытка {attempt}/3."),
                    );
                }
            }
            Event::AdbClientChecked(adb) => {
                if let Some(adb) = &adb {
                    self.log(format!("ADB: {}", adb.path.display()));
                }
                if self.maintenance.mode.is_live() {
                    self.maintenance
                        .steps_mut()
                        .record_adb_client(adb.is_some());
                }
                if adb.is_none() {
                    self.log_text(
                        "< No working ADB client found.",
                        "< Рабочий клиент ADB не найден.",
                    );
                }
                self.adb = adb;
            }
            Event::DeviceScan(result) => {
                self.scanning = false;
                let transport_id = match result {
                    Ok(scan) => {
                        self.device = scan.device;
                        scan.transport_id
                    }
                    Err(error) => {
                        self.log(error);
                        self.device = Device::ScanFailed;
                        None
                    }
                };
                self.invalidate_changed_install_target(transport_id);
                self.finish_adb_check();
                self.removal_device_scanned();
                self.request_progress_check();
            }
            Event::DeviceSettings(result) => {
                self.opening_settings = false;
                self.device_notice = Some(match result {
                    Ok(()) => {
                        self.log_text(
                            "< Settings opened on the head unit.",
                            "< Настройки открыты на ГУ.",
                        );
                        DeviceNotice::SettingsOpened
                    }
                    Err(error) => {
                        self.log(format!("Could not open head unit settings: {error}"));
                        DeviceNotice::SettingsFailed
                    }
                });
            }
            Event::ApkFiles(files) => {
                self.reading_apks = false;
                for file in &files {
                    match &file.metadata {
                        Ok(metadata) => {
                            let version = match (&metadata.version_name, metadata.version_code) {
                                (Some(name), Some(code)) => format!("{name} (code {code})"),
                                _ => metadata.version().unwrap_or_else(|| "—".to_owned()),
                            };
                            self.log(format!(
                                "< APK {} · {} · {}",
                                escape_log_field(&file.name),
                                escape_log_field(&metadata.package),
                                escape_log_field(&version),
                            ));
                        }
                        Err(error) => self.log(format!(
                            "< {}: {}",
                            escape_log_field(&file.path.to_string_lossy()),
                            escape_log_field(error),
                        )),
                    }
                }
                // One head unit package can only be installed from one file,
                // so a repeated package replaces the file already listed.
                let mut replaced = 0;
                for file in files {
                    if let Ok(incoming) = &file.metadata {
                        let before = self.apks.len();
                        self.apks.retain(|apk| {
                            !apk.metadata
                                .as_ref()
                                .is_ok_and(|metadata| metadata.package == incoming.package)
                        });
                        replaced += before - self.apks.len();
                    }
                    self.apks.push(file);
                }
                if replaced > 0 {
                    self.log(format!(
                        "< Replaced {replaced} APK(s) already listed for the same package"
                    ));
                }
                self.apps_top = self
                    .apps_top
                    .min(self.apks.len().saturating_sub(ui::APPS_VISIBLE));
                self.sync_apk_step();
            }
            Event::PackageVersions { request, result } => {
                self.finish_package_check(request, result)
            }
            Event::InstallStage {
                request,
                step,
                result,
            } => {
                self.finish_install_stage(request, step, result);
                self.close_once_idle();
            }
            Event::Preparation { request, result } => {
                self.finish_preparation(request, result);
                self.close_once_idle();
            }
            Event::RemovalInventory(result) => self.receive_removal_inventory(result),
            Event::RemovalProgress(stage, done, total) => {
                if let Phase::Running { cancel, .. } = &self.removal.phase {
                    self.removal.phase = Phase::Running {
                        cancel: Arc::clone(cancel),
                        stage,
                        done,
                        total,
                    };
                }
            }
            Event::RemovalDone(result) => {
                self.finish_removal(result);
                self.close_once_idle();
            }
            Event::UpdateReady(result) => {
                self.release = None;
                self.update = match result {
                    Ok(Check::Current) => UpdateDisplay::Current,
                    Ok(Check::NoRelease) => UpdateDisplay::Unpublished,
                    Ok(Check::Unconfigured) => UpdateDisplay::Unconfigured,
                    Ok(Check::New(release)) => {
                        let version = format!("v{}", release.version);
                        self.release = Some(release);
                        UpdateDisplay::Available(version)
                    }
                    Err(error) => {
                        self.log(format!("Update check: {error}"));
                        UpdateDisplay::Failed
                    }
                };
                match self.update {
                    UpdateDisplay::Current => self.log_text(
                        "< Latest version installed.",
                        "< Установлена последняя версия.",
                    ),
                    UpdateDisplay::Unpublished => self.log_text(
                        "< No compatible releases are available yet.",
                        "< Совместимых релизов пока нет.",
                    ),
                    UpdateDisplay::Unconfigured => self.log_text(
                        "< Update source is unconfigured.",
                        "< Источник обновлений не настроен.",
                    ),
                    UpdateDisplay::Available(ref version) => {
                        self.log(format!("< Update available: {version}"))
                    }
                    _ => {}
                }
            }
            Event::UpdateProgress(percent) => {
                if matches!(self.update, UpdateDisplay::Downloading(_)) {
                    self.update = UpdateDisplay::Downloading(percent);
                }
            }
            Event::UpdateDone(result) => self.finish_update_download(result),
        }
        self.resume_deferred();
    }

    /// Starts what waited for the head unit to be free.
    fn resume_deferred(&mut self) {
        if self.removal_deferred
            && !self.head_unit_busy()
            && !self.update_in_progress()
            && !self.close_requested
        {
            self.removal_deferred = false;
            if self.page == Page::Installed {
                self.refresh_removal();
            }
        }
    }

    fn visible(&self) -> bool {
        unsafe { IsWindowVisible(self.window) != 0 && IsIconic(self.window) == 0 }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        if self.visible() {
            unsafe { InvalidateRect(self.window, null(), 0) };
        }
    }
}
