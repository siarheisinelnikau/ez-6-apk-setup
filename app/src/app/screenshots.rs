//! The screenshot harness: builds a window that shows one screen once.

use super::*;

pub(super) fn preview(
    window: HWND,
    screen: &str,
    (language, theme): (Language, Theme),
) -> Result<App> {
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
    // A screenshot has to come out the same on any day, so the offered
    // engineering menu codes are pinned to a fixed head unit date.
    app.refresh_pins(time::Date::from_calendar_date(
        2026,
        time::Month::November,
        30,
    )?);
    app.device = Device::Disconnected;
    match screen {
        "" | "home" | "home-vin-complete" => {}
        "startup" => app.startup = true,
        "settings" => {
            app.page = Page::Settings;
            app.settings.password.clear();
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
        "progress-live-connected" | "progress-live-offline" => {
            app.dialog = Some(Dialog::Progress);
            while app
                .maintenance
                .steps()
                .current()
                .is_some_and(|step| step < ADB_READY)
            {
                app.maintenance.steps_mut().mark(Outcome::Success);
                app.maintenance.steps_mut().advance();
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
                app.maintenance.steps_mut().mark(Outcome::Failure);
            } else {
                app.maintenance.steps_mut().mark(Outcome::Success);
            }
        }
        "progress-home" => {
            app.maintenance.mode =
                Mode::showing_demo(demo_case(&format!("progress-{}-pending", APK_READ + 1))?);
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
                app.apply(Event::DeviceScan(Ok(Device::Unauthorized.into())));
            }
        }
        "progress-live-locked" => {
            // The confirmed pass is on the head unit: the window holds, and
            // every way off the card reads as "not now".
            app.dialog = Some(Dialog::Progress);
            app.device = Device::Ready("DEMO-HEAD-UNIT".to_owned());
            app.maintenance.target_serial = Some("DEMO-HEAD-UNIT".to_owned());
            while app
                .maintenance
                .steps()
                .current()
                .is_some_and(|step| step < PREPARATION)
            {
                app.maintenance.steps_mut().mark(Outcome::Success);
                app.maintenance.steps_mut().advance();
            }
            app.inspected_step = Some(PREPARATION);
            app.maintenance
                .preparation
                .record_policy(crate::maintenance::Policy::Blocked);
            app.maintenance.steps_mut().mark(Outcome::Failure);
            app.maintenance.install_block = Some(crate::model::InstallBlock::FirmwareDenied);
            let mut request = PackageRequest::new(1, PREPARATION);
            request.confirmed = true;
            app.maintenance.install = Some(request);
            app.log_text(
                "> Preparation entered: the firmware setting and the install policy.",
                "> Вход в подготовку: настройка прошивки и политика установки.",
            );
        }
        "progress-live-install"
        | "progress-live-review-install"
        | "progress-live-blocked"
        | "progress-live-unconfirmed"
        | "progress-live-preparation"
        | "progress-live-prepared" => {
            app.dialog = Some(Dialog::Progress);
            app.device = Device::Ready("DEMO-HEAD-UNIT".to_owned());
            app.maintenance.target_serial = Some("DEMO-HEAD-UNIT".to_owned());
            app.apks
                .push(example_apk("Offline Maps.apk", "com.example.maps"));
            app.maintenance.package_report =
                Some(PackageReport::compare(&app.apks, BTreeMap::new()));
            let target = if matches!(
                screen,
                "progress-live-blocked" | "progress-live-preparation" | "progress-live-unconfirmed"
            ) {
                PREPARATION
            } else {
                INSTALL
            };
            while app
                .maintenance
                .steps()
                .current()
                .is_some_and(|step| step < target)
            {
                app.maintenance.steps_mut().mark(Outcome::Success);
                app.maintenance.steps_mut().advance();
            }
            if screen == "progress-live-review-install" {
                app.inspected_step = Some(INVENTORY);
            }
            if matches!(
                screen,
                "progress-live-preparation"
                    | "progress-live-prepared"
                    | "progress-live-unconfirmed"
            ) {
                app.inspected_step = Some(PREPARATION);
            }
            if screen == "progress-live-blocked" || screen == "progress-live-preparation" {
                // The firmware refuses, so the two operations are owed and
                // the card offers the one confirmation that writes them.
                app.maintenance
                    .preparation
                    .record_policy(crate::maintenance::Policy::Blocked);
                app.maintenance.steps_mut().mark(Outcome::Failure);
                app.maintenance.install_block = Some(crate::model::InstallBlock::FirmwareDenied);
                app.log_text(
                    "The head unit firmware blocks installation over ADB.",
                    "Прошивка запрещает установку APK через ADB.",
                );
            }
            if screen == "progress-live-unconfirmed" {
                // The flag was read three times and never came back: neither
                // operation ran, and the card says so instead of blaming them.
                app.maintenance
                    .preparation
                    .record_policy(crate::maintenance::Policy::Unconfirmed);
                app.maintenance.steps_mut().mark(Outcome::Failure);
                app.maintenance
                    .install_block
                    .replace(crate::model::InstallBlock::PolicyUnknown);
                app.log_text(
                    "< Policy flag unreadable. Reading again, attempt 2/3.",
                    "< Флаг не прочитан. Повторяем чтение, попытка 2/3.",
                );
                app.log_text(
                    "< Policy flag unreadable. Reading again, attempt 3/3.",
                    "< Флаг не прочитан. Повторяем чтение, попытка 3/3.",
                );
                app.log_text(
                    "< Permission check exited: access unconfirmed. No system settings changed.",
                    "< Выход из проверки допуска. Допуск не подтверждён. Настройки не менялись.",
                );
            }
            if screen == "progress-live-prepared" {
                app.maintenance
                    .preparation
                    .record_policy(crate::maintenance::Policy::Allowed);
                app.maintenance.preparation.record_operations(
                    crate::maintenance::Outcome::Success,
                    crate::maintenance::Outcome::Success,
                );
                app.maintenance.install_block = None;
            }
        }
        "progress-live-downgrade" => {
            app.dialog = Some(Dialog::Progress);
            while app
                .maintenance
                .steps()
                .current()
                .is_some_and(|step| step < INVENTORY)
            {
                app.maintenance.steps_mut().mark(Outcome::Success);
                app.maintenance.steps_mut().advance();
            }
            app.apks
                .push(example_apk("Offline Maps.apk", "com.example.maps"));
            app.apks
                .push(example_apk("Music Player.apk", "com.example.music"));
            app.maintenance.package_report = Some(PackageReport::compare(
                &app.apks,
                BTreeMap::from([("com.example.maps".to_owned(), 9_999)]),
            ));
            app.maintenance.steps_mut().mark(Outcome::Failure);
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
                .steps()
                .current()
                .is_some_and(|step| step < target)
            {
                app.maintenance.steps_mut().mark(Outcome::Success);
                app.maintenance.steps_mut().advance();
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
                app.maintenance.steps_mut().mark(Outcome::Success);
            } else if screen == "progress-live-report" {
                app.maintenance.steps_mut().advance();
                app.maintenance.steps_mut().mark(Outcome::Failure);
                app.maintenance.steps_mut().show_summary();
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
                    digest: None,
                    metadata: Ok(Metadata {
                        package: "com.example.companion".to_owned(),
                        version_name: Some("1.0.0".to_owned()),
                        version_code: Some(1),
                        min_sdk: None,
                    }),
                    bundle: None,
                });
            }
        }
        _ if screen.starts_with("progress") => {
            app.dialog = Some(Dialog::Progress);
            app.maintenance.mode = Mode::showing_demo(demo_case(screen)?);
        }
        _ => bail!("Unknown screenshot view"),
    }
    if !app.maintenance.mode.is_live() {
        let demo = app.maintenance.steps();
        if let Some(step) = demo.previous() {
            app.log_step_result(step, demo.status(step));
        }
        if let Some(step) = demo
            .current()
            .filter(|_| demo.outcome() != Outcome::Pending)
        {
            app.log_step_result(step, demo.outcome());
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

pub(super) fn example_apk(name: &str, package: &str) -> Apk {
    Apk {
        name: name.to_owned(),
        size: 8_192,
        path: name.into(),
        digest: None,
        metadata: Ok(Metadata {
            package: package.to_owned(),
            version_name: Some("1.0.0".to_owned()),
            version_code: Some(1),
            min_sdk: None,
        }),
        bundle: None,
    }
}

pub(super) fn demo_case(screen: &str) -> Result<Progress> {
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

#[cfg(feature = "dev-tools")]
pub(super) fn screenshot(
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
