//! The workflow as the window drives it: the step list, the head unit
//! answers that move it, and the clicks that start and stop a stage.

#![expect(
    clippy::unwrap_used,
    reason = "a test reports a problem by panicking, and unwrap is the shortest way to say which assertion failed"
)]
use super::*;
use super::{
    head_unit::{install_stage, InstallFile},
    screenshots::example_apk,
};
use crate::maintenance::steps::{StepView, Tone, Voice};
use crate::maintenance::{PREPARATION, RECONNECT, STEPS, VIN};
use crate::model::{HeadUnitError, InstallBlock, InstallStageOutcome};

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
        step: app.maintenance.steps().current().unwrap(),
        deadline: Instant::now() + ADB_WAIT,
        last: None,
    });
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
    assert!(app.startup_art.is_some());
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
        digest: None,
        metadata: Ok(crate::apk::Metadata {
            package: "info.test\n\u{202e}".to_owned(),
            version_name: None,
            version_code: Some(123),
            min_sdk: None,
        }),
        bundle: None,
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
    assert_eq!(app.maintenance.steps().status(VIN), Outcome::Success);
    assert_eq!(app.maintenance.steps().current(), Some(USB_DEVICE));
    app.vin_digits[3] = b' ';
    app.sync_vin_step();
    assert_eq!(app.maintenance.steps().current(), Some(VIN));
    app.vin_digits[3] = b'4';
    app.sync_vin_step();
    assert_eq!(app.maintenance.steps().current(), Some(USB_DEVICE));

    let invalid = App::new(
        null_mut(),
        Settings {
            vin: "001234".to_owned(),
            ..Settings::default()
        },
    );
    assert_eq!(invalid.maintenance.steps().current(), Some(VIN));
}

#[test]
fn adb_client_check_is_independent_of_the_head_unit_connection() {
    use crate::maintenance::ADB_CLIENT;

    let mut app = with_saved_vin();
    app.dialog = Some(Dialog::Progress);
    begin_check(&mut app);
    app.apply(Event::AdbClientChecked(None));
    assert_eq!(app.maintenance.steps().status(ADB_CLIENT), Outcome::Failure);

    app.apply(Event::AdbClientChecked(Some(Adb::new(
        "fixture-adb.exe".into(),
    ))));
    app.apply(Event::DeviceScan(Ok(Device::Disconnected.into())));
    assert_eq!(app.maintenance.steps().status(ADB_CLIENT), Outcome::Success);
    assert_eq!(app.maintenance.steps().current(), Some(USB_DEVICE));
    assert_eq!(app.maintenance.steps().status(ADB_READY), Outcome::Pending);

    app.apply(Event::DeviceScan(Ok(
        Device::Ready("head-unit".into()).into()
    )));
    assert_eq!(app.maintenance.steps().current(), Some(ADB_READY));
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Success);
    app.perform(Action::ProgressNext);
    assert_eq!(app.maintenance.steps().current(), Some(APK_READ));
}

#[test]
fn polling_waits_for_adb_and_ignores_a_late_result_after_cancellation() {
    let mut app = with_saved_vin();
    app.dialog = Some(Dialog::Progress);
    begin_check(&mut app);
    app.apply(Event::DeviceScan(Ok(Device::Unauthorized.into())));
    assert_eq!(app.maintenance.steps().current(), Some(ADB_READY));
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Pending);
    assert!(matches!(
        app.maintenance.adb,
        Some(AdbCheck::Checking {
            last: Some(Device::Unauthorized),
            ..
        })
    ));

    app.perform(Action::CancelProgressCheck);
    app.apply(Event::DeviceScan(Ok(Device::Ready("test".into()).into())));
    assert!(matches!(app.maintenance.adb, Some(AdbCheck::Cancelled)));
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Pending);
}

#[test]
fn a_late_scan_only_restarts_polling_after_an_explicit_check() -> Result<()> {
    for retry_while_scanning in [false, true] {
        let head = adb::emulator::Head::fresh()?;
        let mut app = with_saved_vin();
        app.window = std::ptr::dangling_mut::<std::ffi::c_void>();
        app.dialog = Some(Dialog::Progress);
        app.adb = Some(head.adb());
        begin_check(&mut app);
        app.scanning = true;
        app.perform(Action::CancelProgressCheck);
        if retry_while_scanning {
            app.perform(Action::CheckProgressAdb);
            assert!(app.maintenance.adb.is_none());
        }
        app.apply(Event::DeviceScan(Ok(
            Device::Ready("EMULATOR".into()).into()
        )));
        assert_eq!(app.device, Device::Ready("EMULATOR".into()));
        if !retry_while_scanning {
            assert!(matches!(app.maintenance.adb, Some(AdbCheck::Cancelled)));
            assert!(!app.scanning);
            assert!(head.calls().is_empty());
            app.perform(Action::CheckProgressAdb);
        }
        assert!(app.scanning);
        let deadline = Instant::now() + Duration::from_secs(30);
        while app.scanning {
            let event = app
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
            app.apply(event);
        }
        assert_eq!(app.maintenance.steps().current(), Some(ADB_READY));
        assert_eq!(app.maintenance.steps().outcome(), Outcome::Success);
    }
    Ok(())
}

#[test]
fn a_changed_or_disconnected_device_expires_previous_install_results() {
    for device in [
        Device::Ready("other-head-unit".into()),
        Device::Disconnected,
    ] {
        let mut app = with_saved_vin();
        app.device = Device::Ready("previous-head-unit".into());
        app.maintenance.target_serial = Some("previous-head-unit".into());
        app.maintenance.install_transport = Some(1);
        app.apks
            .push(example_apk("Sample.apk", "com.example.sample"));
        app.maintenance.package_report = Some(PackageReport::compare(
            &app.apks,
            BTreeMap::from([("com.example.sample".to_owned(), 1)]),
        ));
        advance_live(&mut app, SUMMARY);
        assert!(app.maintenance.steps_mut().mark(Outcome::Success));
        assert!(app.maintenance.steps_mut().advance());
        app.apply(Event::DeviceScan(Ok(device.into())));

        assert!(app.maintenance.target_serial.is_none());
        assert!(app.maintenance.install_transport.is_none());
        assert!(app.maintenance.package_report.is_none());
        assert_eq!(app.maintenance.steps().current(), Some(DISCOVERY));
        assert_eq!(app.maintenance.steps().status(APP_CHECK), Outcome::Pending);
        assert_eq!(app.maintenance.steps().status(SUMMARY), Outcome::Pending);
    }
}

/// One cable, one head unit: a reconnection proves the same serial again, so
/// the saved approval follows the fresh transport instead of the whole
/// workflow being wiped back to discovery.
#[test]
fn the_same_serial_keeps_results_and_moves_the_approval_to_a_fresh_transport() {
    for (transport_id, approved) in [(Some(1), Some(1)), (Some(2), Some(2)), (None, None)] {
        let mut app = with_saved_vin();
        app.device = Device::Ready("head-unit".into());
        app.maintenance.target_serial = Some("head-unit".into());
        app.maintenance.install_transport = Some(1);
        app.maintenance.package_report = Some(PackageReport::compare(&[], BTreeMap::new()));
        advance_live(&mut app, SUMMARY);

        app.apply(Event::DeviceScan(Ok(crate::model::DeviceScan {
            device: Device::Ready("head-unit".into()),
            transport_id,
        })));
        assert!(app.maintenance.package_report.is_some());
        assert_eq!(app.maintenance.install_transport, approved);
        assert_eq!(app.maintenance.steps().current(), Some(SUMMARY));
        if transport_id == Some(1) {
            assert_eq!(logged(&app, "answered on the same serial"), 0);
        } else {
            assert_eq!(logged(&app, "answered on the same serial"), 1);
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn switching_workflow_modes_discards_previous_install_approval() {
    let mut app = with_saved_vin();
    app.dialog = Some(Dialog::Progress);
    app.maintenance.target_serial = Some("previous-head-unit".into());
    app.maintenance.install_transport = Some(1);
    app.maintenance.package_report = Some(PackageReport::compare(&[], BTreeMap::new()));
    advance_live(&mut app, INSTALL);
    app.perform(Action::ProgressMode);
    app.perform(Action::ProgressMode);

    assert!(app.maintenance.mode.is_live());
    assert_eq!(app.maintenance.steps().current(), Some(USB_DEVICE));
    assert!(app.maintenance.target_serial.is_none());
    assert!(app.maintenance.install_transport.is_none());
    assert!(app.maintenance.package_report.is_none());
}

#[test]
fn package_check_skips_unneeded_install_steps_and_rejects_a_late_result() {
    let mut app = with_saved_vin();
    app.dialog = Some(Dialog::Progress);
    while app.maintenance.steps().current() != Some(INVENTORY) {
        if app.maintenance.steps().outcome() == Outcome::Pending {
            assert!(app.maintenance.steps_mut().mark(Outcome::Success));
        }
        assert!(app.maintenance.steps_mut().advance());
    }
    app.apks
        .push(example_apk("Sample.apk", "com.example.sample"));
    let installed = BTreeMap::from([("com.example.sample".to_owned(), 1)]);
    app.maintenance.package_request = Some(PackageRequest::new(1, INVENTORY));
    app.perform(Action::CancelProgressCheck);
    app.apply(Event::PackageVersions {
        request: 1,
        result: Ok((1, installed.clone())),
    });
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Pending);
    assert!(app.maintenance.package_report.is_none());

    app.maintenance.package_request = Some(PackageRequest::new(2, INVENTORY));
    app.apply(Event::PackageVersions {
        request: 2,
        result: Ok((1, installed)),
    });
    assert_eq!(app.maintenance.steps().outcome(), Outcome::AlreadyPresent);
    app.perform(Action::ProgressNext);
    assert_eq!(app.maintenance.steps().current(), Some(SUMMARY));
    assert_eq!(app.maintenance.steps().status(APP_CHECK), Outcome::Skipped);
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
    while app.maintenance.steps().current() != Some(INVENTORY) {
        if app.maintenance.steps().outcome() == Outcome::Pending {
            assert!(app.maintenance.steps_mut().mark(Outcome::Success));
        }
        assert!(app.maintenance.steps_mut().advance());
    }
    app.apks
        .push(example_apk("Sample.apk", "com.example.sample"));
    app.maintenance.package_report = Some(PackageReport::compare(&app.apks, BTreeMap::new()));
    assert!(app.maintenance.steps_mut().mark(Outcome::Success));

    app.perform(Action::ProgressNext);

    assert_eq!(app.maintenance.steps().current(), Some(PREPARATION));
    // The stage runs for real, so without an authorized ADB session the
    // installer check reports the failure instead of staying pending.
    assert_eq!(
        app.maintenance.steps().status(PREPARATION),
        Outcome::Failure
    );
    assert!(app
        .logs
        .iter()
        .any(|line| line.contains("No authorized ADB session")));
}

#[test]
fn install_action_is_only_reachable_with_the_consent_details_visible() -> Result<()> {
    let _graphics = GdiPlus::start()?;
    let mut app = with_saved_vin();
    app.dialog = Some(Dialog::Progress);
    advance_live(&mut app, INSTALL);
    app.render_surface(ui::WIDTH, ui::HEIGHT, Some(1.));
    assert!(app.hits.iter().any(|hit| hit.action == Action::InstallApks));

    app.perform(Action::ProgressInspect(PREPARATION));
    // A hit from the old frame can arrive before the next paint.
    app.perform(Action::InstallApks);
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Pending);
    assert!(app.maintenance.install.is_none());

    app.render_surface(ui::WIDTH, ui::HEIGHT, Some(1.));
    assert!(!app.hits.iter().any(|hit| hit.action == Action::InstallApks));
    for y in [241., 292., 343.] {
        assert!(app.at(470., y).is_none());
    }
    assert!(app
        .hits
        .iter()
        .any(|hit| hit.action == Action::ProgressInspect(INSTALL)));

    app.perform(Action::ProgressInspect(INSTALL));
    app.render_surface(ui::WIDTH, ui::HEIGHT, Some(1.));
    assert!(app.hits.iter().any(|hit| hit.action == Action::InstallApks));
    Ok(())
}

/// Walks the live workflow to `step` the way the finished checks and the
/// user clicking "Next step" would.
fn advance_live(app: &mut App, step: usize) {
    while app.maintenance.steps().current() != Some(step) {
        if app.maintenance.steps().outcome() == Outcome::Pending {
            app.maintenance.steps_mut().mark(Outcome::Success);
        }
        app.maintenance.steps_mut().advance();
    }
}

fn selected_apk(head: &adb::emulator::Head) -> Result<crate::apk::Apk> {
    let path = head.write("sample APK.apk", &crate::apk::tests::sample_apk())?;
    let apk = crate::apk::Apk::from_path(path);
    let metadata = apk.metadata.as_ref().unwrap();
    head.track_apk(&apk.path, &metadata.package, metadata.version_code.unwrap())?;
    Ok(apk)
}

fn install_file(apk: &crate::apk::Apk) -> InstallFile {
    let meta = apk.metadata.as_ref().unwrap();
    let (path, base_name, digest, splits, base_is_split_required, required_split_types) =
        if let Some(bundle) = &apk.bundle {
            let base = bundle.base();
            (
                base.path.clone(),
                base.name
                    .rsplit('/')
                    .next()
                    .unwrap_or(&base.name)
                    .to_owned(),
                base.digest,
                bundle.splits().cloned().collect(),
                base.is_split_required,
                bundle.required_split_types.clone(),
            )
        } else {
            (
                apk.path.clone(),
                "selected.apk".to_owned(),
                apk.digest.unwrap(),
                Vec::new(),
                false,
                None,
            )
        };
    InstallFile {
        path,
        base_name,
        package: meta.package.clone(),
        version: meta.version_code.unwrap(),
        min_sdk: meta.min_sdk,
        digest,
        splits,
        base_is_split_required,
        required_split_types,
    }
}

#[test]
fn a_device_scan_waits_for_the_head_unit_to_be_free() {
    let mut app = with_saved_vin();
    app.window = std::ptr::dangling_mut::<std::ffi::c_void>();
    // The head unit answers one operation at a time: a scan started beside an
    // installation stage would interleave with it in the log and on the cable.
    app.maintenance.install = Some(PackageRequest::new(1, INSTALL));
    app.refresh_devices();
    assert!(
        !app.scanning,
        "a device scan must not run beside an installation stage"
    );

    app.maintenance.install = None;
    app.maintenance.package_request = Some(PackageRequest::new(2, APP_CHECK));
    app.refresh_devices();
    assert!(
        !app.scanning,
        "a device scan must not run beside a package check"
    );

    // With the head unit free, the same call does start a scan.
    app.maintenance.package_request = None;
    app.refresh_devices();
    assert!(app.scanning, "a free head unit accepts a device scan");
}

fn live_app(head: &adb::emulator::Head, step: usize) -> Result<App> {
    let mut app = with_saved_vin();
    app.window = std::ptr::dangling_mut::<std::ffi::c_void>();
    app.animate = false;
    app.adb = Some(head.adb());
    app.settings.password = "fixture-secret".to_owned();
    app.maintenance.target_serial = Some("EMULATOR".to_owned());
    app.apks.push(selected_apk(head)?);
    advance_live(&mut app, step);
    Ok(app)
}

/// How many times the log says this. The window wraps a long line over
/// several rows, so the whole log is read as one text.
fn logged(app: &App, phrase: &str) -> usize {
    let words = app
        .logs
        .join(" ")
        .split_whitespace()
        // A wrapped line continues with its own "< " marker, which would
        // otherwise stand in the middle of the sentence.
        .filter(|word| !matches!(*word, "<" | ">"))
        .collect::<Vec<_>>()
        .join(" ");
    words.matches(phrase).count()
}

fn wait_for_step(app: &mut App, step: usize, outcome: Outcome) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.maintenance.steps().current() != Some(step)
        || app.maintenance.steps().outcome() == Outcome::Pending
    {
        if app.maintenance.steps().outcome() == Outcome::Failure {
            bail!("Unexpected workflow failure: {}", app.logs.join("\n"));
        }
        let event = app
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .with_context(|| format!("No result for step {step}: {}", app.logs.join("\n")))?;
        app.apply(event);
    }
    assert_eq!(
        app.maintenance.steps().outcome(),
        outcome,
        "{}",
        app.logs.join("\n")
    );
    Ok(())
}

/// Waits until the run rests on a step, whatever its outcome is.
fn reach(app: &mut App, step: usize) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.maintenance.steps().current() != Some(step) {
        // A successful recovery is a check like the others: the operator
        // clicks "Next step" once ADB is back.
        if app.maintenance.steps().current() == Some(RECONNECT)
            && app.maintenance.steps().outcome() == Outcome::Success
        {
            app.perform(Action::ProgressNext);
            continue;
        }
        let event = app
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .with_context(|| {
                format!(
                    "The run never reached step {step}: {}",
                    app.logs.join(
                        "
"
                    )
                )
            })?;
        app.apply(event);
    }
    Ok(())
}

/// Waits for the head unit to answer the stage that is running. The step
/// keeps the outcome of its check while a confirmed pass runs, so the wait
/// is on the request and not on the step.
fn wait_for_stage(app: &mut App) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.maintenance.install.is_some() {
        let event = app
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .with_context(|| {
                format!(
                    "No stage result: {}",
                    app.logs.join(
                        "
"
                    )
                )
            })?;
        app.apply(event);
    }
    Ok(())
}

fn wait_for_install_confirmation(app: &mut App) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.maintenance.steps().current() != Some(INSTALL) || app.maintenance.install.is_some() {
        // A successful recovery is a check like the others: the operator
        // clicks "Next step" once ADB is back.
        if app.maintenance.steps().current() == Some(RECONNECT)
            && app.maintenance.steps().outcome() == Outcome::Success
        {
            app.perform(Action::ProgressNext);
            continue;
        }
        let event = app
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .with_context(|| {
                format!(
                    "The installation never became current: {}",
                    app.logs.join("\n")
                )
            })?;
        app.apply(event);
    }
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Pending);
    Ok(())
}

#[test]
fn a_bundle_installs_base_and_selected_splits() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let path = head.write("navigator.apkm", &crate::apk::tests::sample_bundle_apkm())?;
    let bundle = Apk::from_path(path);
    assert!(bundle.bundle.is_some());
    let mut app = live_app(&head, INVENTORY)?;
    app.apks.clear();
    head.track_apk(
        &bundle.bundle.as_ref().unwrap().base().path,
        "com.example.sample",
        123,
    )?;
    app.apks.push(bundle);
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_install_confirmation(&mut app)?;
    app.perform(Action::InstallApks);
    if let Err(error) = wait_for_step(&mut app, APP_CHECK, Outcome::Success) {
        println!("multiple debug:\n{}", head.read("state/multiple-debug.txt"));
        println!(
            "installed paths:\n{}",
            head.adb()
                .package_paths("EMULATOR", "com.example.sample", &mut |_| {})
                .unwrap_or_default()
                .join("\n")
        );
        return Err(error);
    }
    println!("multiple debug:\n{}", head.read("state/multiple-debug.txt"));
    let calls = head.calls();
    assert!(
        calls.contains("install-multiple --streaming -r -g --user 0 --pkg com.example.sample "),
        "{calls}"
    );
    assert_eq!(calls.matches("install-multiple").count(), 1);
    assert!(calls.contains("split_config.arm64_v8a.apk"), "{calls}");
    assert!(calls.contains("split_config.xxhdpi.apk"), "{calls}");
    assert!(!calls.contains("split_config.xxxhdpi.apk"));
    assert_eq!(head.read("installed/com.example.sample.apk").trim(), "123");
    Ok(())
}

#[test]
fn live_install_waits_for_confirmation_then_streams_and_verifies() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    let before_check = head.calls();
    app.perform(Action::ProgressNext);
    assert_eq!(app.maintenance.steps().current(), Some(PREPARATION));
    wait_for_install_confirmation(&mut app)?;
    assert_eq!(app.maintenance.steps().status(INSTALL), Outcome::Pending);
    assert!(!head.calls().contains(" install "), "{}", head.calls());
    assert!(app.maintenance.install.is_none());

    assert_eq!(
        app.maintenance.steps().status(PREPARATION),
        Outcome::Success
    );
    let calls = head.calls();
    assert_eq!(
        calls
            .strip_prefix(&before_check)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "devices -l",
            "-d get-serialno",
            "-t 1 get-serialno",
            "-t 1 shell am get-current-user",
            "-t 1 shell getprop sys.config.app_install_disabled",
            "devices -l",
            "-d get-serialno",
            "-t 1 get-serialno",
            "-t 1 shell settings get global hidden_api_blacklist_exemptions",
            "devices -l",
        ]
    );
    let audit: Vec<_> = app
        .logs
        .iter()
        .filter(|row| row.contains("Permission check"))
        .collect();
    assert_eq!(audit.len(), 2);
    assert!(audit[0].contains("Permission check entered"));
    assert!(audit[1].contains("Permission check exited: ADB allowed"));
    app.perform(Action::ProgressInspect(PREPARATION));
    app.perform(Action::InstallApks);
    assert!(app.maintenance.install.is_none());
    assert!(!head.calls().contains(" install "), "{}", head.calls());
    app.perform(Action::ProgressInspect(INSTALL));
    app.perform(Action::InstallApks);
    wait_for_step(&mut app, APP_CHECK, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    assert_eq!(app.maintenance.steps().status(SUMMARY), Outcome::Success);
    assert_eq!(head.read("installed/com.example.sample.apk").trim(), "123");
    assert!(app.maintenance.package_report.as_ref().unwrap().all_match());
    let calls = head.calls();
    assert_eq!(
        calls
            .matches("-s EMULATOR install --streaming -r -g --user 0 --pkg com.example.sample ")
            .count(),
        1,
        "{calls}"
    );
    assert!(
        calls.contains("pm list packages --show-versioncode --user 0 com.example.sample"),
        "{calls}"
    );
    assert_eq!(
        calls.matches("shell pm list packages").count(),
        8,
        "{calls}"
    );
    assert!(
        !calls.contains("password")
            && !calls.contains(" push ")
            && !calls.contains("shell pm grant"),
        "{calls}"
    );
    Ok(())
}

#[test]
fn denied_unknown_and_wrong_user_stop_before_install() -> Result<()> {
    for (policy, user, reason, answer, exit) in [
        (
            "true",
            "0",
            InstallBlock::FirmwareDenied,
            Policy::Blocked,
            "firmware denied ADB",
        ),
        (
            "",
            "0",
            InstallBlock::PolicyUnknown,
            Policy::Unconfirmed,
            "access unconfirmed",
        ),
        (
            "false\r\ntrue",
            "0",
            InstallBlock::PolicyUnknown,
            Policy::Unconfirmed,
            "access unconfirmed",
        ),
        (
            "false in warning",
            "0",
            InstallBlock::PolicyUnknown,
            Policy::Unconfirmed,
            "access unconfirmed",
        ),
        (
            "false",
            "10",
            InstallBlock::UserUnavailable,
            Policy::UserUnavailable,
            "no authorized shell or user 0",
        ),
    ] {
        let head = adb::emulator::Head::fresh()?;
        head.write("state/policy", format!("{policy}\r\n").as_bytes())?;
        head.write("state/user", format!("{user}\r\n").as_bytes())?;
        let mut app = live_app(&head, INVENTORY)?;
        app.perform(Action::OpenProgress);
        wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
        let before_check = head.calls();
        app.perform(Action::ProgressNext);
        wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
        assert_eq!(app.maintenance.install_block, Some(reason));
        let mut expected = vec![
            "devices -l",
            "-d get-serialno",
            "-t 1 get-serialno",
            "-t 1 shell am get-current-user",
        ];
        if user == "0" {
            let reads = if reason == InstallBlock::PolicyUnknown {
                3
            } else {
                1
            };
            expected.extend(std::iter::repeat_n(
                "-t 1 shell getprop sys.config.app_install_disabled",
                reads,
            ));
            assert_eq!(logged(&app, "Policy flag unreadable"), reads - 1);
        }
        let calls = head.calls();
        assert_eq!(
            calls
                .strip_prefix(&before_check)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            expected
        );
        // The step reports what the head unit answered, and the two
        // operations wait for the confirmation only when it refused.
        assert_eq!(
            app.maintenance.steps().status(PREPARATION),
            Outcome::Failure
        );
        assert_eq!(app.maintenance.preparation.policy, answer);
        assert_eq!(
            app.maintenance.preparation.awaiting_confirmation(),
            reason == InstallBlock::FirmwareDenied
        );
        assert_eq!(
            app.logs
                .iter()
                .filter(|row| row.contains("Permission check entered"))
                .count(),
            1
        );
        assert_eq!(logged(&app, exit), 1);
        app.perform(Action::ProgressInspect(PREPARATION));
        app.perform(Action::CheckProgressAdb);
        assert_eq!(head.calls(), calls);
        assert!(app.maintenance.install.is_none());
        assert!(!app.maintenance.steps_mut().advance());
        assert!(!head.calls().contains(" install "), "{}", head.calls());
        assert!(!head.calls().contains("password"), "{}", head.calls());
        assert!(head.read("installed/com.example.sample.apk").is_empty());
    }
    Ok(())
}

#[test]
fn a_policy_read_error_retries_and_waits_for_install_confirmation() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/policy-error-once", b"1")?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);

    let deadline = Instant::now() + Duration::from_secs(30);
    while app
        .maintenance
        .install
        .as_ref()
        .and_then(|job| job.policy_attempt)
        != Some(2)
    {
        let event = app
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
        app.apply(event);
    }
    let Some(ui::DialogView::Progress(view)) = app.view().dialog else {
        bail!("The read-only retry should be visible in the progress dialog");
    };
    assert_eq!(view.policy_attempt, Some(2));
    wait_for_install_confirmation(&mut app)?;
    assert_eq!(app.maintenance.preparation.policy, Policy::Allowed);
    assert_eq!(logged(&app, "Policy flag unreadable"), 1);
    assert_eq!(
        head.calls()
            .matches("shell getprop sys.config.app_install_disabled")
            .count(),
        2
    );
    assert!(!head.calls().contains(" install "));
    Ok(())
}

#[test]
fn cancelling_the_policy_retry_stops_before_another_read() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/policy", b"\r\n")?;
    let cancelled = AtomicBool::new(false);
    let mut retries = Vec::new();
    let outcome = head.adb().check_install_permission(
        1,
        &cancelled,
        |attempt| {
            retries.push(attempt);
            cancelled.store(true, Ordering::Release);
        },
        &mut |_| {},
    )?;
    assert_eq!(outcome, InstallStageOutcome::Cancelled);
    assert_eq!(retries, [2]);
    let calls = head.calls();
    assert_eq!(
        calls
            .matches("shell getprop sys.config.app_install_disabled")
            .count(),
        1
    );
    assert!(!calls.contains(" install "));
    Ok(())
}

/// A denial is an answer whatever read produced it. A flag that only became
/// readable on the second try still owes the operator the two operations, and
/// the card still offers them — a retry is about the flag not coming back, not
/// about the answer being suspect.
#[test]
fn a_block_found_on_a_retried_read_still_offers_system_changes() -> Result<()> {
    let _graphics = GdiPlus::start()?;
    let head = adb::emulator::Head::fresh()?;
    head.write("state/policy-once", b"unreadable\r\n")?;
    head.write("state/policy", b"true\r\n")?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;

    for action in [Action::ProgressInspect(PREPARATION), Action::ProgressRetry] {
        app.perform(action);
        wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
        assert_eq!(
            app.maintenance.install_block,
            Some(InstallBlock::FirmwareDenied)
        );
        assert_eq!(app.maintenance.preparation.policy, Policy::Blocked);
        assert!(app.maintenance.preparation.awaiting_confirmation());
        app.mark_dirty();
        assert!(app.render_surface(ui::WIDTH, ui::HEIGHT, Some(1.)));
        // The one button of a card whose operations are owed: the confirmation
        // that writes both of them. The recheck it replaces is what an
        // unreadable flag is offered instead.
        assert!(app
            .hits
            .iter()
            .any(|hit| hit.action == Action::PrepareHeadUnit));
        let rows = crate::maintenance::STEPS[PREPARATION];
        let view = StepView {
            outcome: app.maintenance.steps().status(PREPARATION),
            preparation: app.maintenance.preparation,
            blocked: app.maintenance.install_block.is_some(),
            ..StepView::new(Outcome::Failure)
        };
        for index in 1..3 {
            let row = rows.row(&view, index);
            println!(
                "  п.{index}: {} ({:?})",
                row.status.get(Language::Russian),
                row.tone
            );
            assert_eq!(row.status.get(Language::Russian), "Ждёт подтверждения");
            assert_eq!(row.tone, Tone::Muted);
        }
    }
    // The flag was read again, and the confirmation is owed on the card that
    // names both operations rather than on one that hides them.
    assert!(
        head.calls()
            .matches("shell getprop sys.config.app_install_disabled")
            .count()
            >= 2,
        "{}",
        head.calls()
    );
    assert!(!head.calls().contains(" install "));
    Ok(())
}

#[test]
fn matching_versions_skip_preparation_even_on_blocked_firmware() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    head.write("installed/com.example.sample.apk", b"123\r\n")?;
    head.write("state/policy", b"true\r\n")?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::AlreadyPresent)?;
    let inventory = head.calls();
    app.perform(Action::ProgressNext);
    assert_eq!(app.maintenance.steps().current(), Some(SUMMARY));
    assert_eq!(
        app.maintenance.steps().status(PREPARATION),
        Outcome::Skipped
    );
    assert_eq!(app.maintenance.steps().status(INSTALL), Outcome::Skipped);
    assert_eq!(head.calls(), inventory);
    assert!(!inventory.contains(" getprop ") && !inventory.contains(" install "));
    assert!(!app.logs.iter().any(|row| row.contains("Permission check")));
    Ok(())
}

#[test]
fn preparation_rejects_a_same_serial_reattach_during_the_policy_read() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    head.write("state/transport-after-policy", b"2\r\n")?;
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    assert_eq!(app.maintenance.steps().retry_start(), Some(DISCOVERY));
    assert!(head.calls().contains("-t 2 get-serialno"));
    assert!(!head.calls().contains(" install "));
    assert_eq!(logged(&app, "Permission check exited: ADB allowed"), 0);
    assert_eq!(logged(&app, "Permission check exited: no answer"), 1);
    Ok(())
}

#[test]
fn cancelling_the_read_only_policy_check_ignores_a_late_allow() {
    let mut app = with_saved_vin();
    advance_live(&mut app, PREPARATION);
    let request = PackageRequest::new(1, PREPARATION);
    request.cancelled.store(true, Ordering::Release);
    app.maintenance.install = Some(request);
    app.finish_install_stage(1, PREPARATION, Ok(InstallStageOutcome::Complete));
    assert!(app.maintenance.install.is_none());
    assert_eq!(app.maintenance.steps().current(), Some(PREPARATION));
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Pending);
    assert_eq!(
        app.maintenance.steps().status(PREPARATION),
        Outcome::Pending
    );
    assert!(app
        .logs
        .iter()
        .any(|row| row.contains("Permission check exited: cancelled")));
    assert!(!app
        .logs
        .iter()
        .any(|row| row.contains("Recheck installed apps")));
}

#[test]
fn cancelling_preparation_still_expires_an_unverified_target() {
    let mut app = with_saved_vin();
    advance_live(&mut app, PREPARATION);
    let request = PackageRequest::new(1, PREPARATION);
    request.cancelled.store(true, Ordering::Release);
    app.maintenance.install = Some(request);
    app.finish_install_stage(
        1,
        PREPARATION,
        Err(HeadUnitError::Target("USB connection changed".into())),
    );
    assert!(app.maintenance.install.is_none());
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Failure);
    assert_eq!(app.maintenance.steps().retry_start(), Some(DISCOVERY));
}

#[test]
fn cancelling_preparation_through_the_ui_closes_one_audit_pair() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    assert!(app.maintenance.install.is_some());
    app.perform(Action::CancelProgressCheck);
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.maintenance.install.is_some() {
        let event = app
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
        app.apply(event);
    }
    let audit: Vec<_> = app
        .logs
        .iter()
        .filter(|row| row.contains("Permission check"))
        .collect();
    assert_eq!(audit.len(), 2);
    assert!(audit[0].contains("Permission check entered"));
    assert!(audit[1].contains("Permission check exited: cancelled"));
    assert_eq!(app.maintenance.steps().current(), Some(PREPARATION));
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Pending);
    assert!(!head.calls().contains(" install "));
    Ok(())
}

#[test]
fn a_new_transport_cannot_inherit_install_approval() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INSTALL)?;
    app.maintenance.install_transport = Some(1);
    app.maintenance.package_report = Some(PackageReport::compare(&app.apks, BTreeMap::new()));
    app.perform(Action::OpenProgress);
    head.write("state/transport", b"2\r\n")?;
    app.perform(Action::InstallApks);

    wait_for_step(&mut app, INSTALL, Outcome::Failure)?;
    assert_eq!(app.maintenance.steps().retry_start(), Some(DISCOVERY));
    assert!(!head.calls().contains(" install "), "{}", head.calls());
    Ok(())
}

#[test]
fn the_approved_identity_must_be_the_actual_usb_device() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    head.write("state/usb-serial", b"OTHER\r\n")?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Failure)?;
    assert_eq!(app.maintenance.steps().retry_start(), Some(DISCOVERY));
    let calls = head.calls();
    assert!(calls.contains("-d get-serialno"), "{calls}");
    assert!(
        !calls.contains(" shell ") && !calls.contains(" install "),
        "{calls}"
    );
    Ok(())
}

#[test]
fn the_numeric_transport_must_report_the_approved_usb_serial() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    head.write("state/transport-serial", b"OTHER\r\n")?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Failure)?;
    assert_eq!(app.maintenance.steps().retry_start(), Some(DISCOVERY));
    let calls = head.calls();
    assert!(calls.contains("-t 1 get-serialno"), "{calls}");
    assert!(
        !calls.contains(" shell ") && !calls.contains(" install "),
        "{calls}"
    );
    Ok(())
}

#[test]
fn a_hidden_owner_package_stops_the_entire_batch_before_streaming() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let first = selected_apk(&head)?;
    let path = head.write(
        "hidden.apk",
        &crate::apk::tests::sample_apk_for("com.example.hidden"),
    )?;
    let second = crate::apk::Apk::from_path(path);
    head.write("owner-known/com.example.hidden.apk", b"123\r\n")?;

    let error = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[install_file(&first), install_file(&second)],
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(error.to_string().contains("known to Android user 0"));
    let calls = head.calls();
    assert!(calls.contains("--user 0 -u com.example.hidden"), "{calls}");
    assert!(!calls.contains(" install "), "{calls}");
    Ok(())
}

#[test]
fn incompatible_or_unreadable_sdk_stops_the_entire_batch_before_streaming() -> Result<()> {
    for sdk in ["30", "30\r\n35"] {
        let head = adb::emulator::Head::fresh()?;
        let first = selected_apk(&head)?;
        let path = head.write(
            "requires-new-sdk.apk",
            &crate::apk::tests::sample_apk_with_min_sdk("com.example.second", 35),
        )?;
        let second = crate::apk::Apk::from_path(path);
        assert_eq!(second.metadata.as_ref().unwrap().min_sdk, Some(35));
        head.write("state/sdk", format!("{sdk}\r\n").as_bytes())?;
        let error = install_stage(
            &head.adb(),
            "EMULATOR",
            1,
            INSTALL,
            &[install_file(&first), install_file(&second)],
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap_err();
        let reason = error.to_string();
        assert!(
            reason.contains(if sdk == "30" {
                "requires Android SDK 35"
            } else {
                "Could not read"
            }),
            "{reason}"
        );
        let calls = head.calls();
        assert!(calls.contains("getprop ro.build.version.sdk"), "{calls}");
        assert!(!calls.contains(" install "), "{calls}");
    }
    Ok(())
}

#[test]
fn a_changed_apk_is_rejected_before_streaming() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let apk = selected_apk(&head)?;
    std::fs::write(&apk.path, b"changed after selection")?;
    let error = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[install_file(&apk)],
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("selected APK has changed"));
    assert!(!head.calls().contains(" install "), "{}", head.calls());
    Ok(())
}

#[test]
fn cancellation_during_preflight_prevents_the_install_command() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let apk = selected_apk(&head)?;
    let cancelled = AtomicBool::new(false);
    let result = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[install_file(&apk)],
        &cancelled,
        &mut |line| {
            if line == "< [exit 0] false" {
                cancelled.store(true, Ordering::Relaxed);
            }
        },
    )?;
    assert_eq!(result, InstallStageOutcome::Cancelled);
    let calls = head.calls();
    assert_eq!(
        calls
            .matches("--show-versioncode --user 0 com.example.sample")
            .count(),
        1,
        "{calls}"
    );
    assert!(!calls.contains(" install "), "{calls}");
    Ok(())
}

#[test]
fn cancellation_after_an_expanded_owner_read_stops_the_remaining_preflight() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let first = selected_apk(&head)?;
    let second = crate::apk::Apk::from_path(head.write(
        "second.apk",
        &crate::apk::tests::sample_apk_for("com.example.second"),
    )?);
    let cancelled = AtomicBool::new(false);
    let mut reading_first = false;
    let result = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[install_file(&first), install_file(&second)],
        &cancelled,
        &mut |line| {
            if reading_first && line.starts_with("< [exit ") {
                cancelled.store(true, Ordering::Release);
            }
            if line.starts_with("> adb ")
                && line.contains("--show-versioncode --user 0 -u com.example.sample")
            {
                reading_first = true;
            }
        },
    )?;
    assert_eq!(result, InstallStageOutcome::Cancelled);
    let calls = head.calls();
    assert!(calls.contains("--user 0 -u com.example.sample"), "{calls}");
    assert!(!calls.contains("--user 0 -u com.example.second"), "{calls}");
    assert!(!calls.contains(" install "), "{calls}");
    Ok(())
}

#[test]
fn cancellation_after_item_transport_proof_prevents_the_version_query() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let apk = selected_apk(&head)?;
    let cancelled = AtomicBool::new(false);
    let mut transport_checks = 0;
    let result = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[install_file(&apk)],
        &cancelled,
        &mut |line| {
            if line == "> adb -t 1 get-serialno" {
                transport_checks += 1;
            } else if transport_checks == 2 && line == "< [exit 0] EMULATOR" {
                cancelled.store(true, Ordering::Release);
            }
        },
    )?;
    assert_eq!(transport_checks, 2);
    assert_eq!(result, InstallStageOutcome::Cancelled);
    let calls = head.calls();
    assert!(
        !calls.contains("--show-versioncode --user 0 com.example.sample"),
        "{calls}"
    );
    assert!(!calls.contains(" install "), "{calls}");
    Ok(())
}

#[test]
fn two_versions_from_one_selection_keep_only_the_last_package() {
    let mut app = with_saved_vin();
    let mut last = example_apk("Last.apk", "com.example.sample");
    last.metadata.as_mut().unwrap().version_code = Some(2);
    app.apply(Event::ApkFiles(vec![
        example_apk("First.apk", "com.example.sample"),
        last,
    ]));
    assert_eq!(app.apks.len(), 1);
    assert_eq!(app.apks[0].name, "Last.apk");
    assert_eq!(app.apks[0].metadata.as_ref().unwrap().version_code, Some(2));
}

#[test]
fn a_partial_install_cancel_rechecks_inventory_before_retrying() {
    let mut app = with_saved_vin();
    advance_live(&mut app, INSTALL);
    app.dialog = Some(Dialog::Progress);
    app.maintenance.install = Some(PackageRequest::new(1, INSTALL));
    app.maintenance.package_report = Some(PackageReport::compare(&app.apks, BTreeMap::new()));
    app.perform(Action::DialogClose);
    assert!(app
        .maintenance
        .install
        .as_ref()
        .unwrap()
        .cancelled
        .load(Ordering::Relaxed));

    app.apply(Event::InstallStage {
        request: 1,
        step: INSTALL,
        result: Ok(InstallStageOutcome::Cancelled),
    });

    assert_eq!(app.maintenance.steps().current(), Some(INVENTORY));
    assert!(app.maintenance.package_report.is_none());
    assert!(app.maintenance.install.is_none());
    assert!(app.maintenance.package_request.is_none());
    assert!(app
        .logs
        .iter()
        .any(|line| line.contains("Stopped before completing")));
}

#[test]
fn a_rejected_install_does_not_restart_the_head_unit() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let apk = selected_apk(&head)?;
    head.write(
        "state/install-answer",
        b"Success\r\nFailure [INSTALL_FAILED_UPDATE_INCOMPATIBLE]\r\n",
    )?;
    let error = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[install_file(&apk)],
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE"));
    let calls = head.calls();
    assert_eq!(calls.matches(" install ").count(), 1, "{calls}");
    assert!(
        !calls.contains("restart") && !calls.contains("push"),
        "{calls}"
    );
    assert!(head.read("installed/com.example.sample.apk").is_empty());
    Ok(())
}

#[test]
fn a_system_package_stops_the_entire_batch_before_streaming() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let sample = selected_apk(&head)?;
    head.write("system/com.mazda.hidden.apk", b"31\r\n")?;
    assert!(head.read("installed/com.mazda.hidden.apk").is_empty());
    let system_path = head.write(
        "built-in.apk",
        &crate::apk::tests::sample_apk_for("com.mazda.hidden"),
    )?;
    let system = crate::apk::Apk::from_path(system_path);
    let work = [install_file(&sample), install_file(&system)];
    let error = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &work,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("system package"));
    let calls = head.calls();
    assert!(calls.contains("--user 0 -s -u -a"), "{calls}");
    assert!(!calls.contains(" install "), "{calls}");
    Ok(())
}

#[test]
fn the_batch_stops_for_a_hidden_exact_package_in_any_other_profile() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let first = selected_apk(&head)?;
    let path = head.write(
        "other-profile.apk",
        &crate::apk::tests::sample_apk_for("com.example.second"),
    )?;
    let second = crate::apk::Apk::from_path(path);
    head.track_apk(&second.path, "com.example.second", 123)?;
    let work = [install_file(&first), install_file(&second)];
    head.write("state/profiles", b"Users:\r\nUserInfo{0:Owner:c13} running\r\nUserInfo{10:Private name:1030}\r\nUserInfo{11:Other profile:1030}\r\n")?;
    head.write(
        "state/profile-10-com.example.sample",
        b"package:com.example.sample.extra\r\n",
    )?;
    head.write("state/profile-10-com.example.second", b"")?;
    head.write("state/profile-11-com.example.sample", b"")?;
    head.write(
        "state/profile-11-com.example.second",
        b"package:com.example.second\r\n",
    )?;
    let mut log = Vec::new();
    let error = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &work,
        &AtomicBool::new(false),
        &mut |line| log.push(line),
    )
    .unwrap_err();
    assert!(error
        .to_string()
        .contains("com.example.second is known in Android user 11"));
    assert!(!log.join("\n").contains("Private name"));
    let calls = head.calls();
    assert!(
        calls.contains("pm list packages -u --user 10 com.example.second"),
        "{calls}"
    );
    assert!(
        calls.contains("pm list packages -u --user 11 com.example.second"),
        "{calls}"
    );
    assert!(!calls.contains(" install "), "{calls}");

    head.write("state/profile-11-com.example.second", b"")?;
    assert_eq!(
        install_stage(
            &head.adb(),
            "EMULATOR",
            1,
            INSTALL,
            &work,
            &AtomicBool::new(false),
            &mut |_| {}
        )?,
        InstallStageOutcome::Complete
    );
    assert_eq!(
        head.calls()
            .matches(" install --streaming -r -g --user 0 ")
            .count(),
        2
    );
    Ok(())
}

#[test]
fn cancellation_during_profile_queries_prevents_the_rest_of_the_batch() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let first = selected_apk(&head)?;
    let path = head.write(
        "other-profile.apk",
        &crate::apk::tests::sample_apk_for("com.example.second"),
    )?;
    let second = crate::apk::Apk::from_path(path);
    let work = [install_file(&first), install_file(&second)];
    head.write(
        "state/profiles",
        b"Users:\r\nUserInfo{0:Owner:c13} running\r\nUserInfo{10:Other:1030}\r\n",
    )?;
    head.write("state/profile-10-com.example.sample", b"")?;
    let cancelled = AtomicBool::new(false);
    let mut queries = 0;
    let outcome = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &work,
        &cancelled,
        &mut |line| {
            if line.contains("Android profile query") {
                queries += 1;
                if queries == 2 {
                    cancelled.store(true, Ordering::Release);
                }
            }
        },
    )?;
    assert_eq!(outcome, InstallStageOutcome::Cancelled);
    assert_eq!(queries, 2);
    let calls = head.calls();
    assert!(
        calls.contains("pm list packages -u --user 10 com.example.sample"),
        "{calls}"
    );
    assert!(
        !calls.contains("pm list packages -u --user 10 com.example.second"),
        "{calls}"
    );
    assert!(!calls.contains(" install "), "{calls}");
    Ok(())
}

#[test]
fn the_approved_transport_is_checked_before_reading_the_install_inventory() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let apk = selected_apk(&head)?;
    head.write("state/transport", b"2\r\n")?;
    let error = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[install_file(&apk)],
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(error
        .to_string()
        .contains("approved USB connection changed"));
    let calls = head.calls();
    assert!(calls.contains("-d get-serialno"), "{calls}");
    assert!(
        !calls.contains(" shell ") && !calls.contains(" install "),
        "{calls}"
    );
    Ok(())
}

#[test]
fn explicit_update_skips_the_matching_package_and_uses_the_exact_version_record() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    let path = head.write(
        "moderate-sdk.apk",
        &crate::apk::tests::sample_apk_with_min_sdk("com.example.second", 30),
    )?;
    let apk = crate::apk::Apk::from_path(path);
    head.track_apk(&apk.path, "com.example.second", 123)?;
    app.apks.push(apk);
    head.write("installed/com.example.sample.apk", b"123\r\n")?;
    head.write("installed/com.example.second.apk", b"122\r\n")?;
    head.write("installed/com.example.second.extra.apk", b"999\r\n")?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_install_confirmation(&mut app)?;
    assert!(!head.calls().contains(" install "), "{}", head.calls());
    app.perform(Action::InstallApks);
    wait_for_step(&mut app, APP_CHECK, Outcome::Success)?;

    let calls = head.calls();
    assert_eq!(calls.matches(" install ").count(), 1, "{calls}");
    assert!(
        calls.contains("install --streaming -r -g --user 0 --pkg com.example.second "),
        "{calls}"
    );
    assert_eq!(head.read("installed/com.example.second.apk").trim(), "123");
    assert_eq!(
        head.read("installed/com.example.second.extra.apk").trim(),
        "999"
    );
    Ok(())
}

#[test]
fn an_already_matching_version_skips_checks_required_only_for_writes() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let apk = selected_apk(&head)?;
    let mut matched_during_preflight = false;
    let result = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[install_file(&apk)],
        &AtomicBool::new(false),
        &mut |line| {
            if !matched_during_preflight && line.contains("Android profile query") {
                matched_during_preflight = true;
                head.write("installed/com.example.sample.apk", b"123\r\n")
                    .unwrap();
                head.write("state/policy", b"true\r\n").unwrap();
            }
        },
    )?;
    assert!(matched_during_preflight);
    assert_eq!(result, InstallStageOutcome::Complete);
    let calls = head.calls();
    assert_eq!(
        calls
            .matches("--show-versioncode --user 0 com.example.sample")
            .count(),
        1,
        "{calls}"
    );
    assert_eq!(calls.matches("shell pm list users").count(), 1, "{calls}");
    assert!(!calls.contains(" getprop "), "{calls}");
    assert!(!calls.contains(" install "), "{calls}");
    Ok(())
}

#[test]
fn the_final_version_read_blocks_replacement_after_a_concurrent_update() -> Result<()> {
    for version in [123, 124] {
        let head = adb::emulator::Head::fresh()?;
        let apk = selected_apk(&head)?;
        head.write("installed/com.example.sample.apk", b"122\r\n")?;
        let mut changed_version = false;
        let result = install_stage(
            &head.adb(),
            "EMULATOR",
            1,
            INSTALL,
            &[install_file(&apk)],
            &AtomicBool::new(false),
            &mut |line| {
                if !changed_version && line == "< [exit 0] false" {
                    changed_version = true;
                    head.write(
                        "installed/com.example.sample.apk",
                        format!("{version}\r\n").as_bytes(),
                    )
                    .unwrap();
                }
            },
        );
        assert!(changed_version);
        if version == 123 {
            assert_eq!(result?, InstallStageOutcome::Complete);
        } else {
            assert!(result
                .unwrap_err()
                .to_string()
                .contains("newer version (124)"));
        }
        let calls = head.calls();
        assert_eq!(
            calls
                .matches("--show-versioncode --user 0 com.example.sample")
                .count(),
            2,
            "{calls}"
        );
        assert!(!calls.contains(" install "), "{calls}");
    }
    Ok(())
}

#[test]
fn adb_acknowledgement_alone_cannot_verify_the_selected_versions() -> Result<()> {
    for reconnect in [
        None,
        Some("state/transport-after-install"),
        Some("state/change-transport-on-verification"),
    ] {
        let head = adb::emulator::Head::fresh()?;
        let mut app = live_app(&head, INVENTORY)?;
        app.perform(Action::OpenProgress);
        wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
        app.perform(Action::ProgressNext);
        wait_for_install_confirmation(&mut app)?;
        if let Some(marker) = reconnect {
            head.write(marker, b"2\r\n")?;
        } else {
            head.write("state/install-answer", b"Success\r\n")?;
            head.write("state/install-zero-exit", b"")?;
        }
        app.perform(Action::InstallApks);
        wait_for_step(&mut app, APP_CHECK, Outcome::Failure)?;

        assert_eq!(app.maintenance.steps().status(INSTALL), Outcome::Success);
        assert_eq!(app.maintenance.steps().status(SUMMARY), Outcome::Pending);
        if reconnect.is_some() {
            assert_eq!(app.maintenance.steps().retry_start(), Some(DISCOVERY));
        }
        assert!(!app
            .maintenance
            .package_report
            .as_ref()
            .is_some_and(PackageReport::all_match));
        assert_eq!(head.calls().matches(" install ").count(), 1);
    }
    Ok(())
}

#[test]
fn a_timeout_after_success_stays_unconfirmed_until_a_new_inventory_and_consent() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    app.adb = Some(head.adb().with_install_timeout(Duration::from_millis(1200)));
    let path = head.write(
        "next.apk",
        &crate::apk::tests::sample_apk_for("com.example.second"),
    )?;
    let second = crate::apk::Apk::from_path(path);
    head.track_apk(&second.path, "com.example.second", 123)?;
    app.apks.push(second);
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_install_confirmation(&mut app)?;
    head.write("state/install-timeout", b"")?;
    app.perform(Action::InstallApks);
    wait_for_step(&mut app, INSTALL, Outcome::Failure)?;

    assert!(
        app.logs.join("\n").contains("timed out"),
        "{}",
        app.logs.join("\n")
    );
    assert!(
        app.logs
            .iter()
            .any(|line| line.trim_end().ends_with("Success)")),
        "Expected Success in captured partial ADB output: {}",
        app.logs.join("\n")
    );
    assert!(app.maintenance.package_report.is_none());
    assert_eq!(head.read("installed/com.example.sample.apk").trim(), "123");
    assert!(head.read("installed/com.example.second.apk").is_empty());
    assert_eq!(head.calls().matches(" install ").count(), 1);

    app.perform(Action::ProgressRetry);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    // The timed-out pass is over. The retry only proves the workflow re-reads
    // the inventory and asks consent again, so it must not depend on the
    // machine finishing a batch inside the first pass' 1200 ms budget.
    app.adb = Some(head.adb().with_install_timeout(Duration::from_secs(30)));
    app.perform(Action::ProgressNext);
    wait_for_install_confirmation(&mut app)?;
    assert_eq!(head.calls().matches(" install ").count(), 1);
    app.perform(Action::InstallApks);
    wait_for_step(&mut app, APP_CHECK, Outcome::Success)?;
    assert_eq!(head.calls().matches(" install ").count(), 2);
    assert_eq!(head.read("installed/com.example.second.apk").trim(), "123");
    Ok(())
}

#[test]
fn profiles_are_rechecked_before_streaming_and_partial_answers_stop_the_batch() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let apk = selected_apk(&head)?;
    let work = [install_file(&apk)];
    let mut query_count = 0;
    let error = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &work,
        &AtomicBool::new(false),
        &mut |line| {
            if line.contains("Android profile query") {
                query_count += 1;
                if query_count == 1 {
                    head.write(
                        "state/profiles",
                        b"Users:\r\nUserInfo{0:Owner:c13} running\r\nError: incomplete\r\n",
                    )
                    .unwrap();
                }
            }
        },
    )
    .unwrap_err();
    assert_eq!(query_count, 2);
    assert!(error.to_string().contains("Invalid Android profile record"));
    assert!(!head.calls().contains(" install "), "{}", head.calls());
    Ok(())
}

#[test]
fn denied_policy_after_consent_stops_before_streaming() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_install_confirmation(&mut app)?;
    head.write("state/policy", b"true\r\n")?;
    app.perform(Action::InstallApks);
    wait_for_step(&mut app, INSTALL, Outcome::Failure)?;
    assert_eq!(
        app.maintenance.install_block,
        Some(crate::model::InstallBlock::FirmwareDenied)
    );
    assert!(!head.calls().contains(" install "), "{}", head.calls());
    assert_eq!(app.maintenance.steps().retry_start(), Some(INVENTORY));
    Ok(())
}

#[test]
fn a_late_policy_or_active_user_change_stops_before_dispatch() -> Result<()> {
    for (fixture, reply, expected) in [
        (
            "state/policy",
            b"true\r\n".as_slice(),
            InstallBlock::FirmwareDenied,
        ),
        (
            "state/user",
            b"10\r\n".as_slice(),
            InstallBlock::UserUnavailable,
        ),
    ] {
        let head = adb::emulator::Head::fresh()?;
        let apk = selected_apk(&head)?;
        let mut transport_checks = 0;
        let error = install_stage(
            &head.adb(),
            "EMULATOR",
            1,
            INSTALL,
            &[install_file(&apk)],
            &AtomicBool::new(false),
            &mut |line| {
                if line == "> adb -t 1 get-serialno" {
                    transport_checks += 1;
                } else if transport_checks == 3 && line == "< [exit 0] EMULATOR" {
                    head.write(fixture, reply).unwrap();
                }
            },
        )
        .unwrap_err();
        assert_eq!(transport_checks, 3);
        assert_eq!(error.downcast_ref::<InstallBlock>(), Some(&expected));
        let calls = head.calls();
        assert_eq!(
            calls.matches("shell am get-current-user").count(),
            2,
            "{calls}"
        );
        assert!(!calls.contains(" install "), "{calls}");
    }
    Ok(())
}

#[test]
fn a_same_serial_reattach_during_the_last_policy_read_stops_before_dispatch() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let apk = selected_apk(&head)?;
    let mut policy_checks = 0;
    let error = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[install_file(&apk)],
        &AtomicBool::new(false),
        &mut |line| {
            if line == "< [exit 0] false" {
                policy_checks += 1;
                if policy_checks == 2 {
                    head.write("state/transport", b"2\r\n").unwrap();
                }
            }
        },
    )
    .unwrap_err();
    assert_eq!(policy_checks, 2);
    assert!(error
        .to_string()
        .contains("ADB transport no longer has the approved Mazda serial"));
    assert!(!head.calls().contains(" install "));
    Ok(())
}

#[test]
fn retry_after_a_lost_install_answer_requires_fresh_inventory_and_consent() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    let second_path = head.write(
        "second.apk",
        &crate::apk::tests::sample_apk_for("com.example.second"),
    )?;
    let second = crate::apk::Apk::from_path(second_path);
    head.track_apk(&second.path, "com.example.second", 123)?;
    app.apks.push(second);

    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_install_confirmation(&mut app)?;
    head.write("state/install-lose-ack", b"")?;
    app.perform(Action::InstallApks);
    assert!(app.maintenance.package_report.is_none());
    wait_for_step(&mut app, INSTALL, Outcome::Failure)?;

    assert!(app.maintenance.package_report.is_none());
    assert_eq!(head.read("installed/com.example.sample.apk").trim(), "123");
    assert!(head.read("installed/com.example.second.apk").is_empty());
    assert_eq!(head.calls().matches(" install ").count(), 1);
    app.perform(Action::ProgressRetry);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    let report = app.maintenance.package_report.as_ref().unwrap();
    assert_eq!((report.matched, report.missing), (1, 1));
    app.perform(Action::ProgressNext);
    wait_for_install_confirmation(&mut app)?;
    app.perform(Action::CheckProgressAdb);
    assert!(app.maintenance.install.is_none());
    assert_eq!(head.calls().matches(" install ").count(), 1);

    app.perform(Action::InstallApks);
    wait_for_step(&mut app, APP_CHECK, Outcome::Success)?;
    assert_eq!(head.read("installed/com.example.second.apk").trim(), "123");
    assert_eq!(head.calls().matches(" install ").count(), 2);
    assert!(app.maintenance.package_report.as_ref().unwrap().all_match());
    Ok(())
}

#[test]
fn a_different_usb_serial_at_the_last_check_stops_dispatch() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let apk = selected_apk(&head)?;
    let error = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[install_file(&apk)],
        &AtomicBool::new(false),
        &mut |line| {
            if line == "< [exit 0] false" {
                head.write("state/usb-serial", b"OTHER\r\n").unwrap();
            }
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("only USB device"));
    let calls = head.calls();
    assert_eq!(calls.matches("-d get-serialno").count(), 3, "{calls}");
    assert!(!calls.contains(" install "), "{calls}");
    Ok(())
}

#[test]
fn cancel_at_dispatch_does_not_start_the_adb_install_process() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let apk = selected_apk(&head)?;
    let cancelled = AtomicBool::new(false);
    let outcome = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[install_file(&apk)],
        &cancelled,
        &mut |line| {
            if line.starts_with("> adb -s EMULATOR install ") {
                cancelled.store(true, Ordering::Release);
            }
        },
    )?;
    assert_eq!(outcome, InstallStageOutcome::Cancelled);
    assert!(!head.calls().contains(" install "), "{}", head.calls());
    Ok(())
}

#[test]
fn cancellation_after_the_first_ack_keeps_that_install_and_stops_the_next_apk() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let first = selected_apk(&head)?;
    let second_path = head.write(
        "next.apk",
        &crate::apk::tests::sample_apk_for("com.example.second"),
    )?;
    let second = crate::apk::Apk::from_path(second_path);
    head.track_apk(&second.path, "com.example.second", 123)?;
    let cancelled = AtomicBool::new(false);
    let outcome = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[install_file(&first), install_file(&second)],
        &cancelled,
        &mut |line| {
            if line.contains("Performing Streamed Install") && line.contains("Success") {
                cancelled.store(true, Ordering::Release);
            }
        },
    )?;
    assert_eq!(outcome, InstallStageOutcome::Cancelled);
    assert_eq!(head.read("installed/com.example.sample.apk").trim(), "123");
    assert!(head.read("installed/com.example.second.apk").is_empty());
    assert_eq!(head.calls().matches(" install ").count(), 1);
    Ok(())
}

#[test]
fn a_mid_batch_firmware_refusal_requires_new_inventory_and_consent() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    let second_path = head.write(
        "next.apk",
        &crate::apk::tests::sample_apk_for("com.example.second"),
    )?;
    let second = crate::apk::Apk::from_path(second_path);
    head.track_apk(&second.path, "com.example.second", 123)?;
    app.apks.push(second);
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_install_confirmation(&mut app)?;
    head.write("state/policy-after-install", b"true\r\n")?;
    app.perform(Action::InstallApks);
    wait_for_step(&mut app, INSTALL, Outcome::Failure)?;

    assert_eq!(
        app.maintenance.install_block,
        Some(crate::model::InstallBlock::FirmwareDenied)
    );
    assert!(app.maintenance.package_report.is_none());
    assert_eq!(head.read("installed/com.example.sample.apk").trim(), "123");
    assert!(head.read("installed/com.example.second.apk").is_empty());
    assert_eq!(head.calls().matches(" install ").count(), 1);
    head.write("state/policy", b"false\r\n")?;

    app.perform(Action::ProgressRetry);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    let report = app.maintenance.package_report.as_ref().unwrap();
    assert_eq!((report.matched, report.missing), (1, 1));
    app.perform(Action::ProgressNext);
    wait_for_install_confirmation(&mut app)?;
    assert_eq!(head.calls().matches(" install ").count(), 1);
    app.perform(Action::InstallApks);
    wait_for_step(&mut app, APP_CHECK, Outcome::Success)?;
    assert_eq!(head.read("installed/com.example.second.apk").trim(), "123");
    assert_eq!(head.calls().matches(" install ").count(), 2);
    Ok(())
}

#[test]
fn the_install_command_carries_the_expected_package_name() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let apk = selected_apk(&head)?;
    let result = head.adb().install_apk(
        "EMULATOR",
        "com.example.other",
        &apk.path,
        apk.size,
        &AtomicBool::new(false),
        &mut |_| {},
    );
    assert!(result.is_err());
    let calls = head.calls();
    assert!(calls.contains("--pkg com.example.other"), "{calls}");
    assert!(head.read("installed/com.example.sample.apk").is_empty());
    assert!(head.read("installed/com.example.other.apk").is_empty());
    Ok(())
}

#[test]
fn inconsistent_success_answers_do_not_confirm_installation() -> Result<()> {
    for (stdout, stderr, zero_exit) in [
        (
            "Success\r\nFailure [INSTALL_FAILED_INTERNAL_ERROR]\r\n",
            "",
            true,
        ),
        ("Success\r\nSuccess\r\n", "", true),
        ("Success\r\n", "error: connection reset\r\n", true),
        ("Success\r\n", "", false),
    ] {
        let head = adb::emulator::Head::fresh()?;
        let apk = selected_apk(&head)?;
        head.write("state/install-answer", stdout.as_bytes())?;
        if !stderr.is_empty() {
            head.write("state/install-stderr", stderr.as_bytes())?;
        }
        if zero_exit {
            head.write("state/install-zero-exit", b"")?;
        }
        let response = head.adb().install_apk(
            "EMULATOR",
            "com.example.sample",
            &apk.path,
            apk.size,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(response.is_err(), "{stdout:?}, {stderr:?}, {zero_exit}");
        assert_eq!(
            head.calls().matches(" install ").count(),
            1,
            "{}",
            head.calls()
        );
    }
    Ok(())
}

#[test]
fn an_empty_install_queue_is_not_reported_as_success() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let error = install_stage(
        &head.adb(),
        "EMULATOR",
        1,
        INSTALL,
        &[],
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(error.to_string().contains("No verified APKs"));
    assert!(head.calls().is_empty());
    Ok(())
}

#[test]
fn a_completed_installation_moves_the_workflow_to_the_version_check() {
    let mut app = with_saved_vin();
    advance_live(&mut app, INSTALL);
    app.maintenance.install = Some(PackageRequest::new(1, INSTALL));
    app.apply(Event::InstallStage {
        request: 1,
        step: INSTALL,
        result: Ok(InstallStageOutcome::Complete),
    });
    assert_eq!(app.maintenance.steps().status(INSTALL), Outcome::Success);
    assert_eq!(app.maintenance.steps().current(), Some(APP_CHECK));
}

#[test]
fn retry_can_adopt_a_new_head_unit_only_after_discovery() {
    let mut app = with_saved_vin();
    advance_live(&mut app, INVENTORY);
    app.dialog = Some(Dialog::Progress);
    app.maintenance.target_serial = Some("previous-head-unit".to_owned());
    app.maintenance.package_report = Some(PackageReport::compare(&app.apks, BTreeMap::new()));
    app.maintenance.package_request = Some(PackageRequest::new(1, INVENTORY));
    app.apply(Event::PackageVersions {
        request: 1,
        result: Err(HeadUnitError::Target("Head unit was unplugged".to_owned())),
    });

    app.perform(Action::ProgressRetry);

    assert_eq!(app.maintenance.steps().current(), Some(DISCOVERY));
    assert!(app.maintenance.target_serial.is_none());
    assert!(app.maintenance.package_report.is_none());

    begin_check(&mut app);
    app.apply(Event::DeviceScan(Ok(Device::Ready(
        "replacement".to_owned(),
    )
    .into())));
    assert_eq!(
        app.maintenance.target_serial.as_deref(),
        Some("replacement")
    );
    assert_eq!(app.maintenance.steps().current(), Some(ADB_READY));
    assert_eq!(app.maintenance.steps().status(INVENTORY), Outcome::Pending);
}

#[test]
fn cancelling_the_last_apk_preserves_its_confirmed_result() {
    let mut app = with_saved_vin();
    advance_live(&mut app, INSTALL);
    app.dialog = Some(Dialog::Progress);
    app.window = std::ptr::dangling_mut::<std::ffi::c_void>();
    app.maintenance.install = Some(PackageRequest::new(1, INSTALL));
    app.perform(Action::CancelProgressCheck);
    app.apply(Event::InstallStage {
        request: 1,
        step: INSTALL,
        result: Ok(InstallStageOutcome::Complete),
    });
    assert_eq!(app.maintenance.steps().status(INSTALL), Outcome::Success);
    assert_eq!(app.maintenance.steps().current(), Some(APP_CHECK));
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Pending);
    assert!(app.maintenance.package_request.is_none());
}

#[test]
fn a_rejected_install_stops_the_workflow_without_claiming_success() {
    let mut app = with_saved_vin();
    advance_live(&mut app, INSTALL);
    app.maintenance.install = Some(PackageRequest::new(1, INSTALL));
    app.apply(Event::InstallStage {
        request: 1,
        step: INSTALL,
        result: Err(HeadUnitError::Operation(
            "com.example.sample 7 is not installed".to_owned(),
        )),
    });
    assert_eq!(app.maintenance.steps().status(INSTALL), Outcome::Failure);
    assert_eq!(app.maintenance.steps().current(), Some(INSTALL));
    assert!(app
        .logs
        .iter()
        .any(|line| line.contains("Install stage failed")));
    assert!(!app
        .logs
        .iter()
        .any(|line| line.contains("Install stage finished")));
}

#[test]
fn the_demo_marks_the_step_the_operator_answered() {
    let mut app = with_saved_vin();
    app.maintenance.mode = Mode::demo();
    assert_eq!(app.maintenance.steps().current(), Some(VIN));
    assert_eq!(app.maintenance.mode.choose(Outcome::Success), Some(VIN));
    assert_eq!(app.maintenance.steps().status(VIN), Outcome::Success);
    // Answering the same step twice is not a second result.
    assert_eq!(app.maintenance.mode.choose(Outcome::Failure), None);
}

#[test]
fn a_package_answer_from_the_head_unit_moves_no_step_of_the_demo() {
    let mut app = with_saved_vin();
    app.maintenance.mode = Mode::demo();
    app.maintenance.package_request = Some(PackageRequest::new(1, VIN));
    app.apply(Event::PackageVersions {
        request: 1,
        result: Ok((1, BTreeMap::new())),
    });
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Pending);
    assert!(app.maintenance.package_request.is_none());
    assert!(app.maintenance.package_report.is_none());
}

#[test]
fn an_install_stage_that_finishes_during_the_demo_completes_no_step() {
    let mut app = with_saved_vin();
    app.maintenance.mode = Mode::demo();
    app.maintenance.install = Some(PackageRequest::new(1, VIN));
    app.apply(Event::InstallStage {
        request: 1,
        step: VIN,
        result: Ok(InstallStageOutcome::Complete),
    });
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Pending);
    assert!(app.maintenance.install.is_none());
    assert!(app
        .logs
        .iter()
        .all(|line| !line.contains("Install stage finished")));
}

#[test]
fn the_offered_codes_follow_the_vin_the_prefix_and_the_length() {
    let mut app = with_saved_vin();
    app.settings.vin = "1962".to_owned();
    app.load_vin();
    let day = time::Date::from_calendar_date(2026, time::Month::November, 30).unwrap();
    app.refresh_pins(day);
    assert_eq!(app.pins.items[1].1, "928c4850");
    app.settings.prefix = "C385".to_owned();
    app.settings.code_length = CodeLength::Twelve;
    app.refresh_pins(day);
    assert_eq!(app.pins.items[1].1, "5f2dbec02e42");
}

#[test]
fn clicking_an_offered_code_copies_that_one_code() {
    let mut app = with_saved_vin();
    let copied = std::cell::RefCell::new(Vec::new());
    for index in 0..3 {
        app.copy_pin(index, |_, text| {
            copied.borrow_mut().push(text.to_owned());
            ClipboardWrite::Copied
        });
    }
    assert_eq!(copied.borrow()[1], app.pins.items[1].1);
    assert_eq!(app.copied_pin, Some(2));
}

#[test]
fn a_code_that_never_reached_the_clipboard_stays_unlit() {
    let mut app = with_saved_vin();
    app.copy_pin(1, |_, _| ClipboardWrite::Busy);
    assert_eq!(app.copied_pin, None);
}

#[test]
fn an_answer_for_a_step_that_moved_on_frees_the_next_stage() {
    let mut app = with_saved_vin();
    advance_live(&mut app, INSTALL);
    app.maintenance.install = Some(PackageRequest::new(1, INSTALL));
    // The version check was started again while the head unit was still
    // installing, so the answer belongs to no step the run is waiting on.
    app.maintenance.steps_mut().recheck_install_inventory();

    app.apply(Event::InstallStage {
        request: 1,
        step: INSTALL,
        result: Ok(InstallStageOutcome::Complete),
    });

    // The stage is over as far as the window is concerned: a later one has to
    // be able to start, and a stale answer may not mark a step of its own.
    assert!(app.maintenance.install.is_none());
    assert_eq!(app.maintenance.steps().current(), Some(INVENTORY));
    assert_eq!(app.maintenance.steps().status(INSTALL), Outcome::Pending);
}

#[test]
fn reopening_the_dialog_does_not_resume_a_stopped_installation() {
    let mut app = with_saved_vin();
    app.window = std::ptr::dangling_mut::<std::ffi::c_void>();
    // The operator closed the dialog while the installer was being deployed;
    // the deployment finished and the transfer is next.
    advance_live(&mut app, INSTALL);

    app.perform(Action::OpenProgress);
    app.perform(Action::ProgressInspect(INSTALL));

    // Looking at the steps installs nothing.
    assert!(app.maintenance.install.is_none());
    assert_eq!(app.maintenance.steps().status(INSTALL), Outcome::Pending);
    assert!(!app.logs.iter().any(|line| line.contains("Install stage")));

    // The stage's own button still runs it; without a head unit it fails.
    app.perform(Action::InstallApks);
    assert_eq!(app.maintenance.steps().status(INSTALL), Outcome::Failure);
}

#[test]
fn an_update_is_not_started_while_the_head_unit_is_busy() {
    let mut app = with_saved_vin();
    app.update = UpdateDisplay::Available("v9.9.9".to_owned());
    app.maintenance.install = Some(PackageRequest::new(1, INSTALL));

    app.perform(Action::UpdateInstall);

    assert!(matches!(app.update, UpdateDisplay::Available(_)));
    // The log wraps a long line into rows that each repeat its marker, so
    // only the start of the message is compared.
    assert!(
        app.logs
            .iter()
            .any(|line| line.contains("Wait for the head unit to finish")),
        "{:?}",
        app.logs
    );
}

/// An APK older than what the head unit has would be transferred only to be
/// refused by Android; the version check says so and stops there.
#[test]
fn an_older_apk_than_the_installed_one_stops_the_version_check() {
    let mut app = with_saved_vin();
    advance_live(&mut app, INVENTORY);
    app.dialog = Some(Dialog::Progress);
    app.apks
        .push(example_apk("Sample.apk", "com.example.sample"));
    let file_version = app.apks[0].metadata.as_ref().unwrap().version_code.unwrap();
    app.maintenance.package_request = Some(PackageRequest::new(1, INVENTORY));

    app.apply(Event::PackageVersions {
        request: 1,
        result: Ok((
            1,
            BTreeMap::from([("com.example.sample".to_owned(), file_version + 1)]),
        )),
    });

    assert_eq!(app.maintenance.steps().current(), Some(INVENTORY));
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Failure);
    assert_eq!(app.maintenance.package_report.as_ref().unwrap().newer, 1);
    assert!(
        app.logs
            .iter()
            .any(|line| line.contains("newer than") || line.contains("Android does not")),
        "{:?}",
        app.logs
    );
}

/// A worker that panics still answers: the window's busy state is cleared
/// only by that answer, and a stage nobody answers for would keep the window
/// from closing for good.
#[test]
fn a_worker_that_panics_still_ends_the_operation_it_was_running() -> Result<()> {
    let app = with_saved_vin();
    app.sender.spawn(
        |_| panic!("the head unit answered something nobody expected"),
        |error| Event::InstallStage {
            request: 7,
            step: INSTALL,
            result: Err(HeadUnitError::Operation(error)),
        },
    );
    let mut events = Vec::new();
    while events.len() < 2 {
        events.push(app.events.recv_timeout(Duration::from_secs(5))?);
    }
    assert!(
        matches!(&events[0], Event::Log(line) if line.contains("Internal error: the head unit answered")),
        "the log has to say what happened"
    );
    assert!(matches!(
        &events[1],
        Event::InstallStage { request: 7, step: INSTALL, result: Err(error) }
            if error.to_string().contains("answered something nobody expected")
    ));
    Ok(())
}

/// A cancelled package check keeps its place until its worker answers, so
/// nothing else can start talking to the head unit while it still is.
#[test]
fn a_cancelled_package_check_holds_the_head_unit_until_it_answers() {
    let mut app = with_saved_vin();
    advance_live(&mut app, INVENTORY);
    app.dialog = Some(Dialog::Progress);
    app.maintenance.package_request = Some(PackageRequest::new(1, INVENTORY));

    app.perform(Action::CancelProgressCheck);

    assert!(app.maintenance.package_request.is_some());
    assert!(app.head_unit_busy());
    app.apply(Event::PackageVersions {
        request: 1,
        result: Err(HeadUnitError::Operation(
            "The package check was cancelled".to_owned(),
        )),
    });
    assert!(app.maintenance.package_request.is_none());
    // The cancellation is not a failed check.
    assert_eq!(app.maintenance.steps().outcome(), Outcome::Pending);
}

/// The list on the installed apps page belongs to the head unit it was read
/// from: another one plugged in drops it, and nothing can be removed from a
/// list that is gone.
#[test]
fn a_different_head_unit_drops_the_list_and_refuses_removal() {
    let mut app = with_saved_vin();
    app.page = Page::Installed;
    app.adb = Some(Adb::new(PathBuf::from("adb-that-is-never-started.exe")));
    app.device = Device::Ready("first".to_owned());
    app.removal.inventory = Some(removal::Inventory {
        target: removal::Target {
            serial: "first".to_owned(),
            user: 0,
        },
        packages: vec![removal::Package {
            name: "com.example.sample".to_owned(),
            version: 1,
            base: "/data/app/example/base.apk".to_owned(),
        }],
    });
    app.removal.selected.insert(0);

    app.apply(Event::DeviceScan(Ok(
        Device::Ready("second".to_owned()).into()
    )));
    app.perform(Action::InstalledRemove);

    assert!(app
        .removal
        .inventory
        .as_ref()
        .is_none_or(|data| data.target.serial == "second"));
    assert!(app.removal.selected.is_empty());
    assert!(!matches!(
        app.removal.phase,
        Phase::Confirming | Phase::Running { .. }
    ));
}

fn app_with_unstarted_adb() -> App {
    let mut app = with_saved_vin();
    app.window = std::ptr::dangling_mut::<std::ffi::c_void>();
    app.adb = Some(Adb::new(PathBuf::from("adb-that-is-never-started.exe")));
    app.device = Device::Ready("head-unit".to_owned());
    app.maintenance.target_serial = Some("head-unit".to_owned());
    app
}

/// A check asked for while a cancelled one is still letting go of the head
/// unit is not lost: it starts as soon as the cancelled one has answered.
#[test]
fn a_check_asked_for_while_a_cancelled_one_stops_starts_after_it() {
    let mut app = app_with_unstarted_adb();
    advance_live(&mut app, INVENTORY);
    app.dialog = Some(Dialog::Progress);
    app.next_package_request = 1;
    app.maintenance.package_request = Some(PackageRequest::new(1, INVENTORY));
    app.perform(Action::CancelProgressCheck);

    app.perform(Action::CheckProgressAdb);
    assert_eq!(app.maintenance.package_request.as_ref().unwrap().id, 1);

    app.apply(Event::PackageVersions {
        request: 1,
        result: Err(HeadUnitError::Operation(
            "The package check was cancelled".to_owned(),
        )),
    });
    let restarted = app.maintenance.package_request.as_ref().unwrap();
    assert_eq!(restarted.id, 2);
    assert!(!restarted.cancelled.load(Ordering::Relaxed));
}

/// Opening Settings and reading the installed apps both enter the shell
/// password after a reboot, so neither runs beside another head unit job.
#[test]
fn head_unit_jobs_wait_for_one_another() {
    let mut app = app_with_unstarted_adb();
    app.maintenance.install = Some(PackageRequest::new(1, INSTALL));
    app.perform(Action::DeviceSettings);
    assert!(!app.opening_settings);

    let mut app = app_with_unstarted_adb();
    advance_live(&mut app, INVENTORY);
    app.maintenance.package_request = Some(PackageRequest::new(1, INVENTORY));
    app.perform(Action::OpenInstalled);
    assert!(matches!(app.removal.phase, Phase::Idle));
    // Once the check has answered, the list is read.
    app.apply(Event::PackageVersions {
        request: 1,
        result: Err(HeadUnitError::Operation("unavailable".to_owned())),
    });
    assert!(matches!(app.removal.phase, Phase::Loading));
}

#[test]
fn closing_during_a_removal_closes_once_the_batch_has_reported() {
    let mut app = with_saved_vin();
    app.window = std::ptr::dangling_mut::<std::ffi::c_void>();
    app.maintenance.adb = Some(AdbCheck::Checking {
        step: USB_DEVICE,
        deadline: Instant::now() + ADB_WAIT,
        last: None,
    });
    let cancel = Arc::new(AtomicBool::new(false));
    app.removal.phase = Phase::Running {
        cancel,
        stage: removal::Stage::Removing,
        done: 0,
        total: 1,
    };

    app.perform(Action::Close);

    // The click asked the batch to stop and waited; it did not close.
    assert!(app.removal.phase.cancelling());
    assert!(matches!(
        app.maintenance.adb,
        Some(AdbCheck::Checking { .. })
    ));

    app.apply(Event::RemovalDone(removal::Batch {
        removed: 0,
        total: 1,
        cancelled: true,
        backup: None,
        error: None,
        inventory: None,
    }));

    // Nothing is running any more, so the window the operator closed goes too.
    assert!(matches!(app.maintenance.adb, Some(AdbCheck::Cancelled)));
}

/// The preparation reads the policy and the active user and writes nothing:
/// the two operations of the legacy script stay untouched, and the install
/// waits for its own confirmation.
#[test]
fn the_preparation_reads_the_policy_and_changes_no_head_unit_setting() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    let before = head.calls();
    app.perform(Action::ProgressNext);
    assert_eq!(app.maintenance.steps().current(), Some(PREPARATION));
    wait_for_install_confirmation(&mut app)?;
    let preparation = head
        .calls()
        .strip_prefix(&before)
        .unwrap_or(&head.calls())
        .to_owned();
    println!("--- preparation, policy off ---\n{preparation}");
    for write in [
        "setprop",
        "settings put",
        "settings delete",
        " push ",
        "shell rm ",
        "shell pm uninstall",
        "shell am start",
        " install ",
    ] {
        assert!(!preparation.contains(write), "{write:?} in:\n{preparation}");
    }
    assert_eq!(preparation.matches("shell am get-current-user").count(), 1);
    assert_eq!(
        preparation
            .matches("shell getprop sys.config.app_install_disabled")
            .count(),
        1
    );
    // The read-only check also looks for a payload left by an earlier pass.
    assert_eq!(
        preparation
            .matches("shell settings get global hidden_api_blacklist_exemptions")
            .count(),
        1
    );
    // The permission was allowed, so the two operations are recorded as
    // skipped rather than left waiting for a click they will never get.
    assert_eq!(
        app.maintenance.preparation.operations,
        crate::maintenance::preparation::Operations::skipped()
    );
    assert!(!app.maintenance.preparation.awaiting_confirmation());
    // The framework restart is a command of the pass now, but its USB drop is
    // still walked back by the recovery step before the installation starts.
    assert_eq!(app.maintenance.steps().status(RECONNECT), Outcome::Success);

    let before_install = head.calls();
    app.perform(Action::ProgressInspect(INSTALL));
    app.perform(Action::InstallApks);
    wait_for_step(&mut app, APP_CHECK, Outcome::Success)?;
    let install = head
        .calls()
        .strip_prefix(&before_install)
        .unwrap_or(&head.calls())
        .to_owned();
    println!("--- install stage, one APK ---\n{install}");
    Ok(())
}

/// The permission is read again before **every** dispatch, and immediately
/// before it: a count over the whole batch would let two reads before the
/// first APK stand in for a missing one before the second.
#[test]
fn every_apk_rechecks_the_permission_before_its_dispatch() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    let path = head.write(
        "second.apk",
        &crate::apk::tests::sample_apk_for("com.example.second"),
    )?;
    let second = Apk::from_path(path);
    let metadata = second.metadata.as_ref().unwrap();
    head.track_apk(
        &second.path,
        &metadata.package,
        metadata.version_code.unwrap(),
    )?;
    app.apks.push(second);
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    let before = head.calls();
    app.perform(Action::ProgressNext);
    wait_for_install_confirmation(&mut app)?;
    let preparation = head
        .calls()
        .strip_prefix(&before)
        .unwrap_or(&head.calls())
        .to_owned();
    assert!(!preparation.contains(" install "), "{preparation}");
    let before_install = head.calls();
    app.perform(Action::ProgressInspect(INSTALL));
    app.perform(Action::InstallApks);
    wait_for_step(&mut app, APP_CHECK, Outcome::Success)?;
    let install = head
        .calls()
        .strip_prefix(&before_install)
        .unwrap_or(&head.calls())
        .to_owned();
    println!("{install}");
    // Each dispatch is preceded, since the one before it, by both reads of
    // the permission — and by nothing but reads and proofs.
    let dispatches = install
        .split("-s EMULATOR install --streaming")
        .collect::<Vec<_>>();
    assert_eq!(dispatches.len(), 3, "two APKs, two dispatches: {install}");
    for (index, before_dispatch) in dispatches[..2].iter().enumerate() {
        let policy = before_dispatch
            .rfind("shell getprop sys.config.app_install_disabled")
            .unwrap_or_else(|| panic!("APK {} had no policy read", index + 1));
        let user = before_dispatch
            .rfind("shell am get-current-user")
            .unwrap_or_else(|| panic!("APK {} had no user read", index + 1));
        assert!(
            policy > user,
            "APK {} read the policy before the user: {before_dispatch}",
            index + 1
        );
        // Nothing that writes stands between the last read and the dispatch.
        let tail = &before_dispatch[policy..];
        for write in ["push", "settings ", "setprop", "shell rm ", "shell pm "] {
            assert!(
                !tail.contains(write),
                "APK {} wrote {write}: {tail}",
                index + 1
            );
        }
    }
    Ok(())
}

/// A blocked preparation stops the run: no click reaches the install step,
/// no background request is left standing, and the way forward is a recheck
/// that reads the policy again.
#[test]
fn a_blocked_preparation_offers_no_way_to_the_install() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/policy", b"true\r\n")?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    let before = head.calls();
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    let preparation = head
        .calls()
        .strip_prefix(&before)
        .unwrap_or(&head.calls())
        .to_owned();
    println!("--- preparation, policy on ---\n{preparation}");
    assert_eq!(
        app.maintenance.install_block,
        Some(InstallBlock::FirmwareDenied)
    );
    assert_eq!(app.maintenance.steps().retry_start(), Some(PREPARATION));
    for action in [Action::ProgressNext, Action::InstallApks] {
        app.perform(action);
        assert_eq!(
            app.maintenance.steps().current(),
            Some(PREPARATION),
            "{action:?} moved the run"
        );
        // A rejected click leaves no worker holding the head unit.
        assert!(
            app.maintenance.install.is_none(),
            "{action:?} started a stage"
        );
    }
    assert!(!head.calls().contains(" install "));

    // The recheck reads the policy again, and reads nothing else.
    let before_retry = head.calls();
    app.perform(Action::ProgressRetry);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    let calls = head.calls();
    let retry = calls.strip_prefix(&before_retry).unwrap().to_owned();
    println!("--- recheck ---\n{retry}");
    assert_eq!(
        retry
            .lines()
            .filter(|line| line.contains("getprop") || line.contains("get-current-user"))
            .count(),
        2,
        "the recheck reads the policy and the user: {retry}"
    );
    assert!(!retry.contains(" install "), "{retry}");
    assert!(!retry.contains("push"), "{retry}");
    assert_eq!(
        app.maintenance.preparation.policy,
        crate::maintenance::Policy::Blocked
    );
    assert!(app.maintenance.preparation.awaiting_confirmation());
    assert_eq!(app.maintenance.steps().current(), Some(PREPARATION));
    Ok(())
}

/// The confirmed preparation: one click writes both operations, the script is
/// a delivery vehicle and leaves with it, and the permission is read again
/// before the step may pass.
#[test]
fn the_confirmed_preparation_writes_both_operations_and_cleans_up() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/policy", b"true\r\n")?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    assert_eq!(
        app.maintenance.preparation.policy,
        crate::maintenance::Policy::Blocked
    );
    assert!(app.maintenance.preparation.awaiting_confirmation());
    // Nothing was written before the confirmation.
    assert!(!head.calls().contains(" push "), "{}", head.calls());

    let before = head.calls();
    app.perform(Action::ProgressInspect(PREPARATION));
    app.perform(Action::PrepareHeadUnit);
    wait_for_stage(&mut app)?;
    let calls = head.calls();
    let pass = calls.strip_prefix(&before).unwrap_or(&calls).to_owned();
    println!("--- confirmed preparation ---\n{pass}");
    let plant = pass
        .find("settings put global hidden_api_blacklist_exemptions")
        .unwrap_or_else(|| panic!("the payload is planted: {pass}"));
    let session = pass
        .find("shell toybox nc -w 10 127.0.0.1 4321")
        .unwrap_or_else(|| panic!("the raised shell is asked: {pass}"));
    let delete = pass
        .find("settings delete global hidden_api_blacklist_exemptions")
        .unwrap_or_else(|| panic!("the settlement removes the setting: {pass}"));
    let read_back = pass[delete..]
        .find("shell getprop sys.config.app_install_disabled")
        .map(|at| delete + at)
        .unwrap_or_else(|| panic!("the verdict is a read-back: {pass}"));
    assert!(
        plant < session && session < delete && delete < read_back,
        "plant, session, settlement, read-back: {pass}"
    );
    // Nothing is uploaded and nothing is left on the car: the pass is commands
    // the program feeds, and the session goes in on their stdin.
    assert!(!pass.contains(" push "), "{pass}");
    assert!(!pass.contains("ez6-prepare.sh"), "{pass}");
    assert!(!pass.contains(" rm "), "{pass}");

    assert_eq!(
        app.maintenance.preparation.policy,
        crate::maintenance::Policy::Allowed
    );
    assert_eq!(
        app.maintenance.preparation.operations,
        crate::maintenance::preparation::Operations {
            android_settings: Outcome::Success,
            install_policy: Outcome::Success,
        }
    );
    assert_eq!(
        app.maintenance.steps().status(PREPARATION),
        Outcome::Success
    );
    assert_eq!(app.maintenance.install_block, None);
    // The head unit kept nothing of the pass.
    assert!(head.read("pushed/ez6-prepare.sh").is_empty());
    assert_eq!(head.read("state/policy").trim(), "false");
    Ok(())
}

/// A payload left armed in the setting is the residue zygote replays at every
/// start, so it fails the operation that left it and keeps the run stopped.
#[test]
fn a_payload_left_armed_fails_the_setting_and_stops_the_run() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/policy", b"true\r\n")?;
    head.write("state/prepare-armed", b"1\r\n")?;
    head.write("state/armed-value", crate::unlock::payload().as_bytes())?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    app.perform(Action::ProgressInspect(PREPARATION));
    app.perform(Action::PrepareHeadUnit);
    wait_for_stage(&mut app)?;
    assert_eq!(
        app.maintenance.steps().status(PREPARATION),
        Outcome::Failure
    );
    // The policy switched; the residue is the setting that failed.
    assert_eq!(
        app.maintenance.preparation.operations.android_settings,
        Outcome::Failure
    );
    assert_eq!(
        app.maintenance.preparation.operations.install_policy,
        Outcome::Success
    );
    assert_eq!(app.maintenance.steps().current(), Some(PREPARATION));
    assert!(!head.calls().contains(" install "), "{}", head.calls());
    // The residue is reported, not hidden: the pass ran and the head unit
    // answered for both settings by its own commands.
    let calls = head.calls();
    assert!(
        calls.contains("settings put global hidden_api_blacklist_exemptions"),
        "{calls}"
    );
    assert!(
        calls.contains("settings get global hidden_api_blacklist_exemptions"),
        "{calls}"
    );
    // Both the script's note and the host's reason name the residue.
    assert!(
        logged(&app, "still armed") >= 1,
        "{}",
        app.logs.join(
            "
"
        )
    );
    // A recheck must not bless the residue: it reads the setting, reports it
    // and asks for the cleanup again.
    app.perform(Action::ProgressRetry);
    wait_for_stage(&mut app)?;
    assert_eq!(app.maintenance.steps().current(), Some(PREPARATION));
    assert_eq!(
        app.maintenance.steps().status(PREPARATION),
        Outcome::Failure
    );
    assert_eq!(app.maintenance.preparation.policy, Policy::Residue);
    assert!(app.maintenance.preparation.awaiting_confirmation());
    assert_eq!(
        app.maintenance.install_block,
        Some(InstallBlock::SettingArmed)
    );
    assert_eq!(head.read("state/armed").trim(), "1");
    Ok(())
}

/// If the first connection finds no listener, a process start makes zygote
/// read the planted setting and the second connection reaches the shell.
#[test]
fn a_late_listener_is_started_by_a_process_trigger() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/policy", b"true\r\n")?;
    head.write("state/prepare-refused-once", b"1\r\n")?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    app.perform(Action::PrepareHeadUnit);
    wait_for_stage(&mut app)?;
    assert_eq!(
        app.maintenance.steps().status(PREPARATION),
        Outcome::Success
    );
    assert!(head.calls().contains("shell monkey"), "{}", head.calls());
    assert_eq!(head.calls().matches("toybox nc -w 10").count(), 3);
    assert_eq!(head.read("state/policy").trim(), "false");
    assert!(head.read("state/armed").is_empty());
    assert_eq!(logged(&app, "asked to restart"), 1);
    Ok(())
}

/// A refused restart leaves a restart-only retry: the policy is already off
/// and the setting clean, so the button sends the restart without planting.
#[test]
fn a_restart_only_retry_uses_the_clean_policy() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, PREPARATION)?;
    app.dialog = Some(Dialog::Progress);
    app.maintenance.install_transport = Some(1);
    app.maintenance
        .preparation
        .record_policy(Policy::RestartRefused);
    assert!(app.maintenance.preparation.awaiting_confirmation());
    app.start_preparation();
    wait_for_stage(&mut app)?;
    assert_eq!(
        app.maintenance.steps().status(PREPARATION),
        Outcome::Success
    );
    assert_eq!(app.maintenance.steps().current(), Some(RECONNECT));
    assert_eq!(app.maintenance.steps().status(RECONNECT), Outcome::Pending);
    assert!(!head.calls().contains("settings put global"));
    assert!(!head.calls().contains("settings delete"));
    assert_eq!(head.calls().matches("toybox nc -w 10").count(), 1);
    assert_eq!(logged(&app, "asked to restart"), 1);
    Ok(())
}

/// The restart button also works when the clean preparation card is inspected
/// from another current step: the click brings the card back into focus and
/// runs the restart-only retry instead of being ignored.
#[test]
fn a_restart_button_from_an_inspected_card_focuses_preparation() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INSTALL)?;
    app.dialog = Some(Dialog::Progress);
    app.inspected_step = Some(PREPARATION);
    app.maintenance.install_transport = Some(1);
    app.maintenance.preparation.record_policy(Policy::Allowed);
    app.perform(Action::RestartZygote);
    wait_for_stage(&mut app)?;
    assert_eq!(
        app.maintenance.steps().status(PREPARATION),
        Outcome::Success
    );
    assert_eq!(app.maintenance.steps().current(), Some(RECONNECT));
    assert_eq!(app.maintenance.steps().status(RECONNECT), Outcome::Pending);
    assert_eq!(logged(&app, "asked to restart"), 1);
    assert!(!head.calls().contains("settings put"));
    Ok(())
}

/// A payload left by an earlier pass is removed even though the policy
/// already reads false: the check reports it, and the confirmed cleanup
/// removes it without planting anything again.
#[test]
fn an_armed_setting_left_by_an_earlier_pass_is_cleaned_before_installing() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/armed", b"1\r\n")?;
    head.write("state/armed-value", crate::unlock::payload().as_bytes())?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    assert_eq!(app.maintenance.preparation.policy, Policy::Residue);
    assert!(app.maintenance.preparation.awaiting_confirmation());
    assert!(!head.calls().contains("settings put global"));

    app.perform(Action::PrepareHeadUnit);
    wait_for_stage(&mut app)?;
    assert_eq!(
        app.maintenance.steps().status(PREPARATION),
        Outcome::Success
    );
    assert_eq!(
        app.maintenance.preparation.operations.android_settings,
        Outcome::Success
    );
    assert_eq!(
        app.maintenance.preparation.operations.install_policy,
        Outcome::Skipped
    );
    assert!(!head.calls().contains("settings put global"));
    assert!(head.read("state/armed").trim().is_empty());
    // The cleanup changed no policy, so it must not restart the framework.
    assert!(!head.calls().contains("ctl.restart zygote"));
    assert!(head.read("state/zygote-restarted").trim().is_empty());
    Ok(())
}

/// A value somebody else wrote into the setting is not this program's payload:
/// the check reports it and the cleanup never deletes it.
#[test]
fn a_foreign_setting_is_reported_and_left_untouched() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/armed", b"1\r\n")?;
    head.write("state/armed-value", b"someone-else\r\n")?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    assert_eq!(app.maintenance.preparation.policy, Policy::Foreign);
    assert!(!app.maintenance.preparation.awaiting_confirmation());
    assert!(!head.calls().contains("settings delete"));
    assert_eq!(head.read("state/armed").trim(), "1");
    Ok(())
}

/// A cleanup confirmation is not a consent to the full pass: if the policy
/// changed after the check, nothing is planted.
#[test]
fn a_confirmed_cleanup_never_turns_into_a_full_preparation() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/armed", b"1\r\n")?;
    head.write("state/armed-value", crate::unlock::payload().as_bytes())?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    assert_eq!(app.maintenance.preparation.policy, Policy::Residue);
    // The flag changes between the read-only check and the cleanup.
    head.write("state/policy", b"true\r\n")?;
    app.perform(Action::PrepareHeadUnit);
    wait_for_stage(&mut app)?;
    assert_eq!(
        app.maintenance.steps().status(PREPARATION),
        Outcome::Failure
    );
    assert_eq!(app.maintenance.preparation.policy, Policy::Changed);
    assert!(!head.calls().contains("settings put global"));
    assert!(!head.calls().contains("toybox nc"));
    assert_eq!(head.read("state/armed").trim(), "1");
    Ok(())
}

/// Losing ADB while the recovery step is waiting is the expected state, not a
/// reason to reset the workflow to discovery.
#[test]
fn a_lost_adb_keeps_the_recovery_step() {
    let head = adb::emulator::Head::fresh().unwrap();
    let mut app = live_app(&head, RECONNECT).unwrap();
    app.maintenance.target_serial = Some("EMULATOR".to_owned());
    app.device = Device::Disconnected;
    app.invalidate_changed_install_target(None);
    assert_eq!(app.maintenance.steps().current(), Some(RECONNECT));
    assert_eq!(app.maintenance.target_serial.as_deref(), Some("EMULATOR"));
}

/// A head unit whose system shell never answered keeps refusing, and the
/// preparation says so instead of claiming a verdict.
#[test]
fn a_preparation_the_head_unit_refuses_reports_the_refusal() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/policy", b"true\r\n")?;
    head.write("state/prepare-blocked", b"1\r\n")?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    app.perform(Action::ProgressInspect(PREPARATION));
    app.perform(Action::PrepareHeadUnit);
    wait_for_stage(&mut app)?;
    assert_eq!(
        app.maintenance.preparation.operations.install_policy,
        Outcome::Failure
    );
    assert!(
        logged(&app, "did not answer") >= 1,
        "{}",
        app.logs.join(
            "
"
        )
    );
    assert_eq!(app.maintenance.steps().current(), Some(PREPARATION));
    assert!(!head.calls().contains(" install "), "{}", head.calls());
    Ok(())
}

/// The confirmation belongs to the card that names the two operations: a
/// click from another step writes nothing.
#[test]
fn the_confirmation_is_only_reachable_from_its_own_card() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/policy", b"true\r\n")?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    app.perform(Action::ProgressInspect(INVENTORY));
    app.perform(Action::PrepareHeadUnit);
    assert!(app.maintenance.install.is_none());
    assert!(!head.calls().contains(" push "), "{}", head.calls());
    assert_eq!(app.maintenance.steps().current(), Some(PREPARATION));
    Ok(())
}

/// A preparation asked to stop still cleans up: the setting it planted is the
/// one thing zygote would replay at every start.
#[test]
fn a_stop_during_the_preparation_lands_after_it() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/policy", b"true\r\n")?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    app.perform(Action::ProgressInspect(PREPARATION));
    app.perform(Action::PrepareHeadUnit);
    app.perform(Action::CancelProgressCheck);
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.maintenance.install.is_some() {
        let event = app
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
        app.apply(event);
    }
    let calls = head.calls();
    println!("--- cancelled preparation ---\n{calls}");
    // The pass takes no outside hand: it is planted, the raised shell is
    // asked, and the settlement runs. The operator's stop is answered after
    // all of it, and the car keeps no payload the next start would replay.
    assert!(
        calls.contains("settings put global hidden_api_blacklist_exemptions"),
        "the plant ran: {calls}"
    );
    assert!(
        calls.contains("toybox nc -w 10 127.0.0.1 4321"),
        "the raised shell was asked: {calls}"
    );
    assert!(
        calls.contains("settings delete global hidden_api_blacklist_exemptions"),
        "the settlement ran: {calls}"
    );
    assert!(!calls.contains(" install "), "{calls}");
    Ok(())
}

/// The demo has no head unit, so the preparation there is a simulation: the
/// operator answers it, and the card says so instead of reporting a head unit.
#[test]
fn the_demo_prepares_by_simulation_and_says_so() {
    let mut app = with_saved_vin();
    app.maintenance.mode = crate::app::mode::Mode::showing_demo(
        crate::app::screenshots::demo_case("progress-8-pending").unwrap(),
    );
    app.dialog = Some(Dialog::Progress);
    app.inspected_step = Some(PREPARATION);
    let step = STEPS[PREPARATION];
    let demo = StepView {
        voice: Voice::Demo,
        current: true,
        ..StepView::new(Outcome::Pending)
    };
    assert_eq!(step.row(&demo, 0).status.get(Language::Russian), "Демо");
    assert_eq!(step.row(&demo, 1).status.get(Language::Russian), "Ожидание");
    let notice = step.notice(&demo).get(Language::Russian);
    assert!(
        notice.contains('м'),
        "the demo says it is a simulation: {notice}"
    );

    let live = StepView::new(Outcome::Pending);
    assert_ne!(
        step.row(&live, 1).status.get(Language::Russian),
        "Ожидание",
        "a live run reports the head unit, not a simulation"
    );
}

/// A plant that exits unsuccessfully is judged by the read-back, not by its
/// exit code — and the cleanup runs after it whatever the plant answered.
#[test]
fn a_plant_that_exits_unsuccessfully_is_judged_by_the_read_back() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write("state/policy", b"true\r\n")?;
    head.write("state/prepare-failed", b"1\r\n")?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    app.perform(Action::ProgressInspect(PREPARATION));
    app.perform(Action::PrepareHeadUnit);
    wait_for_stage(&mut app)?;
    let calls = head.calls();
    println!("--- failed plant ---\n{calls}");
    // The settlement ran after the failed plant: the car is clean either way.
    let plant = calls
        .find("settings put global hidden_api_blacklist_exemptions")
        .unwrap_or_else(|| panic!("the plant ran: {calls}"));
    let delete = calls
        .find("settings delete global hidden_api_blacklist_exemptions")
        .unwrap_or_else(|| panic!("the settlement runs after a failed plant: {calls}"));
    assert!(plant < delete, "{calls}");
    // The setting was planted and cleaned, so that iteration is done; the
    // policy never changed, so that one failed. The exit code decided nothing.
    assert_eq!(
        app.maintenance.preparation.operations.android_settings,
        Outcome::Success
    );
    assert_eq!(
        app.maintenance.preparation.operations.install_policy,
        Outcome::Failure
    );
    assert_eq!(app.maintenance.steps().current(), Some(PREPARATION));
    assert!(!calls.contains(" install "), "{calls}");
    Ok(())
}

/// A refusal with the policy already off is not a block to recheck: the card
/// says the install service reads the property at its own start, and the
/// operator is told to restart rather than to repeat the check.
#[test]
fn a_refusal_after_the_policy_is_off_asks_for_a_restart() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    app.perform(Action::ProgressNext);
    wait_for_install_confirmation(&mut app)?;
    assert_eq!(
        app.maintenance.preparation.policy,
        crate::maintenance::Policy::Allowed
    );
    // The firmware turns the block back on after the permission was allowed.
    head.write("state/policy", b"true\r\n")?;
    app.perform(Action::ProgressInspect(INSTALL));
    app.perform(Action::InstallApks);
    wait_for_step(&mut app, INSTALL, Outcome::Failure)?;
    assert_eq!(
        app.maintenance.install_block,
        Some(InstallBlock::FirmwareDenied)
    );

    let view = app.view();
    let Some(DialogView::Progress(view)) = &view.dialog else {
        panic!("the progress dialog is not open");
    };
    let step = STEPS[PREPARATION];
    let state = StepView {
        outcome: view.state.status(PREPARATION),
        current: false,
        blocked: true,
        stopped_later: true,
        policy_already_allows: true,
        preparation: view.preparation,
        ..StepView::new(Outcome::Success)
    };
    let notice = step.notice(&state);
    assert_eq!(
        notice.get(Language::Russian),
        "Прошивка запрещает установку APK через ADB."
    );
    // The install step, not the preparation, is what carries the advice.
    let install = STEPS[INSTALL];
    let state = StepView {
        outcome: Outcome::Failure,
        policy_already_allows: true,
        ..StepView::new(Outcome::Failure)
    };
    let advice = install.notice(&state);
    assert!(
        advice.get(Language::Russian).contains("Перезапустите ГУ"),
        "{advice:?}"
    );
    assert!(advice
        .get(Language::English)
        .contains("Restart the head unit"));
    // And the same state without the allowed policy keeps the old wording.
    let state = StepView {
        outcome: Outcome::Failure,
        ..StepView::new(Outcome::Failure)
    };
    assert!(install
        .notice(&state)
        .get(Language::Russian)
        .contains("сверьте приложения"));
    Ok(())
}

/// What the preparation left on the head unit and on the card, in every
/// outcome the head unit can give. Each case names the fixtures that answer
/// for it, and every case is held to the same promises: the car keeps neither
/// the script nor an armed setting it did not ask for, the cleanup runs
/// whenever the plant did, and the run moves to the installation only on an
/// answer the head unit itself gave.
#[test]
fn the_preparation_rolls_back_in_every_outcome() -> Result<()> {
    /// One row of the matrix.
    struct Case {
        name: &'static str,
        /// The policy the head unit starts with.
        policy: &'static str,
        /// Fixtures that make an answer disagree with itself.
        fixtures: &'static [(&'static str, &'static str)],
        /// Cancel the pass instead of letting it answer.
        cancel: bool,
        /// A different USB transport appears during the pass.
        swap_transport: bool,
        /// What the two operations must report on the card.
        settings: Outcome,
        install_policy: Outcome,
        /// Whether the run may reach the installation.
        installs: bool,
    }

    let cases = [
        Case {
            name: "the firmware already allows installation",
            policy: "false",
            fixtures: &[],
            cancel: false,
            swap_transport: false,
            settings: Outcome::Skipped,
            install_policy: Outcome::Skipped,
            installs: true,
        },
        Case {
            name: "the pass switches the policy and cleans up",
            policy: "true",
            fixtures: &[],
            cancel: false,
            swap_transport: false,
            settings: Outcome::Success,
            install_policy: Outcome::Success,
            installs: true,
        },
        Case {
            name: "the system shell never answers",
            policy: "true",
            fixtures: &[("state/prepare-blocked", "1")],
            cancel: false,
            swap_transport: false,
            settings: Outcome::Success,
            install_policy: Outcome::Failure,
            installs: false,
        },
        Case {
            name: "the plant exits unsuccessfully",
            policy: "true",
            fixtures: &[("state/prepare-failed", "1")],
            cancel: false,
            swap_transport: false,
            settings: Outcome::Success,
            install_policy: Outcome::Failure,
            installs: false,
        },
        Case {
            name: "the cleanup leaves the payload armed",
            policy: "true",
            fixtures: &[("state/prepare-armed", "1")],
            cancel: false,
            swap_transport: false,
            settings: Outcome::Failure,
            install_policy: Outcome::Success,
            installs: false,
        },
        // The pass is atomic for the operator: a stop requested while it runs
        // lands after it, and the car is prepared all the same.
        Case {
            name: "the operator cancels the pass",
            policy: "true",
            fixtures: &[],
            cancel: true,
            swap_transport: false,
            settings: Outcome::Success,
            install_policy: Outcome::Success,
            installs: true,
        },
        Case {
            name: "the USB transport changes during the pass",
            policy: "true",
            fixtures: &[],
            cancel: false,
            swap_transport: true,
            settings: Outcome::Pending,
            install_policy: Outcome::Pending,
            installs: false,
        },
    ];

    let mut report = String::new();
    for case in &cases {
        let head = adb::emulator::Head::fresh()?;
        head.write("state/policy", format!("{}\r\n", case.policy).as_bytes())?;
        for (name, contents) in case.fixtures {
            head.write(name, format!("{contents}\r\n").as_bytes())?;
        }
        if case.fixtures.iter().any(|(name, _)| name.contains("armed")) {
            head.write("state/armed-value", crate::unlock::payload().as_bytes())?;
        }
        let mut app = live_app(&head, INVENTORY)?;
        app.perform(Action::OpenProgress);
        wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
        app.perform(Action::ProgressNext);

        let owed_before;
        let owed;
        if case.policy == "true" {
            wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
            owed_before = app.maintenance.preparation.awaiting_confirmation();
            app.perform(Action::ProgressInspect(PREPARATION));
            app.perform(Action::PrepareHeadUnit);
            if case.cancel {
                app.perform(Action::CancelProgressCheck);
            }
            if case.swap_transport {
                head.write("state/transport-after-script", b"2\r\n")?;
            }
            wait_for_stage(&mut app)?;
            owed = app.maintenance.preparation.awaiting_confirmation();
        } else {
            // The check allowed it, so no pass is owed and none runs.
            owed_before = false;
            owed = false;
        }
        if case.installs {
            reach(&mut app, INSTALL)?;
        }

        let calls = head.calls();
        let preparation = crate::maintenance::STEPS[PREPARATION];
        let view = StepView {
            outcome: app.maintenance.steps().status(PREPARATION),
            preparation: app.maintenance.preparation,
            blocked: app.maintenance.install_block.is_some(),
            ..StepView::new(Outcome::Failure)
        };
        let card_settings = preparation.row(&view, 1).status.get(Language::Russian);
        let card_policy = preparation.row(&view, 2).status.get(Language::Russian);
        let reached_install = app.maintenance.steps().current() == Some(INSTALL);
        let armed = !head.read("state/armed").is_empty();
        let plants = calls
            .matches("settings put global hidden_api_blacklist_exemptions")
            .count();
        let sessions = calls.matches("toybox nc -w 10 127.0.0.1 4321").count();
        let settles = calls
            .matches("settings delete global hidden_api_blacklist_exemptions")
            .count();

        if case.swap_transport {
            println!("--- {} ---\n{calls}", case.name);
        }
        report.push_str(&format!(
            "\n{:<44} policy={:<5} plant={plants} session={sessions} settle={settles} | armed={:<5} | card: {card_settings} / {card_policy} | step={:?} install={reached_install}\n",
            case.name,
            case.policy,
            if armed { "ARMED" } else { "clean" },
            app.maintenance.steps().status(PREPARATION),
        ));

        assert_eq!(
            app.maintenance.preparation.operations.android_settings, case.settings,
            "{}: the Android settings row",
            case.name
        );
        assert_eq!(
            app.maintenance.preparation.operations.install_policy, case.install_policy,
            "{}: the install policy row",
            case.name
        );
        assert_eq!(
            reached_install, case.installs,
            "{}: the installation",
            case.name
        );
        // The framework is restarted only by a pass that wrote both operations
        // and read them back clean; a failure leaves it alone.
        let restarted = logged(&app, "asked to restart") > 0;
        assert_eq!(
            restarted,
            case.policy == "true"
                && case.settings == Outcome::Success
                && case.install_policy == Outcome::Success,
            "{}: the framework restart",
            case.name
        );
        // A stop asked for while the pass runs is answered after it: the
        // operator's press is in the log, and the car is prepared all the same.
        assert_eq!(
            logged(&app, "the stop lands after it"),
            usize::from(case.cancel),
            "{}: the stop was reported. {}",
            case.name,
            app.logs.join(" | ")
        );
        // The confirmation is owed exactly when the firmware refused and the
        // pass has not answered it yet.
        assert_eq!(
            owed_before,
            case.policy == "true",
            "{}: the confirmation was owed",
            case.name
        );
        assert_eq!(
            owed,
            case.settings == Outcome::Failure
                || !matches!(case.install_policy, Outcome::Success | Outcome::Skipped),
            "{}: the confirmation after the pass",
            case.name
        );
        // A head unit that already allows installation is never touched.
        assert_eq!(
            plants,
            if case.policy == "false" { 0 } else { 1 },
            "{}: the plant",
            case.name
        );
        if plants == 1 {
            // A refused connection gets one process start and one more ask;
            // a successful pass also opens the raised shell for the restart.
            let refused = case
                .fixtures
                .iter()
                .any(|(name, _)| name.contains("failed"));
            let expected = if restarted || refused { 2 } else { 1 };
            assert_eq!(sessions, expected, "{}: the session", case.name);
            // The settlement runs whenever the script did — that is the
            // promise the guard type makes, and it holds on a cancellation
            // too. A residue costs one more delete, and nothing else.
            // A residue costs a second delete, and a transport that changed
            // mid-pass is proved again and deleted through its new transport.
            let residue = case.fixtures.iter().any(|(name, _)| name.contains("armed"));
            let expected = if residue || case.swap_transport { 2 } else { 1 };
            assert_eq!(settles, expected, "{}: the settlement", case.name);
            assert!(
                !calls.contains("-s EMULATOR shell settings delete"),
                "{}: the cleanup addressed a serial instead of the approved USB",
                case.name
            );
            // Nothing is uploaded and the car keeps no file at all.
            assert!(!calls.contains(" push "), "{}: the upload", case.name);
            assert!(
                head.read("pushed/ez6-prepare.sh").is_empty(),
                "{}: the car keeps a file",
                case.name
            );
        }
        // The payload stays armed only where a fixture asked for it.
        let residue = case.fixtures.iter().any(|(name, _)| name.contains("armed"));
        assert_eq!(armed, residue, "{}: the setting", case.name);
    }
    println!("{report}");
    Ok(())
}

/// The confirmed pass holds the window. While the head unit is being written
/// to, no click closes the app, walks the step list or offers a cancel the pass
/// would not answer; every one of them comes back with the verdict, and a
/// verdict that failed and rolled back releases the window the same way.
#[test]
fn the_confirmed_pass_holds_the_window_until_the_verdict() -> Result<()> {
    let _graphics = GdiPlus::start()?;
    for fixtures in [
        // The pass answers: the two operations are written and cleaned up.
        vec![],
        // The pass fails: the raised shell never answers, the setting is taken
        // back, and the card goes red again.
        vec![(
            "state/prepare-blocked",
            "

"
            .as_bytes()
            .to_vec(),
        )],
    ] {
        let head = adb::emulator::Head::fresh()?;
        head.write(
            "state/policy",
            b"true

",
        )?;
        for (name, contents) in &fixtures {
            head.write(name, contents)?;
        }
        let mut app = live_app(&head, INVENTORY)?;
        app.perform(Action::OpenProgress);
        wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
        app.perform(Action::ProgressNext);
        wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
        app.perform(Action::ProgressInspect(PREPARATION));
        app.perform(Action::PrepareHeadUnit);

        let deadline = Instant::now() + Duration::from_secs(30);
        let mut held = false;
        let mut released = false;
        for _ in 0..400 {
            let event = app
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
            app.apply(event);
            app.mark_dirty();
            assert!(app.render_surface(ui::WIDTH, ui::HEIGHT, Some(1.)));
            let hits = app.hits.iter().map(|hit| hit.action).collect::<Vec<_>>();
            if app.maintenance.install.is_some() {
                held = true;
                for action in [
                    Action::Close,
                    Action::DialogClose,
                    Action::CancelProgressCheck,
                ] {
                    assert!(
                        !hits.contains(&action),
                        "{action:?} is offered during the pass"
                    );
                }
                assert!(
                    !hits
                        .iter()
                        .any(|action| matches!(action, Action::ProgressInspect(_))),
                    "the step list is clickable during the pass: {hits:?}"
                );
            } else if held {
                released = true;
                assert!(hits.contains(&Action::Close), "the window stays shut");
                assert!(
                    hits.contains(&Action::DialogClose),
                    "going home stays unavailable"
                );
                break;
            }
        }
        assert!(held, "the pass was never seen running");
        assert!(released, "the verdict never released the window");
    }
    Ok(())
}

/// What one preparation costs the head unit, call by call. The first phase is
/// iteration 1 and reads only; the second is the confirmed pass, and its order
/// is the design: plant, ask the shell that was raised, take the setting back,
/// read it back, prove the transport, then read the permission again.
#[test]
fn the_head_unit_is_asked_in_this_order() -> Result<()> {
    let head = adb::emulator::Head::fresh()?;
    head.write(
        "state/policy",
        b"true

",
    )?;
    let mut app = live_app(&head, INVENTORY)?;
    app.perform(Action::OpenProgress);
    wait_for_step(&mut app, INVENTORY, Outcome::Success)?;
    let before = head.calls().lines().count();
    app.perform(Action::ProgressNext);
    wait_for_step(&mut app, PREPARATION, Outcome::Failure)?;
    let all = head.calls();
    let check: Vec<_> = all.lines().skip(before).collect();
    println!(
        "--- итерация 1 ---
{}",
        check.join(
            "
"
        )
    );
    assert_eq!(
        check,
        [
            "devices -l",
            "-d get-serialno",
            "-t 1 get-serialno",
            "-t 1 shell am get-current-user",
            "-t 1 shell getprop sys.config.app_install_disabled",
        ],
        "iteration 1 reads the user and the policy and writes nothing"
    );

    let mark = all.lines().count();
    app.perform(Action::ProgressInspect(PREPARATION));
    app.perform(Action::PrepareHeadUnit);
    wait_for_stage(&mut app)?;
    let all = head.calls();
    let pass: Vec<_> = all.lines().skip(mark).collect();
    let pass: Vec<_> = pass
        .iter()
        .map(|line| {
            // The payload is one argument; naming it here would bury the order.
            if line.contains("settings put global") {
                "-t 1 shell settings put global hidden_api_blacklist_exemptions <payload>"
                    .to_owned()
            } else {
                (*line).to_owned()
            }
        })
        .collect();
    println!(
        "--- проход ---
{}",
        pass.join(
            "
"
        )
    );
    // What follows the last line belongs to the next stage: the workflow has
    // moved on and probes the head unit again on its own.
    assert_eq!(
        &pass[..13],
        [
            "devices -l",
            "-d get-serialno",
            "-t 1 get-serialno",
            "-t 1 shell getprop sys.config.app_install_disabled",
            "-t 1 shell settings put global hidden_api_blacklist_exemptions <payload>",
            "-t 1 shell toybox nc -w 10 127.0.0.1 4321",
            "-t 1 shell settings delete global hidden_api_blacklist_exemptions",
            "-t 1 shell settings get global hidden_api_blacklist_exemptions",
            "-t 1 get-serialno",
            "-t 1 shell getprop sys.config.app_install_disabled",
            "-t 1 shell am get-current-user",
            "-t 1 shell getprop sys.config.app_install_disabled",
            "-t 1 shell toybox nc -w 10 127.0.0.1 4321",
        ],
        "the pass plants, asks the shell, settles, reads back, proves the transport,
 and ends with the framework restart through the raised shell"
    );
    Ok(())
}
