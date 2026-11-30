// The window, hit testing, and on-demand drawing follow Desktop Radio (GPLv3).
#![allow(unsafe_op_in_unsafe_fn)]

use crate::removal::{self, Phase};
use crate::{
    adb::{self, Adb},
    apk::{Apk, Metadata, PackageReport},
    appearance::{Language, Theme},
    canvas::{Area, BrandIcon, Canvas, GdiPlus, Surface},
    http::wide,
    maintenance::{
        Outcome, Progress, StepKind, ADB_READY, APK_READ, APP_CHECK, DISCOVERY, INSTALL,
        INSTALLER_CHECK, INSTALLER_PREPARE, INVENTORY, STEPS, SUMMARY, TRANSFER, USB_DEVICE,
    },
    model::{self, ApkNotice, CodeLength, Device, DeviceNotice, Event, Settings},
    ui::{
        self, Action, DialogView, Hit, LogCopyFeedback, ModalFrame, Page, ProgressView, Scrollbar,
        StartupArt, UpdateDisplay, View,
    },
    updates::{self, Check, Release},
};
use anyhow::{bail, ensure, Context, Result};

mod removal_page;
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
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{
        Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND},
        Gdi::*,
    },
    System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetLocalTime},
    UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const CLASS: &str = "MazdaEZ6Installer.Window";
const WAKE: u32 = WM_APP + 1;
const PICK_APKS: u32 = WM_APP + 2;
const SAVE_TIMER: usize = 2;
const RENDER_TIMER: usize = 3;
const MOTION_TIMER: usize = 4;
const ADB_POLL_TIMER: usize = 5;
const SPLASH_TIMER: usize = 6;
const LOG_COPY_TIMER: usize = 7;
const SPLASH_WATCHDOG_TIMER: usize = 8;
const SPLASH_DURATION: Duration = Duration::from_millis(1_720);
const STARTUP_REVEAL_DURATION: Duration = Duration::from_millis(440);
const PAGE_DURATION: Duration = Duration::from_millis(240);
const MOTION_DURATION: Duration = Duration::from_millis(960);
const ADB_WAIT: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialog {
    Progress,
    Code,
}

enum Motion {
    Splash,
    StartupReveal,
    Page,
    Entrance,
    Step { from: f32 },
}

impl Motion {
    fn duration(&self) -> Duration {
        match self {
            Self::Splash => SPLASH_DURATION,
            Self::StartupReveal => STARTUP_REVEAL_DURATION,
            Self::Page => PAGE_DURATION,
            Self::Entrance | Self::Step { .. } => MOTION_DURATION,
        }
    }
}

struct Animation {
    motion: Motion,
    start: Instant,
}

struct StartupReveal {
    scene: Surface,
    workspace: Surface,
}

enum ClipboardWrite {
    Copied,
    Busy,
    Failed,
}

struct PendingLogCopy {
    text: String,
    retries: u8,
}

struct Maintenance {
    live: Progress,
    demo: Progress,
    simulation: bool,
    adb: Option<AdbCheck>,
    target_serial: Option<String>,
    package_request: Option<PackageRequest>,
    package_report: Option<PackageReport>,
    install: Option<PackageRequest>,
}

impl Default for Maintenance {
    fn default() -> Self {
        Self {
            live: Progress::live(),
            demo: Progress::default(),
            simulation: false,
            adb: None,
            target_serial: None,
            package_request: None,
            package_report: None,
            install: None,
        }
    }
}

impl Maintenance {
    fn state(&self) -> Progress {
        if self.simulation {
            self.demo
        } else {
            self.live
        }
    }

    fn state_mut(&mut self) -> &mut Progress {
        if self.simulation {
            &mut self.demo
        } else {
            &mut self.live
        }
    }
}

struct PackageRequest {
    id: u64,
    step: usize,
    cancelled: Arc<AtomicBool>,
}

impl PackageRequest {
    fn new(id: u64, step: usize) -> Self {
        Self {
            id,
            step,
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }
}

enum AdbCheck {
    Checking {
        step: usize,
        deadline: Instant,
        last: Option<Device>,
    },
    Checked {
        step: usize,
        device: Device,
    },
    Cancelled,
}

#[derive(Default)]
struct RenderStats {
    frames: u32,
    presents: u32,
    splash_presents: u32,
    reveal_presents: u32,
    reveal_frames: u32,
    reveal_raster_time: Duration,
    raster_time: Duration,
    present_time: Duration,
    motion_ticks: u32,
}

struct RenderDiagnostic {
    path: PathBuf,
    phase: usize,
    stats: RenderStats,
    splash_visible_for: Duration,
    reveal_prepare_time: Duration,
    samples: Vec<serde_json::Value>,
}

impl RenderDiagnostic {
    fn finish(self, error: Option<&str>) {
        let report = serde_json::json!({
            "backend": "GDI and GDI+ on a 32-bit DIB; BitBlt to the window",
            "pid": std::process::id(),
            "splash_visible_ms": self.splash_visible_for.as_secs_f64() * 1000.,
            "reveal_prepare_ms": self.reveal_prepare_time.as_secs_f64() * 1000.,
            "samples": self.samples,
            "error": error,
        });
        let result = std::fs::write(self.path, report.to_string());
        unsafe { PostQuitMessage(i32::from(error.is_some() || result.is_err())) };
    }
}

#[derive(Clone)]
struct Events {
    sender: Sender<Event>,
    window: usize,
}

impl Events {
    fn log(&self, entry: String) {
        self.send(Event::Log(entry));
    }

    fn send(&self, event: Event) {
        if self.sender.send(event).is_ok() {
            unsafe { PostMessageW(self.window as HWND, WAKE, 0, 0) };
        }
    }
}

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
    adb: Option<Adb>,
    removal: removal::State,
    scanning: bool,
    opening_settings: bool,
    device_notice: Option<DeviceNotice>,
    apks: Vec<Apk>,
    reading_apks: bool,
    next_package_request: u64,
    next_install_request: u64,
    settings: Settings,
    settings_saved: bool,
    save_pending: bool,
    vin_digits: [u8; 4],
    device: Device,
    page: Page,
    summary: Option<ApkNotice>,
    logs: Vec<String>,
    logs_top: usize,
    log_copy_feedback: Option<LogCopyFeedback>,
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
    service_code: String,
    paste_failed: bool,
    demo_only: bool,
    diagnostic: Option<RenderDiagnostic>,
}

thread_local! {
    static APP: std::cell::RefCell<Option<App>> = const { std::cell::RefCell::new(None) };
}

pub fn run() -> Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let action = arguments.next().unwrap_or_default();
    let action = action.to_str().context("Invalid Unicode argument")?;
    match action {
        "--apply-update" => {
            let arguments = arguments.collect::<Vec<_>>();
            if arguments.len() != 4 {
                bail!("Expected 4 arguments for --apply-update");
            }
            let encode = |value: &std::ffi::OsString| -> Result<String> {
                Ok(value
                    .to_str()
                    .context("Invalid Unicode argument")?
                    .to_owned())
            };
            let installed = PathBuf::from(&arguments[0]);
            let key = encode(&arguments[1])?;
            let pid: u32 = encode(&arguments[2])?.parse()?;
            let hash = encode(&arguments[3])?;
            let outcome = updates::apply(&installed, &key, pid, &hash);
            if let Err(error) = &outcome {
                unsafe {
                    MessageBoxW(
                        null_mut(),
                        wide(&format!("{error:#}")).as_ptr(),
                        wide("EZ-6 APK Setup Update").as_ptr(),
                        MB_OK | MB_ICONERROR,
                    )
                };
            }
            outcome
        }
        "--cleanup-update" => {
            updates::cleanup(&string_arg(&mut arguments));
            run_window(None)
        }
        "--update-failed" => {
            updates::cleanup(&string_arg(&mut arguments));
            run_window(Some(string_arg(&mut arguments)))
        }
        "--screenshot" => {
            let path = arguments
                .next()
                .context("Expected a screenshot output path")?;
            let screen = string_arg(&mut arguments);
            let scale = string_arg(&mut arguments);
            let scale = if scale.is_empty() { 1. } else { scale.parse()? };
            let appearance = parse_appearance(&mut arguments)?;
            let sample = string_arg(&mut arguments);
            let sample = (!sample.is_empty())
                .then(|| sample.parse::<f32>())
                .transpose()?;
            screenshot(&PathBuf::from(path), &screen, scale, appearance, sample)
        }
        "--demo" => {
            let appearance = parse_appearance(&mut arguments)?;
            let _gdi = GdiPlus::start()?;
            let window = create_window()?;
            let mut app = preview(window, "progress", appearance)?;
            app.demo_only = true;
            app.place(null());
            run_message_loop(app)
        }
        "--render-diagnostics" => {
            let path = arguments
                .next()
                .context("Expected a diagnostics output path")?;
            run_diagnostics(path.into())
        }
        "" => run_window(None),
        _ => bail!("Unknown arguments"),
    }
}

fn string_arg(arguments: &mut impl Iterator<Item = std::ffi::OsString>) -> String {
    arguments
        .next()
        .and_then(|value| value.to_str().map(str::to_owned))
        .unwrap_or_default()
}

fn parse_appearance(
    arguments: &mut impl Iterator<Item = std::ffi::OsString>,
) -> Result<(Language, Theme)> {
    let language = match string_arg(arguments).as_str() {
        "" | "en" => Language::English,
        "ru" => Language::Russian,
        _ => bail!("Expected a language of en or ru"),
    };
    let theme = match string_arg(arguments).as_str() {
        "" | "graphite" => Theme::Graphite,
        "amber" => Theme::Amber,
        _ => bail!("Expected a theme of graphite or amber"),
    };
    Ok((language, theme))
}

fn run_window(update_failure: Option<String>) -> Result<()> {
    let _gdi = GdiPlus::start()?;
    let window = create_window()?;
    let mut app = App::new(window, Settings::default());
    match model::load_settings() {
        Ok(Some(settings)) => {
            app.settings = settings;
            app.load_vin();
        }
        Ok(None) => {}
        Err(error) => {
            app.settings_saved = false;
            app.log(format!("Could not read preferences: {error:#}"));
        }
    }
    app.log_text("> Start Mazda EZ-6", "> Запуск Mazda EZ-6");
    app.refresh_devices();
    if let Some(error) = update_failure {
        app.update = UpdateDisplay::RestartFailed;
        app.log_text(
            "< Update failed. The previous version was reopened.",
            "< Обновление не удалось. Открыта предыдущая версия.",
        );
        if !error.is_empty() {
            app.log(format!("< Update: {error}"));
        }
    } else if app.settings.check_on_startup {
        app.check_update();
    }
    app.place(null());
    run_message_loop(app)
}

fn run_message_loop(mut app: App) -> Result<()> {
    let window = app.window;
    let diagnostic = app.diagnostic.is_some();
    app.startup = true;
    APP.with(|state| *state.borrow_mut() = Some(app));
    let mut message = MSG::default();
    let status = unsafe {
        if SetTimer(window, SPLASH_WATCHDOG_TIMER, 5_000, None) == 0 {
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
    anyhow::ensure!(
        message.wParam == 0 && app.is_none_or(|app| app.diagnostic.is_none()),
        "The render diagnostics did not complete successfully"
    );
    Ok(())
}

/// One installation stage, executed in a worker thread. Every command and
/// every head unit response goes into the log. `true` reports that the stage
/// had nothing left to do because the head unit is already where it should
/// be — only the installer check is allowed to say so.
fn install_stage(
    adb: &adb::Adb,
    serial: &str,
    password: &str,
    step: usize,
    work: &[(PathBuf, String, Option<u64>)],
    cancelled: &AtomicBool,
    log: &mut impl FnMut(String),
) -> anyhow::Result<bool> {
    match step {
        INSTALLER_CHECK => {
            adb.authorize_shell(serial, password, log)?;
            let helper = adb.helper_ready(serial, password, log)?;
            log(if helper {
                format!("< {} is in place.", adb::HELPER_DEX)
            } else {
                format!("< {} is missing — it will be uploaded.", adb::HELPER_DEX)
            });
            // The helper is in place — the deployment stage can be skipped.
            Ok(helper)
        }
        INSTALLER_PREPARE => {
            adb.deploy_helper(serial, password, log)?;
            Ok(false)
        }
        TRANSFER => {
            // The stage would otherwise report success without the head unit
            // ever seeing a byte, because there was nothing to hand it.
            ensure!(
                !work.is_empty(),
                "The version comparison left no APK to transfer"
            );
            for (path, package, _) in work {
                ensure!(
                    !cancelled.load(Ordering::Relaxed),
                    "The transfer was cancelled"
                );
                adb.push_apk(serial, path, package, log)?;
            }
            Ok(false)
        }
        INSTALL => {
            ensure!(
                !work.is_empty(),
                "The version comparison left no APK to install"
            );
            for (_, package, version_code) in work {
                ensure!(
                    !cancelled.load(Ordering::Relaxed),
                    "The installation was cancelled"
                );
                // Without a versionCode there is nothing to wait for, so the
                // helper could not tell an installed package from a rejected.
                let Some(version_code) = version_code else {
                    bail!("{package} has no versionCode — its installation cannot be verified");
                };
                let committed = adb.install_apk(serial, password, package, *version_code, log)?;
                log(format!("< {package}: committed session {committed}"));
                // The installer session reads the APK from /data/local/tmp
                // only while it commits, so the copy can go now.
                adb.remove_remote_apk(serial, password, package, log);
            }
            Ok(false)
        }
        other => bail!("Step {other} has no installation stage to run"),
    }
}

fn preview(window: HWND, screen: &str, (language, theme): (Language, Theme)) -> Result<App> {
    let log_view = matches!(
        screen,
        "populated" | "log-clear-confirm" | "log-copied" | "log-copy-failed"
    );
    let settings = Settings {
        vin: if log_view || screen == "home-vin-complete" || screen.starts_with("progress-live") {
            "1234"
        } else {
            ""
        }
        .to_owned(),
        language,
        theme,
        ..Settings::default()
    };
    let mut app = App::new(window, settings);
    app.device = Device::Disconnected;
    match screen {
        "" | "home" | "home-vin-complete" => {}
        "startup" => app.startup = true,
        "settings" => {
            app.page = Page::Settings;
            app.update = UpdateDisplay::Available("v0.2.0".to_owned());
        }
        "installed" | "installed-confirm" => {
            app.page = Page::Installed;
            app.device = Device::Ready("DEMO-HEAD-UNIT".to_owned());
            app.removal.inventory = Some(removal::Inventory {
                target: removal::Target {
                    serial: "DEMO-HEAD-UNIT".to_owned(),
                    user: 0,
                },
                packages: [
                    ("app.example.filemanager", 18),
                    ("app.example.maps", 1042),
                    ("app.example.music", 56),
                    ("app.example.podcasts", 304),
                    ("app.example.radio", 23),
                ]
                .into_iter()
                .map(|(name, version)| removal::Package {
                    name: name.to_owned(),
                    version,
                    base: format!("/data/app/{name}/base.apk"),
                })
                .collect(),
            });
            app.removal.selected.extend([1, 4]);
            if screen == "installed-confirm" {
                app.removal.phase = Phase::Confirming;
            }
        }
        "code" => {
            app.dialog = Some(Dialog::Code);
            app.settings.code_length = CodeLength::Twelve;
            app.service_code = "EXAMPLE12345".to_owned();
        }
        "progress-live-connected" | "progress-live-offline" => {
            app.dialog = Some(Dialog::Progress);
            while app
                .maintenance
                .live
                .current()
                .is_some_and(|step| step < ADB_READY)
            {
                app.maintenance.live.mark(Outcome::Success);
                app.maintenance.live.advance();
            }
            let online = screen == "progress-live-connected";
            app.maintenance.adb = Some(AdbCheck::Checked {
                step: ADB_READY,
                device: if online {
                    Device::Ready("DEMO-ADB".into())
                } else {
                    Device::Offline
                },
            });
            if !online {
                app.maintenance.live.mark(Outcome::Failure);
            } else {
                app.maintenance.live.mark(Outcome::Success);
            }
        }
        "progress-home" => {
            app.maintenance.simulation = true;
            app.maintenance.demo = demo_case(&format!("progress-{}-pending", APK_READ + 1))?;
        }
        "progress-live-checking" | "progress-live-cancelled" => {
            app.dialog = Some(Dialog::Progress);
            app.maintenance.adb = if screen == "progress-live-checking" {
                Some(AdbCheck::Checking {
                    step: USB_DEVICE,
                    deadline: Instant::now() + ADB_WAIT,
                    last: None,
                })
            } else {
                Some(AdbCheck::Cancelled)
            };
            if screen == "progress-live-checking" {
                app.apply(Event::DeviceScan(Ok(Device::Unauthorized)));
            }
        }
        "progress-live-inventory" | "progress-live-unavailable" | "progress-live-report" => {
            app.dialog = Some(Dialog::Progress);
            let target = if screen == "progress-live-inventory" {
                INVENTORY
            } else {
                INVENTORY + 1
            };
            while app
                .maintenance
                .live
                .current()
                .is_some_and(|step| step < target)
            {
                app.maintenance.live.mark(Outcome::Success);
                app.maintenance.live.advance();
            }
            app.apks
                .push(example_apk("Offline Maps.apk", "com.example.maps"));
            app.apks
                .push(example_apk("Music Player.apk", "com.example.music"));
            app.maintenance.package_report = Some(PackageReport::compare(
                &app.apks,
                BTreeMap::from([("com.example.maps".to_owned(), 1)]),
            ));
            if screen == "progress-live-inventory" {
                app.maintenance.live.mark(Outcome::Success);
            } else if screen == "progress-live-report" {
                app.maintenance.live.advance();
                app.maintenance.live.mark(Outcome::Failure);
                app.maintenance.live.show_summary();
            }
        }
        _ if log_view => {
            app.confirm_clear_logs = screen == "log-clear-confirm";
            app.log_copy_feedback = match screen {
                "log-copied" => Some(LogCopyFeedback::Copied),
                "log-copy-failed" => Some(LogCopyFeedback::Failed),
                _ => None,
            };
            app.device = Device::Ready("DEMO-HEAD-UNIT".to_owned());
            for (name, size) in [
                ("Offline Maps.apk", 85_406_720),
                ("Music Player.apk", 14_680_064),
                ("A very long navigation application file name for testing filename clipping.apk", 11_101_122),
                ("Podcast Player.apk", 31_457_280),
                ("File Manager.apk", 4_194_304),
                ("Photo Viewer.apk", 2_097_152),
            ] {
                app.apks.push(Apk {
                    name: name.to_owned(),
                    size,
                    path: name.into(),
                    metadata: Ok(Metadata {
                        package: "com.example.companion".to_owned(),
                        version_name: Some("1.0.0".to_owned()),
                        version_code: Some(1),
                    }),
                });
            }
        }
        _ if screen.starts_with("progress") => {
            app.dialog = Some(Dialog::Progress);
            app.maintenance.simulation = true;
            app.maintenance.demo = demo_case(screen)?;
        }
        _ => bail!("Unknown screenshot view"),
    }
    if app.maintenance.simulation {
        let demo = app.maintenance.demo;
        if let Some(step) = demo.previous() {
            app.log_demo_result(step, demo.status(step));
        }
        if let Some(step) = demo
            .current()
            .filter(|_| demo.outcome() != Outcome::Pending)
        {
            app.log_demo_result(step, demo.outcome());
        }
    } else if log_view || screen.starts_with("progress-live-") {
        let status = match screen {
            "progress-live-checking" => "unauthorized",
            "progress-live-offline" => "offline",
            _ => "device",
        };
        app.log("> adb version".to_owned());
        app.log("< [exit 0] Android Debug Bridge version 1.0.41".to_owned());
        app.log("> adb devices -l".to_owned());
        app.log(format!(
            "< [exit 0] List of devices attached\nDEMO-HEAD-UNIT {status}"
        ));
        if log_view {
            app.log(
                "> adb -s DEMO-HEAD-UNIT shell am start -W -a android.settings.SETTINGS".to_owned(),
            );
            app.log("< Status: ok\nActivity: com.android.settings/.Settings".to_owned());
            if app.confirm_clear_logs {
                app.focus = Some(Action::CancelClearLogs);
            }
        }
    }
    Ok(app)
}

fn example_apk(name: &str, package: &str) -> Apk {
    Apk {
        name: name.to_owned(),
        size: 8_192,
        path: name.into(),
        metadata: Ok(Metadata {
            package: package.to_owned(),
            version_name: Some("1.0.0".to_owned()),
            version_code: Some(1),
        }),
    }
}

fn demo_case(screen: &str) -> Result<Progress> {
    let mut progress = Progress::default();
    if screen == "progress" {
        return Ok(progress);
    }
    let spec = screen
        .strip_prefix("progress-")
        .context("Expected a progress case")?;
    let (prior_steps, result) = if spec == "complete" {
        (STEPS.len(), "pending")
    } else {
        let (step, result) = spec
            .split_once('-')
            .context("Expected progress-N-outcome")?;
        let step: usize = step.parse()?;
        anyhow::ensure!((1..=STEPS.len()).contains(&step), "Step out of range");
        (step - 1, result)
    };
    for _ in 0..prior_steps {
        progress.mark(Outcome::Success);
        progress.advance();
    }
    match result {
        "pending" => {}
        "retry" => {
            progress.mark(Outcome::Failure);
            progress.retry();
        }
        "success" => {
            progress.mark(Outcome::Success);
        }
        "failure" => {
            progress.mark(Outcome::Failure);
        }
        "denied" => {
            anyhow::ensure!(
                progress.mark(Outcome::Denied),
                "Only package approval supports a denial result"
            );
        }
        "present" => {
            anyhow::ensure!(
                progress.mark(Outcome::AlreadyPresent),
                "Only the inventory and installer check support a present result"
            );
        }
        _ => bail!("Expected pending, success, failure, retry, denied, or present"),
    }
    Ok(progress)
}

fn screenshot(
    path: &std::path::Path,
    screen: &str,
    scale: f32,
    appearance: (Language, Theme),
    sample: Option<f32>,
) -> Result<()> {
    anyhow::ensure!(
        (0.75..=3.).contains(&scale),
        "Screenshot scale must be between 0.75 and 3"
    );
    let _gdi = GdiPlus::start()?;
    let reveal = screen == "startup-transition";
    let mut app = preview(
        null_mut(),
        if reveal { "populated" } else { screen },
        appearance,
    )?;
    app.scale = scale;
    let width = app.pixel(ui::WIDTH as f32);
    let height = app.pixel(ui::HEIGHT as f32);
    let sample = if reveal {
        app.startup = true;
        anyhow::ensure!(
            app.render_surface(width, height, Some(1.)) && app.startup_art.is_some(),
            "Render the night scene for the startup transition"
        );
        app.startup = false;
        app.startup_art = None;
        app.prepare_startup_reveal()?;
        Some(sample.unwrap_or(0.50))
    } else {
        sample
    };
    anyhow::ensure!(
        app.render_surface(width, height, sample),
        "Render the installer screenshot"
    );
    app.surface
        .context("Missing screenshot surface")?
        .save_png(path)
}

fn run_diagnostics(path: PathBuf) -> Result<()> {
    let _gdi = GdiPlus::start()?;
    let window = create_window()?;
    let mut app = preview(window, "populated", (Language::English, Theme::Graphite))?;
    app.animate = true;
    app.place(null());
    app.diagnostic = Some(RenderDiagnostic {
        path,
        phase: 0,
        stats: RenderStats::default(),
        splash_visible_for: Duration::ZERO,
        reveal_prepare_time: Duration::ZERO,
        samples: Vec::new(),
    });
    run_message_loop(app)
}

fn create_window() -> Result<HWND> {
    let instance = unsafe { GetModuleHandleW(null()) };
    let class = wide(CLASS);
    let title = wide("EZ-6 APK Setup, Language & Time Zone");
    // MAKEINTRESOURCEW for the icon embedded by winresource.
    let icon = std::ptr::without_provenance(1);
    unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: LoadIconW(instance, icon),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            bail!("Register the installer window");
        }
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            ui::WIDTH,
            ui::HEIGHT,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            bail!("Create the installer window");
        }
        let small_icon = LoadImageW(
            instance,
            icon,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        );
        if !small_icon.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small_icon as isize);
        }
        let corner = DWMWCP_ROUND;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const corner).cast::<std::ffi::c_void>(),
            size_of_val(&corner) as u32,
        );
        Ok(hwnd)
    }
}

fn with_app<R>(handle: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|state| state.try_borrow_mut().ok()?.as_mut().map(handle))
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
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

fn pick_apks(owner: HWND, language: Language) -> Result<Vec<PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let filter = crate::http::wide("APK files\0*.apk\0");
    let title = wide(language.text("Choose APK files", "Выберите файлы APK"));
    let mut buffer = vec![0_u16; 32 * 1024];
    let mut open = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrTitle: title.as_ptr(),
        Flags: OFN_ALLOWMULTISELECT
            | OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    unsafe {
        if GetOpenFileNameW(&mut open) == 0 {
            let code = CommDlgExtendedError();
            if code == FNERR_BUFFERTOOSMALL {
                bail!(
                    "{}",
                    language.text(
                        "Too many APK files were selected. Add them in smaller batches.",
                        "Выбрано слишком много APK. Добавляйте файлы меньшими партиями.",
                    )
                );
            }
            if code != 0 {
                bail!("Windows file picker error {code:#06x}");
            }
            return Ok(Vec::new());
        }
    }
    // The buffer contains one full path or a directory followed by NUL-separated names.
    let mut parts: Vec<PathBuf> = Vec::new();
    for chunk in buffer.split(|&c| c == 0) {
        if chunk.is_empty() {
            break;
        }
        parts.push(std::ffi::OsString::from_wide(chunk).into());
    }
    if parts.len() <= 1 {
        return Ok(parts);
    }
    let directory = parts.remove(0);
    Ok(parts.into_iter().map(|name| directory.join(name)).collect())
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
            adb: None,
            removal: removal::State::default(),
            scanning: false,
            opening_settings: false,
            device_notice: None,
            apks: Vec::new(),
            reading_apks: false,
            next_package_request: 0,
            next_install_request: 0,
            settings,
            settings_saved: true,
            save_pending: false,
            vin_digits: [b' '; 4],
            device: Device::Checking,
            page: Page::Home,
            summary: None,
            logs: Vec::new(),
            logs_top: 0,
            log_copy_feedback: None,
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
            service_code: String::new(),
            paste_failed: false,
            demo_only: false,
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
        self.sync_vin_step();
    }

    fn sync_vin_step(&mut self) {
        let ready = self.vin_ready();
        let from = self.motion_frame().completion;
        if self.maintenance.live.sync_vin(ready) {
            self.cancel_adb_check();
            self.cancel_package_check();
            self.maintenance.package_report = None;
            self.maintenance.adb = None;
            self.maintenance.target_serial = None;
            if !self.maintenance.simulation {
                self.start_motion(Motion::Step { from });
            }
        }
    }

    fn log(&mut self, entry: String) {
        const MAX_ROWS: usize = 512;
        const MAX_ENTRY_ROWS: usize = 18;
        let following = self.logs_top
            == self
                .logs
                .len()
                .saturating_sub(ui::logs_visible(self.confirm_clear_logs));
        let (marker, message) = if let Some(message) = entry.strip_prefix("> ") {
            ("> ", message)
        } else if let Some(message) = entry.strip_prefix("< ") {
            ("< ", message)
        } else {
            ("", entry.as_str())
        };
        let mut characters = message.chars();
        let bounded: String = characters.by_ref().take(4096).collect();
        let mut rows = bounded
            .lines()
            .flat_map(|line| ui::wrap_line(&escape_log_field(line), ui::LOG_COLUMNS))
            .take(MAX_ENTRY_ROWS + 1)
            .collect::<Vec<_>>();
        let clipped = rows.len() > MAX_ENTRY_ROWS || characters.next().is_some();
        rows.truncate(MAX_ENTRY_ROWS);
        if clipped {
            rows.push("…".to_owned());
        }
        let time = stamp();
        self.logs
            .extend(rows.into_iter().enumerate().map(|(index, row)| {
                let time = if index == 0 { time.as_str() } else { "" };
                format!("{time} {marker}{row}")
            }));
        let dropped = self.logs.len().saturating_sub(MAX_ROWS);
        self.logs.drain(..dropped);
        self.logs_top = if following {
            self.logs
                .len()
                .saturating_sub(ui::logs_visible(self.confirm_clear_logs))
        } else {
            self.logs_top.saturating_sub(dropped)
        };
        self.mark_dirty();
    }

    fn log_text(&mut self, en: &str, ru: &str) {
        let line = if self.settings.language == Language::English {
            en
        } else {
            ru
        };
        self.log(line.to_owned());
    }

    fn log_action(&mut self, action: Action) {
        let (en, ru) = match action {
            Action::DeviceSettings => ("> Open head unit settings", "> Открыть настройки ГУ"),
            Action::AppSettings if self.page == Page::Settings => {
                ("> Back to home", "> На главную")
            }
            Action::AppSettings => ("> Open preferences", "> Открыть параметры"),
            Action::OpenInstalled => ("> Open installed apps", "> Открыть приложения на ГУ"),
            Action::InstalledRefresh => {
                ("> Refresh installed apps", "> Обновить список приложений")
            }
            Action::InstalledRemove => {
                ("> Review app removal", "> Проверить выбор перед удалением")
            }
            Action::Language(_) => ("> Change interface language", "> Изменить язык интерфейса"),
            Action::Theme(_) => ("> Change theme", "> Изменить тему"),
            Action::StartupCheck => (
                "> Change startup update check",
                "> Изменить проверку обновлений при запуске",
            ),
            Action::RefreshDevice => ("> Refresh head unit status", "> Обновить статус ГУ"),
            Action::AddApks => ("> Select APK files", "> Выбрать APK"),
            Action::SaveSettings => ("> Save preferences", "> Сохранить параметры"),
            Action::OpenProgress => ("> Open maintenance steps", "> Открыть этапы обслуживания"),
            Action::OpenCode => (
                "> Open service code entry",
                "> Открыть ввод сервисного кода",
            ),
            Action::DialogClose => ("> Close current view", "> Закрыть текущий экран"),
            Action::ProgressNext => ("> Continue workflow", "> Продолжить маршрут"),
            Action::ProgressShowSummary => ("> Open workflow report", "> Открыть итог"),
            Action::ProgressReset => ("> Restart workflow action", "> Начать действие заново"),
            #[cfg(debug_assertions)]
            Action::ProgressMode => ("> Switch test mode", "> Переключить режим проверки"),
            Action::ProgressInspect(step) if step < STEPS.len() => {
                let (en, ru) = STEPS[step].name;
                let title = if self.settings.language == Language::English {
                    en
                } else {
                    ru
                };
                self.log(format!("> {} · {title}", step + 1));
                return;
            }
            Action::EnterVin => ("> Open VIN entry", "> Перейти к вводу VIN"),
            Action::OpenApkList => ("> Open APK list", "> Перейти к списку APK"),
            Action::ReplayScene => ("> Replay step animation", "> Повторить анимацию этапа"),
            Action::CancelProgressCheck => ("> Cancel check", "> Отменить проверку"),
            Action::CodeLength(_) => ("> Change code length", "> Изменить длину кода"),
            Action::CodeClear => ("> Clear service code entry", "> Очистить поле кода"),
            _ => return,
        };
        self.log_text(en, ru);
    }

    fn log_demo_result(&mut self, index: usize, outcome: Outcome) {
        let step = &STEPS[index];
        let english = self.settings.language == Language::English;
        let local = |(en, ru)| if english { en } else { ru };
        let demo = local(("Demo", "Демо"));
        let action = match step.kind {
            StepKind::AdbClient => "adb version",
            StepKind::Discovery | StepKind::AdbReady | StepKind::Reconnect => "adb devices -l",
            _ => local(step.name),
        };
        let result = match outcome {
            Outcome::Success => step.success,
            Outcome::Failure => step.failure,
            Outcome::AlreadyPresent if step.kind == StepKind::InstallerCheck => {
                ("The installer API responds.", "API установки уже отвечает.")
            }
            Outcome::AlreadyPresent => (
                "The selected versions already match.",
                "Выбранные версии уже совпадают.",
            ),
            Outcome::Denied => ("Package approval was denied.", "Прошивка отклонила пакет."),
            _ => return,
        };
        self.log(format!("> {demo} · {action}"));
        self.log(format!("< {demo} · {}", local(result)));
    }

    fn refresh_devices(&mut self) {
        if self.scanning || self.opening_settings {
            return;
        }
        self.scanning = true;
        self.device_notice = None;
        self.mark_dirty();
        let sender = self.sender.clone();
        let adb = self.adb.clone();
        std::thread::spawn(move || {
            let mut log = |entry| sender.log(entry);
            let adb = match adb {
                Some(adb) => Some(adb),
                None => {
                    let adb = adb::locate(&mut log);
                    sender.send(Event::AdbClientChecked(adb.clone()));
                    adb
                }
            };
            let device = adb.map_or(Ok(Device::Unavailable), |adb| adb.device(&mut log));
            sender.send(Event::DeviceScan(
                device.map_err(|error| format!("{error:#}")),
            ));
        });
    }

    fn vin_ready(&self) -> bool {
        self.vin_digits.iter().all(|digit| digit.is_ascii_digit())
    }

    fn edit_settings(&mut self) {
        self.save_pending = true;
        self.mark_dirty();
        if unsafe { SetTimer(self.window, SAVE_TIMER, 250, None) } == 0 {
            self.persist();
        }
    }

    fn persist(&mut self) {
        unsafe { KillTimer(self.window, SAVE_TIMER) };
        self.save_pending = false;
        self.settings.vin = String::from_utf8_lossy(&self.vin_digits)
            .trim_end()
            .to_owned();
        self.settings_saved = match model::save_settings(&self.settings) {
            Ok(()) => true,
            Err(error) => {
                self.log(format!("Could not save preferences: {error:#}"));
                false
            }
        };
        self.mark_dirty();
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
            Event::AdbClientChecked(adb) => {
                if let Some(adb) = &adb {
                    self.log(format!("ADB: {}", adb.path.display()));
                }
                self.maintenance.live.record_adb_client(adb.is_some());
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
                match result {
                    Ok(device) => self.device = device,
                    Err(error) => {
                        self.log(error);
                        self.device = Device::ScanFailed;
                    }
                }
                self.finish_adb_check();
                self.removal_device_scanned();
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
                let incoming = files
                    .iter()
                    .filter_map(|file| file.metadata.as_ref().ok())
                    .map(|metadata| metadata.package.as_str())
                    .collect::<Vec<_>>();
                let repeated = |apk: &Apk| {
                    apk.metadata
                        .as_ref()
                        .is_ok_and(|metadata| incoming.contains(&metadata.package.as_str()))
                };
                let replaced = self.apks.iter().filter(|apk| repeated(apk)).count();
                if replaced > 0 {
                    self.apks.retain(|apk| !repeated(apk));
                    self.log(format!(
                        "< Replaced {replaced} APK(s) already listed for the same package"
                    ));
                }
                self.apks.extend(files);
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
            } => self.finish_install_stage(request, step, result),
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
            Event::RemovalDone(result) => self.finish_removal(result),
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
            Event::UpdateProgress(percent) => self.update = UpdateDisplay::Downloading(percent),
            Event::UpdateDone(result) => match result {
                Ok(()) => {
                    self.update = UpdateDisplay::Restarting;
                    if self.save_pending {
                        self.persist();
                    }
                    unsafe { PostQuitMessage(0) };
                }
                Err(error) => {
                    self.update = UpdateDisplay::InstallFailed;
                    self.log(format!("Update: {error}"));
                }
            },
        }
    }

    fn finish_adb_check(&mut self) {
        let before = self.maintenance.live.fraction();
        let Some(AdbCheck::Checking {
            step,
            deadline,
            last,
        }) = &mut self.maintenance.adb
        else {
            return;
        };
        *last = Some(self.device.clone());
        let ready = match &self.device {
            Device::Ready(serial) => Some(serial),
            _ => None,
        };
        let through = match self.device {
            Device::Multiple => Some(DISCOVERY),
            Device::Ready(_) | Device::Unauthorized | Device::Offline => Some(ADB_READY),
            _ => None,
        };
        if let Some(through) = through {
            self.maintenance.live.record_adb_client(true);
            while self
                .maintenance
                .live
                .current()
                .is_some_and(|active| active < through)
            {
                self.maintenance.live.mark(Outcome::Success);
                self.maintenance.live.advance();
            }
            *step = self.maintenance.live.current().unwrap_or(*step);
        }
        if let Some(serial) = ready {
            self.maintenance.target_serial = Some(serial.clone());
        }
        let success = ready.is_some();
        if success || Instant::now() >= *deadline {
            self.complete_adb_check(self.device.clone(), success, before);
        } else if before != self.maintenance.live.fraction() && !self.maintenance.simulation {
            self.start_motion(Motion::Step { from: before });
        }
    }

    fn tick_adb_check(&mut self) {
        let Some(AdbCheck::Checking { deadline, last, .. }) = &self.maintenance.adb else {
            return;
        };
        if Instant::now() >= *deadline {
            self.complete_adb_check(
                last.clone().unwrap_or(Device::ScanFailed),
                false,
                self.maintenance.live.fraction(),
            );
        } else {
            self.refresh_devices();
        }
    }

    fn complete_adb_check(&mut self, device: Device, success: bool, from: f32) {
        let Some(AdbCheck::Checking { step, .. }) = self.maintenance.adb.take() else {
            return;
        };
        if !self.window.is_null() {
            unsafe { KillTimer(self.window, ADB_POLL_TIMER) };
        }
        let progress = &mut self.maintenance.live;
        if progress.current() != Some(step) {
            return;
        }
        let outcome = if success {
            Outcome::Success
        } else {
            Outcome::Failure
        };
        let changed = progress.mark(outcome);
        self.maintenance.adb = Some(AdbCheck::Checked { step, device });
        if changed && !self.maintenance.simulation && self.dialog != Some(Dialog::Code) {
            self.reset_dialog_hits();
            self.start_motion(Motion::Step { from });
        }
    }

    fn cancel_package_check(&mut self) {
        if let Some(request) = self.maintenance.package_request.take() {
            request.cancelled.store(true, Ordering::Relaxed);
            self.mark_dirty();
        }
    }

    /// Starts one installation stage in a worker thread: helper deployment,
    /// transfer, and installation run with full command logging.
    fn start_install_stage(&mut self, step: usize) {
        if self.maintenance.install.is_some() || self.maintenance.package_request.is_some() {
            return;
        }
        let (en, ru) = match step {
            INSTALLER_CHECK => (
                "Install stage: checking the installer…",
                "Этап установки: проверяем установщик…",
            ),
            INSTALLER_PREPARE => (
                "Install stage: deploying the installer helper…",
                "Этап установки: разворачиваем компонент установки…",
            ),
            TRANSFER => (
                "Install stage: transferring the selected APKs…",
                "Этап установки: передаём выбранные APK…",
            ),
            INSTALL => (
                "Install stage: installing the selected APKs…",
                "Этап установки: устанавливаем выбранные APK…",
            ),
            _ => ("Install stage…", "Этап установки…"),
        };
        self.log_text(en, ru);
        let Some(adb) = self.adb.clone() else {
            self.maintenance.live.mark(Outcome::Failure);
            self.log_text(
                "No authorized ADB session for the installation.",
                "Нет авторизованной ADB-сессии для установки.",
            );
            self.mark_dirty();
            return;
        };
        let Some(serial) = self.maintenance.target_serial.clone() else {
            self.maintenance.live.mark(Outcome::Failure);
            self.log_text(
                "No authorized ADB session for the installation.",
                "Нет авторизованной ADB-сессии для установки.",
            );
            self.mark_dirty();
            return;
        };
        let work: Vec<(PathBuf, String, Option<u64>)> = self
            .apks
            .iter()
            .filter(|file| {
                self.maintenance
                    .package_report
                    .as_ref()
                    .is_some_and(|report| {
                        matches!(
                            report.status(file),
                            crate::apk::Installed::Missing | crate::apk::Installed::Different(_)
                        )
                    })
            })
            .filter_map(|file| {
                let metadata = file.metadata.as_ref().ok()?;
                Some((
                    file.path.clone(),
                    metadata.package.clone(),
                    metadata.version_code,
                ))
            })
            .collect();
        let password = self.settings.password.clone();
        self.next_install_request = self.next_install_request.wrapping_add(1);
        let request = self.next_install_request;
        let pending = PackageRequest::new(request, step);
        let cancelled = Arc::clone(&pending.cancelled);
        self.maintenance.install = Some(pending);
        self.mark_dirty();
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let mut log = |entry: String| sender.log(entry);
            let result = install_stage(&adb, &serial, &password, step, &work, &cancelled, &mut log)
                .map_err(|error| format!("{error:#}"));
            // The result is always reported: the running adb command has to
            // finish before the next stage may start.
            sender.send(Event::InstallStage {
                request,
                step,
                result,
            });
        });
    }

    fn finish_install_stage(&mut self, request: u64, step: usize, result: Result<bool, String>) {
        let Some(active) = self.maintenance.install.as_ref() else {
            return;
        };
        if request != active.id {
            return;
        }
        let cancelled = active.cancelled.load(Ordering::Relaxed);
        self.maintenance.install = None;
        if cancelled || self.maintenance.live.current() != Some(step) {
            return;
        }
        let from = self.maintenance.live.fraction();
        let outcome = match result {
            // The installer check also reports whether the helper is already
            // deployed — then the deployment stage is skipped.
            Ok(true) => Outcome::AlreadyPresent,
            Ok(false) => Outcome::Success,
            Err(error) => {
                self.log(format!("Install stage failed: {error}"));
                Outcome::Failure
            }
        };
        let changed = self.maintenance.live.mark(outcome);
        if !changed {
            return;
        }
        // A failed stage has just been explained by the line above; claiming it
        // finished as well would only muddy the log.
        if outcome != Outcome::Failure {
            self.log_text("Install stage finished.", "Этап установки завершён.");
        }
        self.maintenance.live.advance();
        self.reset_dialog_hits();
        self.start_motion(Motion::Step { from });
        self.request_progress_check();
    }

    fn cancel_install_stage(&mut self) {
        // The request stays active until the running adb command returns, so
        // a second stage can never talk to the head unit in parallel.
        if let Some(request) = self.maintenance.install.as_ref() {
            if request.cancelled.swap(true, Ordering::Relaxed) {
                return;
            }
            self.log_text(
                "Installation stops after the current command.",
                "Установка остановится после текущей команды.",
            );
            self.mark_dirty();
        }
    }

    fn request_package_check(&mut self, step: usize) {
        if self.maintenance.package_request.is_some() || self.reading_apks {
            return;
        }
        let (Some(adb), Some(serial)) =
            (self.adb.as_ref(), self.maintenance.target_serial.as_ref())
        else {
            self.maintenance.package_report = None;
            self.maintenance.live.mark(Outcome::Failure);
            self.log("No authorized ADB session for package inspection".to_owned());
            self.mark_dirty();
            return;
        };
        let adb = adb.clone();
        let serial = serial.clone();
        let password = self.settings.password.clone();
        self.next_package_request = self.next_package_request.wrapping_add(1);
        let request = self.next_package_request;
        let pending = PackageRequest::new(request, step);
        let cancelled = Arc::clone(&pending.cancelled);
        self.maintenance.package_request = Some(pending);
        self.mark_dirty();
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            let mut log = |entry| sender.log(entry);
            let device = adb.device(&mut log);
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            let result = match device {
                Ok(Device::Ready(found)) if found == serial => adb
                    .installed_versions(&serial, &password, &mut log)
                    .map_err(|error| format!("{error:#}")),
                Ok(device) => Err(format!(
                    "The selected head unit is unavailable. ADB: {device:?}"
                )),
                Err(error) => Err(format!("{error:#}")),
            };
            sender.send(Event::PackageVersions { request, result });
        });
    }

    fn finish_package_check(
        &mut self,
        request: u64,
        result: Result<BTreeMap<String, u64>, String>,
    ) {
        let Some(active) = self.maintenance.package_request.as_ref() else {
            return;
        };
        let step = active.step;
        if request != active.id || self.maintenance.live.current() != Some(step) {
            return;
        }
        self.maintenance.package_request = None;
        let from = self.maintenance.live.fraction();
        let outcome = match result {
            Ok(versions) => {
                let report = PackageReport::compare(&self.apks, versions);
                let outcome = match (step, report.all_match()) {
                    (INVENTORY, true) => Outcome::AlreadyPresent,
                    (APP_CHECK, false) => Outcome::Failure,
                    _ => Outcome::Success,
                };
                self.log(format!(
                    "Package comparison: {} matching, {} missing, {} other version, {} unknown",
                    report.matched, report.missing, report.different, report.unknown
                ));
                self.maintenance.package_report = Some(report);
                outcome
            }
            Err(error) => {
                self.log(format!("Read installed packages: {error}"));
                self.maintenance.package_report = None;
                Outcome::Failure
            }
        };
        if self.maintenance.live.mark(outcome) && !self.maintenance.simulation {
            self.reset_dialog_hits();
            self.start_motion(Motion::Step { from });
        }
    }

    fn reset_package_steps(&mut self) {
        self.cancel_package_check();
        self.maintenance.package_report = None;
        self.maintenance.live.reset_files();
    }

    fn cancel_adb_check(&mut self) {
        if matches!(self.maintenance.adb, Some(AdbCheck::Checking { .. })) {
            unsafe { KillTimer(self.window, ADB_POLL_TIMER) };
            self.maintenance.adb = Some(AdbCheck::Cancelled);
            self.mark_dirty();
        }
    }

    fn message(&mut self, hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        let handled = match message {
            WM_PAINT => {
                self.paint();
                true
            }
            WM_CLOSE => {
                self.close();
                true
            }
            WAKE => {
                self.receive();
                true
            }
            WM_TIMER => {
                match w {
                    SAVE_TIMER => self.persist(),
                    RENDER_TIMER => self.sample_render(),
                    MOTION_TIMER => self.tick_motion(),
                    ADB_POLL_TIMER => self.tick_adb_check(),
                    SPLASH_TIMER => self.finish_splash(),
                    SPLASH_WATCHDOG_TIMER if self.splash_first_presented_at.is_none() => {
                        self.finish_splash();
                    }
                    LOG_COPY_TIMER => {
                        unsafe { KillTimer(self.window, LOG_COPY_TIMER) };
                        if self.pending_log_copy.is_some() {
                            self.try_copy_logs(write_clipboard_text);
                        } else if self.log_copy_feedback.take().is_some() {
                            self.mark_dirty();
                        }
                    }
                    _ => {}
                }
                true
            }
            WM_NCHITTEST => {
                let (x, y) = self.cursor(hwnd, l);
                let top = if self.startup { 70. } else { ui::WORKSPACE_TOP };
                if self.at(x, y).is_none() && (y < top || ui::WINDOW_GRIP.contains(x, y)) {
                    return Some(HTCAPTION as LRESULT);
                }
                false
            }
            WM_SIZE => {
                if w as u32 == SIZE_MINIMIZED || self.startup_reveal.is_some() {
                    self.stop_motion();
                }
                self.surface = None;
                self.mark_dirty();
                true
            }
            WM_SHOWWINDOW if w == 0 => {
                self.stop_motion();
                false
            }
            WM_SETTINGCHANGE => {
                self.animate = animations_enabled();
                if !self.animate && self.animation.is_some() {
                    self.stop_motion();
                    self.mark_dirty();
                }
                false
            }
            WM_DPICHANGED => {
                if self.startup_reveal.is_some() {
                    self.stop_motion();
                }
                self.place(l as *const RECT);
                self.mark_dirty();
                true
            }
            // The timed diagnostic isolates lifecycle paints from external pointer motion.
            WM_MOUSEMOVE | WM_MOUSELEAVE if self.diagnostic.is_some() => true,
            WM_MOUSEMOVE => {
                let (x, y) = self.logical(l);
                self.move_pointer_drag(x, y);
                let hot = self.at(x, y).map(|hit| hit.action);
                if self.hot != hot {
                    self.hot = hot;
                    self.mark_dirty();
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        TrackMouseEvent(&mut tracking);
                    }
                }
                true
            }
            WM_MOUSELEAVE => {
                if self.hot.take().is_some() {
                    self.mark_dirty();
                }
                true
            }
            WM_LBUTTONDOWN => {
                let (x, y) = self.logical(l);
                self.press_at(hwnd, x, y);
                true
            }
            WM_LBUTTONUP => {
                let (x, y) = self.logical(l);
                let pressed = self.pressed.take();
                let action = self.at(x, y).map(|hit| hit.action);
                self.end_pointer_drag(true);
                if pressed.is_some() {
                    unsafe { ReleaseCapture() };
                    self.mark_dirty();
                }
                if let Some(action) = action.filter(|action| Some(*action) == pressed) {
                    self.perform(action);
                }
                true
            }
            WM_CANCELMODE => {
                self.end_pointer_drag(true);
                if self.pressed.take().is_some() {
                    unsafe { ReleaseCapture() };
                    self.mark_dirty();
                }
                true
            }
            WM_CAPTURECHANGED => {
                if self.pressed.take().is_some() {
                    self.mark_dirty();
                }
                self.end_pointer_drag(false);
                true
            }
            WM_MOUSEWHEEL => {
                let (x, y) = self.cursor(hwnd, l);
                self.scroll_wheel(x, y, (w >> 16) as u16 as i16 as i32);
                true
            }
            WM_KEYDOWN => self.key(w as u16),
            WM_CHAR => self.utf16_char(w as u16),
            WM_PASTE if self.dialog == Some(Dialog::Code) => {
                self.paste_code();
                true
            }
            _ => false,
        };
        handled.then_some(0)
    }

    fn paint(&mut self) {
        let mut presented_splash = false;
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(self.window, &mut paint);
            if !dc.is_null()
                && IsWindowVisible(self.window) != 0
                && IsIconic(self.window) == 0
                && self.render_client()
            {
                if let Some(surface) = &self.surface {
                    let start = self.diagnostic.as_ref().map(|_| Instant::now());
                    let presented = surface.blit(dc);
                    presented_splash = presented && self.startup;
                    if let (Some(diagnostic), Some(start)) = (&mut self.diagnostic, start) {
                        diagnostic.stats.presents += u32::from(presented);
                        diagnostic.stats.splash_presents += u32::from(presented_splash);
                        diagnostic.stats.reveal_presents +=
                            u32::from(presented && self.startup_reveal.is_some());
                        diagnostic.stats.present_time += start.elapsed();
                    }
                }
            }
            EndPaint(self.window, &paint);
        }
        if presented_splash && self.splash_first_presented_at.is_none() {
            self.begin_splash();
        }
    }

    fn render_client(&mut self) -> bool {
        let mut rectangle = RECT::default();
        if unsafe { GetClientRect(self.window, &mut rectangle) } == 0 {
            return false;
        }
        self.render_surface(rectangle.right, rectangle.bottom, None)
    }

    fn render_surface(&mut self, width: i32, height: i32, sample: Option<f32>) -> bool {
        if width <= 0 || height <= 0 {
            return false;
        }
        if self
            .surface
            .as_ref()
            .is_none_or(|surface| surface.width != width || surface.height != height)
        {
            if self.startup_reveal.is_some() {
                self.stop_motion();
            }
            self.surface = Surface::new(width, height).ok();
            if self.startup && self.startup_art.is_none() {
                match StartupArt::load() {
                    Ok(art) => self.startup_art = Some(art),
                    Err(error) => self.log(format!("Startup artwork: {error:#}")),
                }
            }
            if self.brand_icon.is_none() {
                self.brand_icon = BrandIcon::load();
            }
            self.dirty = true;
        }
        let Some(surface) = &mut self.surface else {
            return false;
        };
        if self.dirty {
            let start = self.diagnostic.as_ref().map(|_| Instant::now());
            if let Some(reveal) = &self.startup_reveal {
                let progress = sample.unwrap_or_else(|| {
                    self.animation.as_ref().map_or(1., |animation| {
                        animation.start.elapsed().as_secs_f32()
                            / STARTUP_REVEAL_DURATION.as_secs_f32()
                    })
                });
                surface.dissolve(
                    &reveal.scene,
                    &reveal.workspace,
                    ui::window_background(self.settings.theme),
                    progress,
                );
            } else {
                let Ok(mut canvas) = Canvas::open(surface.dc, self.scale) else {
                    return false;
                };
                let mut view = self.view();
                if let Some(sample) = sample {
                    view.motion.scene = sample.clamp(0., 1.);
                }
                self.hits = ui::render(&mut canvas, &view);
            }
            if let (Some(diagnostic), Some(start)) = (&mut self.diagnostic, start) {
                let elapsed = start.elapsed();
                diagnostic.stats.frames += 1;
                diagnostic.stats.raster_time += elapsed;
                if self.startup_reveal.is_some() {
                    diagnostic.stats.reveal_frames += 1;
                    diagnostic.stats.reveal_raster_time += elapsed;
                }
            }
            self.dirty = false;
        }
        true
    }

    fn sample_render(&mut self) {
        let Some(mut run) = self.diagnostic.take() else {
            return;
        };
        let stage = [
            "startup",
            "visible_idle",
            "open_progress",
            "step_animation",
            "dialog_idle",
            "hidden",
            "restore",
            "restored_idle",
        ];
        let stats = std::mem::take(&mut run.stats);
        run.samples.push(serde_json::json!({
            "stage": stage[run.phase],
            "visible": unsafe { IsWindowVisible(self.window) != 0 },
            "frames": stats.frames,
            "presents": stats.presents,
            "splash_presents": stats.splash_presents,
            "reveal_presents": stats.reveal_presents,
            "reveal_frames": stats.reveal_frames,
            "reveal_raster_ms": stats.reveal_raster_time.as_secs_f64() * 1000.,
            "raster_ms": stats.raster_time.as_secs_f64() * 1000.,
            "present_ms": stats.present_time.as_secs_f64() * 1000.,
            "motion_ticks": stats.motion_ticks,
        }));
        let next_ms = match run.phase {
            0 => 5_000,
            1 => {
                self.maintenance.simulation = true;
                self.open_dialog(Dialog::Progress);
                1_350
            }
            2 => {
                self.perform(Action::ProgressResult(Outcome::Success));
                1_350
            }
            3 => 5_000,
            4 => {
                self.perform(Action::ProgressNext);
                unsafe { ShowWindow(self.window, SW_HIDE) };
                self.stop_motion();
                self.perform(Action::ProgressResult(Outcome::Failure));
                5_000
            }
            5 => {
                unsafe { ShowWindow(self.window, SW_SHOWNOACTIVATE) };
                self.mark_dirty();
                750
            }
            6 => 5_000,
            _ => {
                run.finish(None);
                return;
            }
        };
        run.phase += 1;
        self.diagnostic = Some(run);
        self.schedule_render_sample(next_ms);
    }

    fn schedule_render_sample(&mut self, delay_ms: u32) {
        if unsafe { SetTimer(self.window, RENDER_TIMER, delay_ms, None) } == 0 {
            if let Some(run) = self.diagnostic.take() {
                run.finish(Some("Could not schedule the next render sample"));
            }
        }
    }

    fn visible(&self) -> bool {
        unsafe { IsWindowVisible(self.window) != 0 && IsIconic(self.window) == 0 }
    }

    fn begin_splash(&mut self) {
        self.splash_first_presented_at = Some(Instant::now());
        unsafe { KillTimer(self.window, SPLASH_WATCHDOG_TIMER) };
        if unsafe {
            SetTimer(
                self.window,
                SPLASH_TIMER,
                SPLASH_DURATION.as_millis() as u32,
                None,
            )
        } == 0
        {
            self.finish_splash();
        } else {
            self.start_motion(Motion::Splash);
        }
    }

    fn finish_splash(&mut self) {
        if !self.startup {
            return;
        }
        if !self.window.is_null() {
            unsafe {
                KillTimer(self.window, SPLASH_TIMER);
                KillTimer(self.window, SPLASH_WATCHDOG_TIMER);
            }
        }
        self.stop_motion();
        self.startup = false;
        self.startup_art = None;
        let first_present = self.splash_first_presented_at.take();
        if let Some(mut diagnostic) = self.diagnostic.take() {
            let Some(first_present) = first_present else {
                diagnostic.finish(Some("The startup window did not present a splash frame"));
                return;
            };
            diagnostic.splash_visible_for = first_present.elapsed();
            self.diagnostic = Some(diagnostic);
            self.schedule_render_sample(650);
        } else if first_present.is_none() {
            self.log_text(
                "< Startup splash could not be displayed.",
                "< Не удалось отобразить заставку.",
            );
        } else if self.demo_only {
            self.log_text("< Demo ready.", "< Демо готово.");
        } else {
            self.log_text("< Interface ready.", "< Интерфейс готов.");
        }
        if self.animate && self.visible() && first_present.is_some() {
            let start = self.diagnostic.as_ref().map(|_| Instant::now());
            let result = self.prepare_startup_reveal();
            if let (Some(diagnostic), Some(start)) = (&mut self.diagnostic, start) {
                diagnostic.reveal_prepare_time = start.elapsed();
            }
            match result {
                Ok(()) => {
                    self.start_motion(Motion::StartupReveal);
                    return;
                }
                Err(error) => self.log(format!("Startup transition: {error:#}")),
            }
        }
        let motion = if self.dialog == Some(Dialog::Progress) {
            Motion::Entrance
        } else {
            Motion::Page
        };
        self.start_motion(motion);
    }

    fn prepare_startup_reveal(&mut self) -> Result<()> {
        // Keep the last presented frame and render the destination only once for the dissolve.
        let scene = self.surface.take().context("Missing night scene")?;
        let workspace = Surface::new(scene.width, scene.height)?;
        let output = Surface::new(scene.width, scene.height)?;
        {
            let mut canvas = Canvas::open(workspace.dc, self.scale)?;
            let mut view = self.view();
            if self.dialog == Some(Dialog::Progress) {
                view.motion.scene = 0.;
                view.motion.emphasis = 0.;
            }
            ui::render(&mut canvas, &view);
        }
        self.surface = Some(output);
        self.startup_reveal = Some(StartupReveal { scene, workspace });
        self.dirty = true;
        Ok(())
    }

    fn start_motion(&mut self, motion: Motion) {
        if !matches!(motion, Motion::StartupReveal) {
            self.startup_reveal = None;
        }
        let interval = if matches!(
            motion,
            Motion::Splash | Motion::StartupReveal | Motion::Page
        ) {
            16
        } else {
            32
        };
        let tick = self.animate
            && self.visible()
            && unsafe { SetTimer(self.window, MOTION_TIMER, interval, None) } != 0;
        if tick {
            self.animation = Some(Animation {
                motion,
                start: Instant::now(),
            });
        } else {
            self.stop_motion();
        }
        self.mark_dirty();
    }

    fn stop_motion(&mut self) {
        self.startup_reveal = None;
        if self.animation.take().is_some() {
            unsafe { KillTimer(self.window, MOTION_TIMER) };
            self.dirty = true;
        }
    }

    fn tick_motion(&mut self) {
        let Some(animation) = &self.animation else {
            return;
        };
        if let Some(diagnostic) = &mut self.diagnostic {
            diagnostic.stats.motion_ticks += 1;
        }
        if !self.visible() {
            self.stop_motion();
            return;
        }
        if animation.start.elapsed() >= animation.motion.duration() {
            let play_step = matches!(animation.motion, Motion::StartupReveal)
                && self.dialog == Some(Dialog::Progress);
            self.stop_motion();
            if play_step {
                self.start_motion(Motion::Step {
                    from: self.maintenance.state().fraction(),
                });
                return;
            }
        }
        self.mark_dirty();
    }

    fn motion_frame(&self) -> ModalFrame {
        let mut frame = ModalFrame {
            entrance: 1.,
            emphasis: 1.,
            completion: self.maintenance.state().fraction(),
            scene: 1.,
        };
        if self.startup {
            if self.animate {
                frame.scene = self.splash_first_presented_at.map_or(0., |start| {
                    if self
                        .animation
                        .as_ref()
                        .is_some_and(|animation| matches!(animation.motion, Motion::Splash))
                    {
                        (start.elapsed().as_secs_f32() / SPLASH_DURATION.as_secs_f32()).min(1.)
                    } else {
                        1.
                    }
                });
            }
            return frame;
        }
        if let Some(animation) = &self.animation {
            let elapsed = animation.start.elapsed().as_secs_f32();
            let eased = 1. - (1. - (elapsed / 0.50).clamp(0., 1.)).powi(3);
            frame.emphasis = eased;
            if !matches!(animation.motion, Motion::Page) {
                frame.scene = (elapsed / animation.motion.duration().as_secs_f32()).min(1.);
            }
            match animation.motion {
                Motion::Splash | Motion::StartupReveal => {}
                Motion::Page | Motion::Entrance => {
                    frame.entrance = 1. - (1. - (elapsed / 0.24).clamp(0., 1.)).powi(3)
                }
                Motion::Step { from } => {
                    frame.completion = from + eased * (frame.completion - from)
                }
            }
        }
        frame
    }

    fn view(&self) -> View<'_> {
        let progress = self.maintenance.state();
        let simulation = self.maintenance.simulation;
        let dialog = self.dialog.map(|dialog| match dialog {
            Dialog::Progress => DialogView::Progress(ProgressView {
                state: progress,
                demo: simulation,
                can_return_home: !self.demo_only,
                checking: !simulation
                    && progress.kind().is_some_and(StepKind::can_check_adb)
                    && matches!(self.maintenance.adb, Some(AdbCheck::Checking { .. }))
                    && progress.outcome() == Outcome::Pending,
                checked_device: match &self.maintenance.adb {
                    Some(AdbCheck::Checked { step, device })
                        if !simulation && progress.current() == Some(*step) =>
                    {
                        Some(device)
                    }
                    Some(AdbCheck::Checking { last, .. }) if !simulation => last.as_ref(),
                    _ => None,
                },
                inspected_step: self.inspected_step,
                check_cancelled: !simulation
                    && matches!(self.maintenance.adb, Some(AdbCheck::Cancelled)),
                package_checking: !simulation && self.maintenance.package_request.is_some(),
                installing: !simulation && self.maintenance.install.is_some(),
                package_report: if simulation {
                    None
                } else {
                    self.maintenance.package_report.as_ref()
                },
            }),
            Dialog::Code => DialogView::ServiceCode {
                length: self.settings.code_length,
                code: &self.service_code,
                paste_failed: self.paste_failed,
            },
        });
        View {
            page: self.page,
            startup: self.startup,
            startup_art: self.startup_art.as_ref(),
            brand_icon: self.brand_icon.as_ref(),
            language: self.settings.language,
            theme: self.settings.theme,
            dialog,
            motion: self.motion_frame(),
            progress,
            simulation,
            code_length: self.settings.code_length,
            vin_digits: &self.vin_digits,
            password: &self.settings.password,
            settings_saved: self.settings_saved,
            device: &self.device,
            removal: &self.removal,
            device_notice: self.device_notice,
            scanning: self.scanning,
            opening_settings: self.opening_settings,
            check_on_startup: self.settings.check_on_startup,
            apks: &self.apks,
            reading_apks: self.reading_apks,
            package_report: self.maintenance.package_report.as_ref(),
            summary: self.summary,
            logs: &self.logs,
            logs_top: self.logs_top,
            log_copy_feedback: self.log_copy_feedback,
            confirm_clear_logs: self.confirm_clear_logs,
            apps_top: self.apps_top,
            update: &self.update,
            hot: self.hot,
            pressed: self.pressed,
            focus: self.focus,
        }
    }

    // --- Geometry and input --------------------------------------------------

    fn place(&mut self, suggested: *const RECT) {
        unsafe {
            let mut cursor = POINT::default();
            GetCursorPos(&mut cursor);
            let monitor = if suggested.is_null() {
                MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromRect(suggested, MONITOR_DEFAULTTONEAREST)
            };
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return;
            }
            let work = info.rcWork;
            let mut dpi_x = 96_u32;
            let mut dpi_y = 96_u32;
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) != 0 {
                dpi_x = GetDpiForWindow(self.window).max(96);
            }
            let width = work.right - work.left;
            let height = work.bottom - work.top;
            let scale = (dpi_x as f32 / 96.)
                .min((width - 20) as f32 / ui::WIDTH as f32)
                .min((height - 20) as f32 / ui::HEIGHT as f32)
                .max(0.55);
            if (self.scale - scale).abs() > 0.002 {
                self.scale = scale;
                self.surface = None;
            }
            let pixel_width = self.pixel(ui::WIDTH as f32).min(width);
            let pixel_height = self.pixel(ui::HEIGHT as f32).min(height);
            let (x, y) = if let Some(suggested) = suggested.as_ref() {
                (
                    suggested.left.clamp(work.left, work.right - pixel_width),
                    suggested.top.clamp(work.top, work.bottom - pixel_height),
                )
            } else {
                (
                    work.left + (width - pixel_width) / 2,
                    work.top + (height - pixel_height) / 2,
                )
            };
            SetWindowPos(
                self.window,
                null_mut(),
                x,
                y,
                pixel_width,
                pixel_height,
                SWP_NOACTIVATE | SWP_NOCOPYBITS,
            );
        }
    }

    fn pixel(&self, logical: f32) -> i32 {
        (logical * self.scale).round() as i32
    }

    /// Cursor coordinates in logical units. Windows already sends client
    /// coordinates for mouse messages, so no second conversion is needed.
    fn logical(&self, value: LPARAM) -> (f32, f32) {
        (
            (value as u16 as i16) as f32 / self.scale,
            ((value >> 16) as u16 as i16) as f32 / self.scale,
        )
    }

    /// Screen coordinates, as WM_NCHITTEST receives them.
    fn cursor(&self, hwnd: HWND, l: LPARAM) -> (f32, f32) {
        unsafe {
            let mut point = POINT {
                x: (l as u16 as i16) as i32,
                y: ((l >> 16) as u16 as i16) as i32,
            };
            ScreenToClient(hwnd, &mut point);
            (point.x as f32 / self.scale, point.y as f32 / self.scale)
        }
    }

    fn at(&self, x: f32, y: f32) -> Option<&Hit> {
        self.hits.iter().rev().find(|hit| hit.area.contains(x, y))
    }

    fn press_at(&mut self, hwnd: HWND, x: f32, y: f32) {
        let Some(action) = self.at(x, y).map(|hit| hit.action) else {
            return;
        };
        if self.focus != Some(action) {
            self.focus = Some(action);
            self.mark_dirty();
        }
        unsafe { SetFocus(hwnd) };
        if action.is_scroll_thumb() {
            let grab_offset = y - self.thumb_y(action);
            self.drag = Some((action, grab_offset));
            unsafe { SetCapture(hwnd) };
            self.hot = Some(action);
            self.mark_dirty();
        } else {
            self.pressed = Some(action);
            unsafe { SetCapture(hwnd) };
            self.mark_dirty();
        }
    }

    fn scrollbar(&self, action: Action) -> Option<Scrollbar> {
        match action {
            Action::ScrollThumbApps => Scrollbar::new(
                ui::APPS_ROWS,
                self.apks.len(),
                ui::APPS_VISIBLE,
                self.apps_top,
            ),
            Action::ScrollThumbInstalled => Scrollbar::new(
                ui::INSTALLED_ROWS,
                self.removal.packages().len(),
                ui::INSTALLED_VISIBLE,
                self.removal.top,
            ),
            _ => Scrollbar::new(
                ui::log_rows(self.confirm_clear_logs),
                self.logs.len(),
                ui::logs_visible(self.confirm_clear_logs),
                self.logs_top,
            ),
        }
    }

    fn thumb_y(&self, action: Action) -> f32 {
        self.scrollbar(action).map_or(0., |bar| bar.thumb.y)
    }

    fn move_pointer_drag(&mut self, _x: f32, y: f32) {
        if let Some((action, grab_offset)) = self.drag {
            let top = self
                .scrollbar(action)
                .map(|bar| bar.top_for(y, grab_offset));
            if let Some(top) = top {
                match action {
                    Action::ScrollThumbApps => self.apps_top = top,
                    Action::ScrollThumbInstalled => self.removal.top = top,
                    _ => self.logs_top = top,
                }
                self.mark_dirty();
            }
        }
    }

    fn end_pointer_drag(&mut self, release: bool) {
        let Some(_) = self.drag.take() else { return };
        if release {
            unsafe { ReleaseCapture() };
        }
        self.hot = None;
        self.mark_dirty();
    }

    fn scroll_wheel(&mut self, x: f32, y: f32, delta: i32) {
        let steps = (delta.abs() as f32 / 120.).ceil() as i32;
        let direction = -delta.signum() * steps;
        if direction == 0 {
            return;
        }
        if Area::contains(ui::LOGS_CARD, x, y) {
            self.scroll_logs(direction * 3);
        } else if self.dialog.is_none()
            && self.page == Page::Home
            && Area::contains(ui::APPS_CARD, x, y)
        {
            self.scroll_apps(direction * 3);
        } else if self.dialog.is_none()
            && self.page == Page::Installed
            && ui::INSTALLED_ROWS.contains(x, y)
        {
            self.scroll_installed(direction * 3);
        }
    }

    fn scroll_apps(&mut self, delta: i32) {
        let last = self.apks.len().saturating_sub(ui::APPS_VISIBLE);
        self.apps_top = self
            .apps_top
            .checked_add_signed(delta as isize)
            .unwrap_or(0)
            .min(last);
        self.mark_dirty();
    }

    fn scroll_logs(&mut self, delta: i32) {
        let visible = ui::logs_visible(self.confirm_clear_logs);
        let last = self.logs.len().saturating_sub(visible);
        self.logs_top = self
            .logs_top
            .checked_add_signed(delta as isize)
            .unwrap_or(0)
            .min(last);
        self.mark_dirty();
    }

    // --- Actions -------------------------------------------------------------

    fn close(&mut self) {
        if self.cancel_removal() {
            return;
        }
        self.stop_motion();
        self.cancel_adb_check();
        self.cancel_package_check();
        if self.save_pending {
            self.persist();
        }
        unsafe { DestroyWindow(self.window) };
    }

    fn navigate(&mut self, page: Page) {
        if matches!(self.removal.phase, Phase::Running { .. }) {
            return;
        }
        if matches!(self.removal.phase, Phase::Confirming) {
            self.removal.phase = Phase::Idle;
        }
        self.page = if self.page == page { Page::Home } else { page };
        self.focus = None;
        self.hot = None;
        self.hits.clear();
        self.start_motion(Motion::Page);
        if self.page == Page::Installed {
            self.removal.backup = true;
            self.refresh_removal();
        }
    }

    fn show_clear_confirmation(&mut self, shown: bool) {
        if shown {
            self.pending_log_copy = None;
            self.log_copy_feedback = None;
            if !self.window.is_null() {
                unsafe { KillTimer(self.window, LOG_COPY_TIMER) };
            }
        }
        let old_end = self
            .logs
            .len()
            .saturating_sub(ui::logs_visible(self.confirm_clear_logs));
        self.confirm_clear_logs = shown;
        let end = self.logs.len().saturating_sub(ui::logs_visible(shown));
        self.logs_top = if self.logs_top == old_end {
            end
        } else {
            self.logs_top.min(end)
        };
        self.focus = Some(if shown {
            Action::CancelClearLogs
        } else {
            Action::ClearLogs
        });
        self.hits.clear();
        self.mark_dirty();
    }

    fn copy_logs(&mut self, write: impl FnOnce(HWND, &str) -> ClipboardWrite) {
        if self.logs.is_empty() || self.confirm_clear_logs {
            return;
        }
        self.pending_log_copy = Some(PendingLogCopy {
            text: self.logs.join("\r\n"),
            retries: 3,
        });
        self.log_copy_feedback = None;
        self.try_copy_logs(write);
    }

    fn try_copy_logs(&mut self, write: impl FnOnce(HWND, &str) -> ClipboardWrite) {
        let Some(mut request) = self.pending_log_copy.take() else {
            return;
        };
        let result = write(self.window, &request.text);
        if matches!(result, ClipboardWrite::Busy)
            && request.retries > 0
            && !self.window.is_null()
            && unsafe { SetTimer(self.window, LOG_COPY_TIMER, 55, None) } != 0
        {
            request.retries -= 1;
            self.pending_log_copy = Some(request);
            self.mark_dirty();
            return;
        }
        let copied = matches!(result, ClipboardWrite::Copied);
        self.log_copy_feedback = Some(if copied {
            LogCopyFeedback::Copied
        } else {
            LogCopyFeedback::Failed
        });
        if !self.window.is_null() {
            unsafe {
                SetTimer(
                    self.window,
                    LOG_COPY_TIMER,
                    if copied { 2_200 } else { 3_800 },
                    None,
                )
            };
        }
        self.mark_dirty();
    }

    fn perform(&mut self, action: Action) {
        match action {
            Action::Close => return self.close(),
            Action::ScrollLogs(delta) => return self.scroll_logs(delta),
            Action::CopyLogs => return self.copy_logs(write_clipboard_text),
            Action::ClearLogs => {
                if !self.logs.is_empty() {
                    self.show_clear_confirmation(true);
                }
                return;
            }
            Action::ConfirmClearLogs => {
                if self.confirm_clear_logs {
                    self.logs.clear();
                    self.logs_top = 0;
                    self.confirm_clear_logs = false;
                    self.focus = None;
                    self.hits.clear();
                    self.mark_dirty();
                }
                return;
            }
            Action::CancelClearLogs => {
                self.show_clear_confirmation(false);
                return;
            }
            _ => {}
        }
        self.log_action(action);
        if let Some(dialog) = self.dialog {
            match (dialog, action) {
                (_, Action::DialogClose) => self.close_dialog(),
                (Dialog::Progress, action) => self.progress_action(action),
                (Dialog::Code, action) => self.code_action(action),
            }
            return;
        }
        match action {
            Action::AppSettings => self.navigate(Page::Settings),
            Action::OpenInstalled => self.navigate(Page::Installed),
            Action::InstalledRefresh
            | Action::InstalledSelect(_)
            | Action::InstalledBackup
            | Action::InstalledRemove
            | Action::InstalledConfirm
            | Action::InstalledCancel
            | Action::InstalledShowBackups
            | Action::ScrollInstalled(_) => self.removal_action(action),
            Action::Language(language) if self.settings.language != language => {
                self.settings.language = language;
                self.edit_settings();
            }
            Action::Theme(theme) if self.settings.theme != theme => {
                self.settings.theme = theme;
                self.edit_settings();
            }
            Action::OpenProgress => self.open_dialog(Dialog::Progress),
            Action::ProgressInspect(step) => {
                self.open_dialog(Dialog::Progress);
                self.inspected_step = Some(step);
            }
            Action::OpenCode => self.open_dialog(Dialog::Code),
            Action::CodeLength(length) => self.set_code_length(length),
            Action::ReplayScene => self.start_motion(Motion::Step {
                from: self.motion_frame().completion,
            }),
            Action::DeviceSettings => self.open_hu_settings(),
            Action::RefreshDevice => self.refresh_devices(),
            Action::SaveSettings => self.persist(),
            Action::StartupCheck => {
                self.settings.check_on_startup = !self.settings.check_on_startup;
                self.edit_settings();
            }
            Action::UpdateCheck => self.check_update(),
            Action::UpdateInstall => self.install_update(),
            Action::Vin(_) => {}
            Action::ScrollApps(delta) => self.scroll_apps(delta),
            Action::AddApks if !self.reading_apks => unsafe {
                PostMessageW(self.window, PICK_APKS, 0, 0);
            },
            Action::RemoveApk(index) if index < self.apks.len() => {
                let name = self.apks.remove(index).name;
                self.focus = None;
                self.summary = None;
                self.apps_top = self
                    .apps_top
                    .min(self.apks.len().saturating_sub(ui::APPS_VISIBLE));
                self.log(format!("Removed APK from the list: {name}"));
                self.reset_package_steps();
                self.sync_apk_step();
                self.mark_dirty();
            }
            _ => {}
        }
    }

    fn reset_dialog_hits(&mut self) {
        self.focus = None;
        self.hot = None;
        self.pressed = None;
        self.hits.clear();
    }

    fn open_dialog(&mut self, dialog: Dialog) {
        self.end_pointer_drag(true);
        self.dialog = Some(dialog);
        self.inspected_step = None;
        self.reset_dialog_hits();
        if dialog == Dialog::Code {
            self.focus = Some(Action::ServiceCode);
        }
        self.start_motion(Motion::Entrance);
        if dialog == Dialog::Progress {
            self.request_progress_check();
        }
    }

    fn close_dialog(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        self.stop_motion();
        self.inspected_step = None;
        self.reset_dialog_hits();
        if self.demo_only {
            self.close();
            return;
        }
        match dialog {
            Dialog::Progress => {
                self.cancel_adb_check();
                self.cancel_package_check();
                self.focus = Some(Action::OpenProgress);
                self.start_motion(Motion::Step {
                    from: self.maintenance.state().fraction(),
                });
            }
            Dialog::Code => {
                self.service_code = String::new();
                self.paste_failed = false;
                self.focus = Some(Action::OpenCode);
                self.mark_dirty();
            }
        }
    }

    fn progress_action(&mut self, action: Action) {
        let from = self.motion_frame().completion;
        if let Action::ProgressInspect(step) = action {
            if step < STEPS.len() {
                self.inspected_step = Some(step);
                self.start_motion(Motion::Step { from });
            }
            return;
        }
        if action == Action::ReplayScene {
            self.start_motion(Motion::Step { from });
            return;
        }
        if !self.maintenance.simulation && action == Action::EnterVin {
            self.close_dialog();
            let digit = self
                .vin_digits
                .iter()
                .position(|digit| !digit.is_ascii_digit())
                .unwrap_or(0);
            self.focus = Some(Action::Vin(digit));
            self.mark_dirty();
            return;
        }
        if !self.maintenance.simulation && action == Action::OpenApkList {
            self.close_dialog();
            self.focus = Some(Action::AddApks);
            self.mark_dirty();
            return;
        }
        let changed = match action {
            #[cfg(debug_assertions)]
            Action::ProgressMode if !self.demo_only => {
                self.cancel_adb_check();
                self.cancel_package_check();
                self.maintenance.simulation = !self.maintenance.simulation;
                true
            }
            Action::CheckProgressAdb => {
                self.request_progress_check();
                false
            }
            Action::CancelProgressCheck => {
                self.cancel_adb_check();
                self.cancel_package_check();
                self.cancel_install_stage();
                false
            }
            Action::ProgressShowSummary if !self.maintenance.simulation => {
                self.cancel_package_check();
                self.maintenance.live.show_summary()
            }
            Action::ProgressResult(outcome) if self.maintenance.simulation => {
                let changed = self.maintenance.demo.mark(outcome);
                if let Some(step) = self.maintenance.demo.current().filter(|_| changed) {
                    self.log_demo_result(step, outcome);
                }
                changed
            }
            Action::ProgressRetry => {
                let changed = self.maintenance.state_mut().retry();
                if let Some(step) = self.maintenance.state().current().filter(|_| changed) {
                    let (en, ru) = STEPS[step].name;
                    let message = if self.settings.language == Language::English {
                        format!("Retry from {en}")
                    } else {
                        format!("Повтор с этапа «{ru}»")
                    };
                    self.log(message);
                }
                changed
            }
            Action::ProgressNext => self.maintenance.state_mut().advance(),
            Action::ProgressReset if self.maintenance.state().outcome() == Outcome::Denied => {
                self.maintenance.state_mut().review_packages_after_denial()
            }
            Action::ProgressReset if self.maintenance.state().current().is_none() => {
                *self.maintenance.state_mut() = if self.maintenance.simulation {
                    Progress::default()
                } else {
                    let mut progress = Progress::live();
                    progress.sync_vin(self.vin_ready());
                    if self.adb.is_some() {
                        progress.record_adb_client(true);
                    }
                    self.maintenance.target_serial = None;
                    self.maintenance.package_report = None;
                    progress
                };
                true
            }
            _ => false,
        };
        if changed {
            if !self.maintenance.simulation
                && matches!(
                    action,
                    Action::ProgressNext | Action::ProgressRetry | Action::ProgressReset
                )
            {
                self.maintenance.adb = None;
            }
            self.inspected_step = None;
            self.reset_dialog_hits();
            self.start_motion(Motion::Step { from });
            self.sync_apk_step();
            self.request_progress_check();
        }
    }

    fn request_progress_check(&mut self) {
        if self.window.is_null()
            || self.maintenance.simulation
            || self.opening_settings
            || self.maintenance.live.outcome() != Outcome::Pending
        {
            return;
        }
        let Some(step) = self.maintenance.live.current() else {
            return;
        };
        if step == SUMMARY {
            self.maintenance.live.mark(Outcome::Success);
            self.mark_dirty();
            return;
        }
        if matches!(step, INVENTORY | APP_CHECK) {
            self.request_package_check(step);
            return;
        }
        if (INSTALLER_CHECK..=INSTALL).contains(&step) {
            // A live installation runs the environment check, the helper
            // deployment, the transfer, and the installation. The head unit
            // restart, the reconnection, and the approval check stay marked
            // unavailable because they need the firmware installer API.
            self.start_install_stage(step);
            return;
        }
        if !self
            .maintenance
            .live
            .kind()
            .is_some_and(StepKind::can_check_adb)
            || matches!(self.maintenance.adb, Some(AdbCheck::Checking { .. }))
        {
            return;
        }
        if self.adb.is_some() {
            self.maintenance.live.record_adb_client(true);
        }
        let timer = unsafe { SetTimer(self.window, ADB_POLL_TIMER, 1_000, None) };
        let deadline = Instant::now() + if timer != 0 { ADB_WAIT } else { Duration::ZERO };
        self.maintenance.adb = Some(AdbCheck::Checking {
            step,
            deadline,
            last: None,
        });
        self.refresh_devices();
        self.mark_dirty();
    }

    fn set_code_length(&mut self, length: CodeLength) {
        if self.settings.code_length != length {
            self.settings.code_length = length;
            if self.service_code.len() > length.limit() {
                self.service_code.clear();
                self.log_text(
                    "< Service code cleared because the selected length is shorter.",
                    "< Сервисный код очищен, так как выбрана меньшая длина.",
                );
            }
            self.paste_failed = false;
            self.edit_settings();
        }
    }

    fn code_action(&mut self, action: Action) {
        match action {
            Action::CodeLength(length) => self.set_code_length(length),
            Action::CodePaste => self.paste_code(),
            Action::CodeClear => {
                self.service_code.clear();
                self.paste_failed = false;
                self.focus = Some(Action::ServiceCode);
                self.mark_dirty();
            }
            _ => {}
        }
    }

    fn paste_code(&mut self) {
        if let Some(code) = clipboard_code(self.window, self.settings.code_length) {
            self.service_code = code;
            self.paste_failed = false;
            self.log_text("< Service code pasted.", "< Сервисный код вставлен.");
        } else {
            self.paste_failed = true;
            self.log_text(
                "< No usable code on the clipboard.",
                "< В буфере обмена нет подходящего кода.",
            );
        }
        self.focus = Some(Action::ServiceCode);
        self.mark_dirty();
    }

    fn open_hu_settings(&mut self) {
        if self.scanning || self.opening_settings {
            return;
        }
        let (Some(adb), Device::Ready(serial)) = (self.adb.clone(), &self.device) else {
            self.log_text(
                "< Connect one head unit first.",
                "< Сначала подключите одно ГУ.",
            );
            self.device_notice = Some(DeviceNotice::ConnectOne);
            self.page = Page::Home;
            self.focus = None;
            self.hot = None;
            self.hits.clear();
            self.mark_dirty();
            return;
        };
        let serial = serial.clone();
        let password = self.settings.password.clone();
        self.opening_settings = true;
        self.device_notice = None;
        self.page = Page::Home;
        self.focus = None;
        self.hot = None;
        self.hits.clear();
        self.mark_dirty();
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let result = adb.open_settings(&serial, &password, &mut |entry| sender.log(entry));
            sender.send(Event::DeviceSettings(
                result.map_err(|error| format!("{error:#}")),
            ));
        });
    }

    fn add_apks(&mut self, paths: Result<Vec<PathBuf>>) {
        let paths = match paths {
            Ok(paths) => paths,
            Err(error) => {
                self.log(format!("APK picker: {error:#}"));
                self.summary = Some(ApkNotice::PickerFailed);
                self.mark_dirty();
                return;
            }
        };
        let total = paths.len();
        let mut files = Vec::new();
        for path in paths {
            if !self.apks.iter().any(|apk| apk.path == path) && !files.contains(&path) {
                files.push(path);
            }
        }
        let added = files.len();
        let skipped = total - added;
        if total == 0 {
            self.log_text("< APK selection closed.", "< Выбор APK закрыт.");
            return;
        }
        let labels = if self.settings.language == Language::English {
            ("Selected", "duplicates")
        } else {
            ("Выбрано", "дубликатов")
        };
        self.log(format!("< {} {total} · {} {skipped}", labels.0, labels.1));
        self.summary = (skipped > 0).then_some(ApkNotice::Imported { added, skipped });
        if files.is_empty() {
            self.mark_dirty();
            return;
        }
        self.reading_apks = true;
        self.reset_package_steps();
        self.sync_apk_step();
        self.mark_dirty();
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let files = files.into_iter().map(Apk::from_path).collect();
            sender.send(Event::ApkFiles(files));
        });
    }

    fn sync_apk_step(&mut self) {
        if self.maintenance.live.current() != Some(APK_READ) {
            return;
        }
        let outcome = if self.apks.is_empty() || self.reading_apks {
            Outcome::Pending
        } else if self.apks.iter().all(|apk| apk.metadata.is_ok()) {
            Outcome::Success
        } else {
            Outcome::Failure
        };
        let from = self.maintenance.live.fraction();
        if self.maintenance.live.refresh_apk_check(outcome) && !self.maintenance.simulation {
            self.start_motion(Motion::Step { from });
        }
    }

    fn move_focus(&mut self, backwards: bool) {
        let mut actions = Vec::new();
        for action in self
            .hits
            .iter()
            .map(|hit| hit.action)
            .filter(|action| action.tabbable())
        {
            if !actions.contains(&action) {
                actions.push(action);
            }
        }
        if actions.is_empty() {
            return;
        }
        let index = actions
            .iter()
            .position(|action| Some(*action) == self.focus);
        let next = if backwards {
            index
                .filter(|&i| i > 0)
                .map_or(actions.len() - 1, |i| i - 1)
        } else {
            index.map_or(0, |i| (i + 1) % actions.len())
        };
        self.focus = Some(actions[next]);
        self.mark_dirty();
    }

    fn key(&mut self, key: u16) -> bool {
        if self.dialog == Some(Dialog::Code)
            && key == u16::from(b'V')
            && unsafe { GetKeyState(VK_CONTROL as i32) } < 0
        {
            self.paste_code();
            return true;
        }
        match key {
            VK_ESCAPE => {
                if self.confirm_clear_logs {
                    self.perform(Action::CancelClearLogs);
                } else if matches!(
                    self.removal.phase,
                    Phase::Confirming | Phase::Running { .. }
                ) {
                    self.perform(Action::InstalledCancel);
                } else if self.dialog.is_some() {
                    self.perform(Action::DialogClose);
                } else if self.page != Page::Home {
                    self.navigate(self.page);
                } else {
                    self.close();
                }
                true
            }
            VK_TAB => {
                let backwards = unsafe { GetKeyState(VK_SHIFT as i32) } < 0;
                self.move_focus(backwards);
                true
            }
            VK_RETURN | VK_SPACE => {
                if let Some(action) = self.focus.filter(|action| !action.is_text_input()) {
                    if self.hits.iter().any(|hit| hit.action == action) {
                        self.perform(action);
                    }
                    true
                } else {
                    false
                }
            }
            VK_BACK | VK_DELETE => {
                match self.focus {
                    Some(Action::Vin(index)) => {
                        if self.vin_digits[index] == b' ' && index > 0 && key == VK_BACK {
                            self.vin_digits[index - 1] = b' ';
                            self.focus = Some(Action::Vin(index - 1));
                        } else {
                            self.vin_digits[index] = b' ';
                        }
                        self.after_vin_edit();
                    }
                    Some(Action::Password) => {
                        self.settings.password.pop();
                        self.edit_settings();
                    }
                    Some(Action::ServiceCode) if self.dialog == Some(Dialog::Code) => {
                        self.service_code.pop();
                        self.paste_failed = false;
                        self.mark_dirty();
                    }
                    _ => return false,
                }
                true
            }
            VK_UP | VK_DOWN => {
                let delta = if key == VK_UP { -3 } else { 3 };
                if matches!(
                    self.focus,
                    Some(
                        Action::CopyLogs
                            | Action::ClearLogs
                            | Action::ConfirmClearLogs
                            | Action::CancelClearLogs
                            | Action::ScrollLogs(_)
                            | Action::ScrollThumbLogs
                    )
                ) {
                    self.scroll_logs(delta);
                } else if self.dialog.is_none() && self.page == Page::Home {
                    self.scroll_apps(delta);
                } else if self.dialog.is_none() && self.page == Page::Installed {
                    self.scroll_installed(delta);
                } else {
                    return false;
                }
                true
            }
            _ => false,
        }
    }

    fn utf16_char(&mut self, unit: u16) -> bool {
        if (0xd800..=0xdbff).contains(&unit) {
            self.high_surrogate = Some(unit);
            return true;
        }
        let high = self.high_surrogate.take();
        let mut units = high.into_iter().chain([unit]);
        let ch = char::decode_utf16(&mut units).find_map(Result::ok);
        ch.is_some_and(|ch| self.char(ch))
    }

    fn char(&mut self, ch: char) -> bool {
        match self.focus {
            Some(Action::Vin(index)) if ch.is_ascii_digit() => {
                self.vin_digits[index] = ch as u8;
                self.focus = Some(Action::Vin((index + 1).min(3)));
                self.after_vin_edit();
            }
            Some(Action::Password)
                if !ch.is_control() && self.settings.password.chars().count() < 40 =>
            {
                self.settings.password.push(ch);
                self.edit_settings();
            }
            Some(Action::ServiceCode)
                if self.dialog == Some(Dialog::Code)
                    && ch.is_ascii_alphanumeric()
                    && self.service_code.len() < self.settings.code_length.limit() =>
            {
                self.service_code.push(ch);
                self.paste_failed = false;
                self.mark_dirty();
            }
            _ => return false,
        }
        true
    }

    fn after_vin_edit(&mut self) {
        self.sync_vin_step();
        self.edit_settings();
    }

    fn check_update(&mut self) {
        if matches!(
            self.update,
            UpdateDisplay::Checking | UpdateDisplay::Downloading(_) | UpdateDisplay::Restarting
        ) {
            return;
        }
        self.update = UpdateDisplay::Checking;
        self.log_text("> Check for updates", "> Проверить обновления");
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let result = updates::check().map_err(|error| format!("{error:#}"));
            sender.send(Event::UpdateReady(result));
        });
    }

    fn install_update(&mut self) {
        if !matches!(
            self.update,
            UpdateDisplay::Available(_) | UpdateDisplay::InstallFailed
        ) {
            return;
        }
        let Some(release) = self.release.clone() else {
            return;
        };
        self.update = UpdateDisplay::Downloading(0);
        self.log_text(
            "> Download and install update",
            "> Скачать и установить обновление",
        );
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let result = updates::download(&release, |percent| {
                sender.send(Event::UpdateProgress(percent));
            });
            sender.send(Event::UpdateDone(
                result.map_err(|error| format!("{error:#}")),
            ));
        });
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        if self.visible() {
            unsafe { InvalidateRect(self.window, null(), 0) };
        }
    }
}

fn animations_enabled() -> bool {
    let mut enabled = 0_i32;
    let supported = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        )
    };
    supported != 0 && enabled != 0
}

const UNICODE_CLIPBOARD_TEXT: u32 = 13;

fn escape_log_field(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_control()
            || matches!(
                character,
                '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            )
        {
            escaped.extend(character.escape_default());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

fn write_clipboard_text(window: HWND, text: &str) -> ClipboardWrite {
    use windows_sys::Win32::System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW,
            SetClipboardData,
        },
        Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT},
    };

    if window.is_null() {
        return ClipboardWrite::Failed;
    }
    let data = wide(&text.replace('\0', "\u{fffd}"));
    unsafe {
        // Keep diagnostic data out of Windows clipboard history and device sync.
        let exclude =
            RegisterClipboardFormatW(wide("ExcludeClipboardContentFromMonitorProcessing").as_ptr());
        if exclude == 0 {
            return ClipboardWrite::Failed;
        }
        let handle = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(data.as_slice()));
        if handle.is_null() {
            return ClipboardWrite::Failed;
        }
        let destination = GlobalLock(handle).cast::<u16>();
        if destination.is_null() {
            GlobalFree(handle);
            return ClipboardWrite::Failed;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), destination, data.len());
        GlobalUnlock(handle);
        let marker = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size_of::<u32>());
        if marker.is_null() {
            GlobalFree(handle);
            return ClipboardWrite::Failed;
        }
        if OpenClipboard(window) == 0 {
            GlobalFree(handle);
            GlobalFree(marker);
            return ClipboardWrite::Busy;
        }
        let excluded = EmptyClipboard() != 0 && !SetClipboardData(exclude, marker).is_null();
        let copied = excluded && !SetClipboardData(UNICODE_CLIPBOARD_TEXT, handle).is_null();
        CloseClipboard();
        if !excluded {
            GlobalFree(marker);
        }
        if copied {
            ClipboardWrite::Copied
        } else {
            GlobalFree(handle);
            ClipboardWrite::Failed
        }
    }
}

fn clipboard_code(window: HWND, code_length: CodeLength) -> Option<String> {
    use windows_sys::Win32::System::{
        DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    };

    unsafe {
        if OpenClipboard(window) == 0 {
            return None;
        }
        let result = (|| {
            let handle = GetClipboardData(UNICODE_CLIPBOARD_TEXT);
            if handle.is_null() {
                return None;
            }
            let length = (GlobalSize(handle) / size_of::<u16>()).min(256);
            let data = GlobalLock(handle).cast::<u16>();
            if data.is_null() {
                return None;
            }
            let data = std::slice::from_raw_parts(data, length);
            let text = data
                .iter()
                .position(|&unit| unit == 0)
                .and_then(|end| String::from_utf16(&data[..end]).ok());
            GlobalUnlock(handle);
            let text = text.as_deref()?.trim();
            code_length.accepts(text).then(|| text.to_owned())
        })();
        CloseClipboard();
        result
    }
}

fn stamp() -> String {
    let mut time = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut time) };
    format!(
        "[{:02}:{:02}:{:02}]",
        time.wHour, time.wMinute, time.wSecond
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maintenance::VIN;

    fn with_saved_vin() -> App {
        App::new(
            null_mut(),
            Settings {
                vin: "0024".to_owned(),
                ..Settings::default()
            },
        )
    }

    fn begin_check(app: &mut App) {
        app.maintenance.adb = Some(AdbCheck::Checking {
            step: app.maintenance.live.current().unwrap(),
            deadline: Instant::now() + ADB_WAIT,
            last: None,
        });
    }

    #[test]
    fn service_code_input_respects_the_selected_length() {
        let mut app = with_saved_vin();
        app.dialog = Some(Dialog::Code);
        app.focus = Some(Action::ServiceCode);
        app.settings.code_length = CodeLength::Six;
        for character in "Abc123".chars() {
            assert!(app.char(character));
        }
        assert!(!app.char('x'));
        assert_eq!(app.service_code, "Abc123");
    }

    #[test]
    fn splash_animation_waits_for_the_first_presentation() {
        let mut app = with_saved_vin();
        app.startup = true;
        app.animate = true;
        assert_eq!(app.motion_frame().scene, 0.);

        let now = Instant::now();
        let start = now - SPLASH_DURATION / 8;
        app.splash_first_presented_at = Some(start);
        app.animation = Some(Animation {
            motion: Motion::Splash,
            start,
        });
        assert!((0.12..0.5).contains(&app.motion_frame().scene));
        app.stop_motion();
        assert_eq!(app.motion_frame().scene, 1.);

        app.splash_first_presented_at = Instant::now().checked_sub(SPLASH_DURATION);
        assert_eq!(app.motion_frame().scene, 1.);

        app.splash_first_presented_at = None;
        app.animate = false;
        assert_eq!(app.motion_frame().scene, 1.);
    }

    #[test]
    fn splash_watchdog_opens_the_workspace_without_a_presentation() {
        let mut app = with_saved_vin();
        app.startup = true;

        app.message(null_mut(), WM_TIMER, SPLASH_WATCHDOG_TIMER, 0);

        assert!(!app.startup);
        assert!(app.dirty);
        assert!(app
            .logs
            .iter()
            .any(|row| row.ends_with("Startup splash could not be displayed.")));
    }

    #[test]
    fn close_can_only_be_clicked_once_it_appears_on_the_splash() -> Result<()> {
        let _graphics = GdiPlus::start()?;
        let mut app = with_saved_vin();
        app.startup = true;
        assert!(app.render_surface(ui::WIDTH, ui::HEIGHT, Some(0.)));
        assert!(!app.hits.iter().any(|hit| hit.action == Action::Close));
        app.dirty = true;
        assert!(app.render_surface(ui::WIDTH, ui::HEIGHT, Some(0.3)));
        assert!(app.hits.iter().any(|hit| hit.action == Action::Close));
        Ok(())
    }

    #[test]
    fn head_unit_settings_request_and_connection_requirement_are_logged() {
        let mut app = with_saved_vin();
        app.perform(Action::DeviceSettings);
        assert!(app
            .logs
            .iter()
            .any(|line| line.ends_with("> Open head unit settings")));
        assert!(app
            .logs
            .iter()
            .any(|line| line.ends_with("< Connect one head unit first.")));
    }

    #[test]
    fn clearing_the_command_log_requires_confirmation() {
        let mut app = with_saved_vin();
        app.log("> adb devices -l".to_owned());
        let initial = app.logs.clone();
        app.perform(Action::ConfirmClearLogs);
        assert_eq!(app.logs, initial);

        app.perform(Action::ClearLogs);
        assert!(app.confirm_clear_logs);
        assert_eq!(app.logs, initial);
        assert!(app.key(VK_ESCAPE));
        assert!(!app.confirm_clear_logs);
        assert_eq!(app.logs, initial);

        app.perform(Action::ClearLogs);
        app.perform(Action::ConfirmClearLogs);
        assert!(app.logs.is_empty());
        assert!(!app.confirm_clear_logs);
        assert_eq!(app.logs_top, 0);
    }

    #[test]
    fn arrow_keys_scroll_the_log_during_clear_confirmation() {
        let mut app = with_saved_vin();
        for row in 0..ui::logs_visible(false) + 6 {
            app.log(format!("< Output {row}"));
        }
        app.perform(Action::ClearLogs);
        let bottom = app.logs_top;
        assert_eq!(app.focus, Some(Action::CancelClearLogs));
        assert!(app.key(VK_UP));
        assert_eq!(app.logs_top, bottom - 3);

        app.focus = Some(Action::ConfirmClearLogs);
        assert!(app.key(VK_DOWN));
        assert_eq!(app.logs_top, bottom);
        assert_eq!(app.apps_top, 0);
    }

    #[test]
    fn apk_log_keeps_numeric_version_and_escapes_single_line_fields() {
        let mut app = with_saved_vin();
        app.apply(Event::ApkFiles(vec![Apk {
            path: PathBuf::from("app.apk"),
            name: "app.apk".to_owned(),
            size: 0,
            metadata: Ok(crate::apk::Metadata {
                package: "info.test\n\u{202e}".to_owned(),
                version_name: None,
                version_code: Some(123),
            }),
        }]));

        assert_eq!(app.logs.len(), 1);
        assert!(app.logs[0].ends_with(r"< APK app.apk · info.test\n\u{202e} · 123"));
    }

    #[test]
    fn copying_the_command_log_includes_rows_outside_the_viewport() {
        let mut app = with_saved_vin();
        for row in 0..ui::logs_visible(false) + 4 {
            app.log(format!("< Ответ {row}"));
        }
        let end = app.logs_top;
        assert!(end > 0);
        let expected = app.logs.clone();

        app.copy_logs(|_, text| {
            assert_eq!(text.split("\r\n").collect::<Vec<_>>(), expected);
            ClipboardWrite::Copied
        });
        assert_eq!(app.log_copy_feedback, Some(LogCopyFeedback::Copied));
        app.copy_logs(|_, _| ClipboardWrite::Failed);
        assert_eq!(app.log_copy_feedback, Some(LogCopyFeedback::Failed));
        assert_eq!(app.logs, expected);
        assert_eq!(app.logs_top, end);
    }

    #[test]
    fn keyboard_reaches_the_log_and_close_after_repeated_workflow_actions() {
        let mut app = with_saved_vin();
        app.hits = [
            Action::DialogClose,
            Action::ProgressNext,
            Action::DialogClose,
            Action::CopyLogs,
            Action::Close,
        ]
        .into_iter()
        .map(|action| Hit {
            area: Area::new(0., 0., 1., 1.),
            action,
        })
        .collect();
        app.focus = Some(Action::DialogClose);
        for action in [
            Action::ProgressNext,
            Action::CopyLogs,
            Action::Close,
            Action::DialogClose,
        ] {
            app.move_focus(false);
            assert_eq!(app.focus, Some(action));
        }
        app.move_focus(true);
        assert_eq!(app.focus, Some(Action::Close));
    }

    #[test]
    fn saved_vin_is_complete_and_incomplete_vin_reopens_the_first_step() {
        let mut app = with_saved_vin();
        assert_eq!(app.maintenance.live.status(VIN), Outcome::Success);
        assert_eq!(app.maintenance.live.current(), Some(USB_DEVICE));
        app.vin_digits[3] = b' ';
        app.sync_vin_step();
        assert_eq!(app.maintenance.live.current(), Some(VIN));
        app.vin_digits[3] = b'4';
        app.sync_vin_step();
        assert_eq!(app.maintenance.live.current(), Some(USB_DEVICE));

        let invalid = App::new(
            null_mut(),
            Settings {
                vin: "001234".to_owned(),
                ..Settings::default()
            },
        );
        assert_eq!(invalid.maintenance.live.current(), Some(VIN));
    }

    #[test]
    fn adb_client_check_is_independent_of_the_head_unit_connection() {
        use crate::maintenance::ADB_CLIENT;

        let mut app = with_saved_vin();
        app.dialog = Some(Dialog::Progress);
        begin_check(&mut app);
        app.apply(Event::AdbClientChecked(None));
        assert_eq!(app.maintenance.live.status(ADB_CLIENT), Outcome::Failure);

        app.apply(Event::AdbClientChecked(Some(Adb {
            path: "fixture-adb.exe".into(),
        })));
        app.apply(Event::DeviceScan(Ok(Device::Disconnected)));
        assert_eq!(app.maintenance.live.status(ADB_CLIENT), Outcome::Success);
        assert_eq!(app.maintenance.live.current(), Some(USB_DEVICE));
        assert_eq!(app.maintenance.live.status(ADB_READY), Outcome::Pending);

        app.apply(Event::DeviceScan(Ok(Device::Ready("head-unit".into()))));
        assert_eq!(app.maintenance.live.current(), Some(ADB_READY));
        assert_eq!(app.maintenance.live.outcome(), Outcome::Success);
        app.perform(Action::ProgressNext);
        assert_eq!(app.maintenance.live.current(), Some(APK_READ));
    }

    #[test]
    fn polling_waits_for_adb_and_ignores_a_late_result_after_cancellation() {
        let mut app = with_saved_vin();
        app.dialog = Some(Dialog::Progress);
        begin_check(&mut app);
        app.apply(Event::DeviceScan(Ok(Device::Unauthorized)));
        assert_eq!(app.maintenance.live.current(), Some(ADB_READY));
        assert_eq!(app.maintenance.live.outcome(), Outcome::Pending);
        assert!(matches!(
            app.maintenance.adb,
            Some(AdbCheck::Checking {
                last: Some(Device::Unauthorized),
                ..
            })
        ));

        app.perform(Action::CancelProgressCheck);
        app.apply(Event::DeviceScan(Ok(Device::Ready("test".into()))));
        assert!(matches!(app.maintenance.adb, Some(AdbCheck::Cancelled)));
        assert_eq!(app.maintenance.live.outcome(), Outcome::Pending);
    }

    #[test]
    fn package_check_skips_unneeded_install_steps_and_rejects_a_late_result() {
        let mut app = with_saved_vin();
        app.dialog = Some(Dialog::Progress);
        while app.maintenance.live.current() != Some(INVENTORY) {
            if app.maintenance.live.outcome() == Outcome::Pending {
                assert!(app.maintenance.live.mark(Outcome::Success));
            }
            assert!(app.maintenance.live.advance());
        }
        app.apks
            .push(example_apk("Sample.apk", "com.example.sample"));
        let installed = BTreeMap::from([("com.example.sample".to_owned(), 1)]);
        app.maintenance.package_request = Some(PackageRequest::new(1, INVENTORY));
        app.perform(Action::CancelProgressCheck);
        app.apply(Event::PackageVersions {
            request: 1,
            result: Ok(installed.clone()),
        });
        assert_eq!(app.maintenance.live.outcome(), Outcome::Pending);
        assert!(app.maintenance.package_report.is_none());

        app.maintenance.package_request = Some(PackageRequest::new(2, INVENTORY));
        app.apply(Event::PackageVersions {
            request: 2,
            result: Ok(installed),
        });
        assert_eq!(app.maintenance.live.outcome(), Outcome::AlreadyPresent);
        app.perform(Action::ProgressNext);
        assert_eq!(app.maintenance.live.current(), Some(SUMMARY));
        assert_eq!(app.maintenance.live.status(APP_CHECK), Outcome::Skipped);
        assert!(app.maintenance.package_request.is_none());
        assert!(app.maintenance.package_report.as_ref().unwrap().all_match());
    }

    #[test]
    fn differing_versions_start_the_live_install_stages() {
        let mut app = with_saved_vin();
        // A window handle is required for the stage timers and the poll timer.
        app.window = std::ptr::dangling_mut::<std::ffi::c_void>();
        app.dialog = Some(Dialog::Progress);
        app.maintenance.target_serial = Some("head-unit".to_owned());
        while app.maintenance.live.current() != Some(INVENTORY) {
            if app.maintenance.live.outcome() == Outcome::Pending {
                assert!(app.maintenance.live.mark(Outcome::Success));
            }
            assert!(app.maintenance.live.advance());
        }
        app.apks
            .push(example_apk("Sample.apk", "com.example.sample"));
        app.maintenance.package_report = Some(PackageReport::compare(&app.apks, BTreeMap::new()));
        assert!(app.maintenance.live.mark(Outcome::Success));

        app.perform(Action::ProgressNext);

        assert_eq!(app.maintenance.live.current(), Some(INSTALLER_CHECK));
        // The stage runs for real, so without an authorized ADB session the
        // installer check reports the failure instead of staying pending.
        assert_eq!(
            app.maintenance.live.status(INSTALLER_CHECK),
            Outcome::Failure
        );
        assert!(app
            .logs
            .iter()
            .any(|line| line.contains("No authorized ADB session")));
    }

    #[test]
    fn the_live_installer_step_offers_the_install_action() -> Result<()> {
        let _graphics = GdiPlus::start()?;
        let mut app = with_saved_vin();
        app.dialog = Some(Dialog::Progress);
        while app.maintenance.live.current() != Some(INSTALLER_CHECK) {
            if app.maintenance.live.outcome() == Outcome::Pending {
                assert!(app.maintenance.live.mark(Outcome::Success));
            }
            assert!(app.maintenance.live.advance());
        }

        app.render_surface(ui::WIDTH, ui::HEIGHT, Some(1.));

        assert!(app
            .hits
            .iter()
            .any(|hit| hit.action == Action::CheckProgressAdb));
        Ok(())
    }

    /// Walks the live workflow to `step` the way the finished checks and the
    /// user clicking "Next step" would.
    fn advance_live(app: &mut App, step: usize) {
        while app.maintenance.live.current() != Some(step) {
            if app.maintenance.live.outcome() == Outcome::Pending {
                app.maintenance.live.mark(Outcome::Success);
            }
            app.maintenance.live.advance();
        }
    }

    fn sample_apk() -> (PathBuf, String, Option<u64>) {
        (
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
            "com.example.sample".to_owned(),
            Some(7_u64),
        )
    }

    #[test]
    fn the_install_stage_hands_the_apk_to_the_helper_on_the_head_unit() -> Result<()> {
        let head = adb::fake::Head::answering("session=17\ncommitted=17\n")?;
        let work = vec![sample_apk()];
        let mut lines = Vec::new();
        let already_ready = install_stage(
            &head.adb(),
            "SERIAL",
            "",
            INSTALL,
            &work,
            &AtomicBool::new(false),
            &mut |entry| lines.push(entry),
        )?;
        assert!(
            !already_ready,
            "the helper installed the package, it was not already there"
        );
        // `cmd.exe` re-quotes arguments holding an `=`, so compare unquoted.
        let calls = head.calls().replace('"', "");
        assert!(
            calls.contains(
                "app_process /system/bin InstallHelper /data/local/tmp/com.example.sample.apk com.example.sample 7"
            ),
            "{calls}"
        );
        assert!(
            calls.contains("rm -f /data/local/tmp/com.example.sample.apk"),
            "{calls}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line == "< com.example.sample: committed session 17"),
            "{lines:?}"
        );
        Ok(())
    }

    #[test]
    fn the_install_stage_fails_when_the_head_unit_rejects_the_package() -> Result<()> {
        let head = adb::fake::Head::answering(
            "session=17\nfailed=com.example.sample 7 is not installed\n",
        )?;
        let work = vec![sample_apk()];
        let error = install_stage(
            &head.adb(),
            "SERIAL",
            "",
            INSTALL,
            &work,
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .err()
        .context("a package the firmware rejects must not pass the stage")?;
        assert!(format!("{error:#}").contains("is not installed"));
        // The transferred copy stays on the head unit for the next attempt.
        assert!(!head.calls().contains("rm -f"), "{}", head.calls());
        Ok(())
    }

    #[test]
    fn an_install_stage_with_nothing_to_do_says_so_instead_of_passing() -> Result<()> {
        let head = adb::fake::Head::answering("")?;
        for step in [TRANSFER, INSTALL] {
            let error = install_stage(
                &head.adb(),
                "SERIAL",
                "",
                step,
                &[],
                &AtomicBool::new(false),
                &mut |_| {},
            )
            .err()
            .context("an empty work list must not look like a finished stage")?;
            assert!(format!("{error:#}").contains("no APK"), "{error:#}");
        }
        // A step the stage does not implement cannot report that the head unit
        // is already where it should be; that answer belongs to one step only.
        let error = install_stage(
            &head.adb(),
            "SERIAL",
            "",
            APP_CHECK,
            &[],
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .err()
        .context("a step without a stage must not report a result")?;
        assert!(
            format!("{error:#}").contains("no installation stage"),
            "{error:#}"
        );
        Ok(())
    }

    #[test]
    fn a_committed_install_moves_the_workflow_to_the_version_check() {
        let mut app = with_saved_vin();
        advance_live(&mut app, INSTALL);
        app.maintenance.install = Some(PackageRequest::new(1, INSTALL));
        app.apply(Event::InstallStage {
            request: 1,
            step: INSTALL,
            result: Ok(false),
        });
        assert_eq!(app.maintenance.live.status(INSTALL), Outcome::Success);
        assert_eq!(app.maintenance.live.current(), Some(APP_CHECK));
    }

    #[test]
    fn a_rejected_install_stops_the_workflow_without_claiming_success() {
        let mut app = with_saved_vin();
        advance_live(&mut app, INSTALL);
        app.maintenance.install = Some(PackageRequest::new(1, INSTALL));
        app.apply(Event::InstallStage {
            request: 1,
            step: INSTALL,
            result: Err("com.example.sample 7 is not installed".to_owned()),
        });
        assert_eq!(app.maintenance.live.status(INSTALL), Outcome::Failure);
        assert_eq!(app.maintenance.live.current(), Some(INSTALL));
        assert!(app
            .logs
            .iter()
            .any(|line| line.contains("Install stage failed")));
        assert!(!app
            .logs
            .iter()
            .any(|line| line.contains("Install stage finished")));
    }
}
