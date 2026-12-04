//! Everything the app asks the head unit to do over ADB, run in a worker
//! thread so the window keeps drawing.

use super::*;
use crate::model::{HeadUnitError, InstallStageOutcome};
use crate::unlock::Unlock as UnlockState;

/// One installation stage, executed in a worker thread. Cancellation lets
/// the current operation finish so its result can still be recorded.
pub(super) fn install_stage(
    adb: &adb::Adb,
    serial: &str,
    password: &str,
    step: usize,
    work: &[(PathBuf, String, Option<u64>)],
    cancelled: &AtomicBool,
    log: &mut impl FnMut(String),
) -> anyhow::Result<InstallStageOutcome> {
    use InstallStageOutcome::{AlreadyPresent, Cancelled, Complete};
    if cancelled.load(Ordering::Relaxed) {
        return Ok(Cancelled);
    }
    match step {
        INSTALLER_CHECK => {
            adb.authorize_shell(serial, password, log)?;
            // The property the installer is governed by is read here so its
            // state is in the log before anything is planted. Reading it is
            // harmless, and an unreadable answer is not a failure: the next
            // stage unlocks either way and reads it again. An already false
            // property means the next stages have nothing to plant — the
            // installation stage can run without an unlock.
            let unlocked = adb.install_property(serial, password, log)?;
            match unlocked {
                Some(false) => log(format!(
                    "< {} reads false — the firmware checks the installer.",
                    crate::unlock::PROPERTY
                )),
                Some(true) => log(format!(
                    "< {} reads true — the firmware refuses installs until it is unlocked.",
                    crate::unlock::PROPERTY
                )),
                None => log(format!(
                    "< {} did not answer — its state is unknown.",
                    crate::unlock::PROPERTY
                )),
            }
            // The installer already reads false — there is nothing to plant.
            // The state is decided once: a head unit that already reads
            // false has nothing to plant, and the unlock stage is skipped.
            Ok(match unlocked {
                Some(false) => AlreadyPresent,
                _ => Complete,
            })
        }
        INSTALLER_PREPARE => {
            // The firmware refuses `adb install` while this property reads
            // true, and only a system process may write it — so the head unit
            // raises its own shell for the moment. Nothing is restarted here:
            // applying the property takes a restart that drops USB, and that
            // is the operator's decision, not this stage's.
            //
            // The property is read once more: a direct install may have
            // landed between the check and this stage, and a head unit that
            // reads false now needs nothing planted at all.
            if adb.install_property(serial, password, log)? == Some(false) {
                log(format!(
                    "< {} reads false — the unlock stage has nothing to plant.",
                    crate::unlock::PROPERTY
                ));
                return Ok(AlreadyPresent);
            }
            match adb.unlock_installs(serial, password, log)? {
                UnlockState::Ready | UnlockState::Unlocked => {}
                UnlockState::Blocked(reason) => bail!(
                    "The head unit keeps refusing installs — {reason}. \
                     Restart it from the engineering menu and run the stage again."
                ),
            }
            Ok(Complete)
        }
        TRANSFER => {
            // The stage would otherwise report success without the head unit
            // ever seeing a byte, because there was nothing to hand it.
            ensure!(
                !work.is_empty(),
                "The version comparison left no APK to transfer"
            );
            for (path, package, version) in work {
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(Cancelled);
                }
                adb.push_apk(serial, path, package, *version, log)?;
            }
            Ok(Complete)
        }
        INSTALL => {
            ensure!(
                !work.is_empty(),
                "The version comparison left no APK to install"
            );
            for (path, package, version_code) in work {
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(Cancelled);
                }
                // Without a versionCode the version check that follows the
                // stage has nothing to compare against, and the installation
                // would end as an unverified claim.
                let Some(version_code) = version_code else {
                    bail!("{package} has no versionCode — its installation cannot be verified");
                };
                // The copy on the head unit is this file, so its size is what
                // the installation is timed by; a file gone since the
                // transfer is given the base time.
                let size = std::fs::metadata(path).map_or(0, |metadata| metadata.len());
                match adb.install_apk(serial, password, package, *version_code, size, log) {
                    Ok(()) => {
                        log(format!("< {package}: the head unit reported Success."));
                        // The package manager has the APK now; the staging
                        // copy is no longer needed.
                        adb.remove_remote_apk(
                            serial,
                            password,
                            package,
                            Some(*version_code),
                            log,
                        );
                    }
                    Err(error) => {
                        // A package the head unit refuses while the property
                        // already reads false means the package manager is
                        // still running on the value it read at its own
                        // startup. Restarting is what applies it, and it is the
                        // one command here that drops USB back to Host — so it
                        // is asked for on a refusal only, never on the way to
                        // an installation that works.
                        let applied =
                            adb.install_property(serial, password, log).ok().flatten()
                                == Some(false);
                        if applied && adb.restart_framework(serial, password, log).is_ok() {
                            log(format!(
                                "< The head unit was restarted so the package manager reads \
                                 {prop}. Restore USB Device, then run this stage again.",
                                prop = crate::unlock::PROPERTY
                            ));
                        }
                        return Err(error.context(format!("{package} was not installed")));
                    }
                }
            }
            Ok(Complete)
        }
        other => bail!("Step {other} has no installation stage to run"),
    }
}

impl App {
    pub(super) fn refresh_devices(&mut self) {
        // The head unit answers one operation at a time: a device scan never
        // runs beside an installation stage, a package check, opening
        // Settings, or a removal, so the log and the head unit stay in step.
        if self.scanning || self.head_unit_busy() || self.update_in_progress() {
            return;
        }
        self.scanning = true;
        self.device_notice = None;
        self.mark_dirty();
        let adb = self.adb.clone();
        self.sender.spawn(
            move |sender| {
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
                Event::DeviceScan(device.map_err(|error| format!("{error:#}")))
            },
            |error| Event::DeviceScan(Err(error)),
        );
    }

    pub(super) fn finish_adb_check(&mut self) {
        if !self.maintenance.mode.accepts_head_unit_results() {
            return;
        }
        let before = self.maintenance.steps().fraction();
        // The remembered answer is read first: the step list is worked on
        // below, and both live in the maintenance state.
        let remembered = match &mut self.maintenance.adb {
            Some(AdbCheck::Checking {
                step,
                deadline,
                last,
            }) => {
                *last = Some(self.device.clone());
                Some((*step, *deadline))
            }
            _ => None,
        };
        let Some((mut step, deadline)) = remembered else {
            return;
        };
        let ready = match &self.device {
            Device::Ready(serial) => Some(serial.clone()),
            _ => None,
        };
        let through = match self.device {
            Device::Multiple => Some(DISCOVERY),
            Device::Ready(_) | Device::Unauthorized | Device::Offline => Some(ADB_READY),
            _ => None,
        };
        if let Some(through) = through {
            self.maintenance.steps_mut().record_adb_client(true);
            while self
                .maintenance
                .steps()
                .current()
                .is_some_and(|active| active < through)
            {
                self.maintenance.steps_mut().mark(Outcome::Success);
                // A step that refuses to move would otherwise keep the window
                // in this loop for good.
                if !self.maintenance.steps_mut().advance() {
                    break;
                }
            }
            step = self.maintenance.steps().current().unwrap_or(step);
            if let Some(AdbCheck::Checking { step: active, .. }) = &mut self.maintenance.adb {
                *active = step;
            }
        }
        if let Some(serial) = &ready {
            self.maintenance.target_serial = Some(serial.clone());
        }
        let success = ready.is_some();
        if success || Instant::now() >= deadline {
            self.complete_adb_check(self.device.clone(), success, before);
        } else if before != self.maintenance.steps().fraction() {
            self.start_motion(Motion::Step { from: before });
        }
    }

    pub(super) fn tick_adb_check(&mut self) {
        let Some(AdbCheck::Checking { deadline, last, .. }) = &self.maintenance.adb else {
            return;
        };
        if Instant::now() >= *deadline {
            self.complete_adb_check(
                last.clone().unwrap_or(Device::ScanFailed),
                false,
                self.maintenance.steps().fraction(),
            );
        } else {
            self.refresh_devices();
        }
    }

    pub(super) fn complete_adb_check(&mut self, device: Device, success: bool, from: f32) {
        let Some(AdbCheck::Checking { step, .. }) = self.maintenance.adb.take() else {
            return;
        };
        // The check is over whatever happens to its answer, so the poll that
        // fed it stops first.
        if !self.window.is_null() {
            unsafe { KillTimer(self.window, ADB_POLL_TIMER) };
        }
        if !self.maintenance.mode.accepts_head_unit_results() {
            return;
        }
        let progress = self.maintenance.steps_mut();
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
        if changed {
            self.reset_dialog_hits();
            self.start_motion(Motion::Step { from });
        }
    }

    /// Asks the running package check to stop. Like an installation stage,
    /// the request stays until its worker answers: freeing it at once let a
    /// new check, a stage or a removal start while the old worker was still
    /// entering the shell password, and two password exchanges then raced on
    /// the head unit.
    pub(super) fn cancel_package_check(&mut self) {
        self.maintenance.package_recheck = false;
        if let Some(request) = self.maintenance.package_request.as_ref() {
            if !request.cancelled.swap(true, Ordering::Relaxed) {
                self.mark_dirty();
            }
        }
    }

    /// Runs one installation stage in a worker thread and logs its results.
    pub(super) fn start_install_stage(&mut self, step: usize) {
        if self.update_in_progress()
            || self.maintenance.install.is_some()
            || self.maintenance.package_request.is_some()
        {
            return;
        }
        let (en, ru) = match step {
            INSTALLER_CHECK => (
                "Install stage: checking the installer…",
                "Этап установки: проверяем установщик…",
            ),
            INSTALLER_PREPARE => (
                "Install stage: unlocking the firmware installer…",
                "Этап установки: разблокируем установщик прошивки…",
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
        let (Some(adb), Some(serial)) = (self.adb.clone(), self.maintenance.target_serial.clone())
        else {
            self.maintenance.steps_mut().rediscover_on_retry();
            self.maintenance.steps_mut().mark(Outcome::Failure);
            self.log_text(
                "No authorized ADB session for the installation.",
                "Нет авторизованной ADB-сессии для установки.",
            );
            self.mark_dirty();
            return;
        };
        let mut work = Vec::new();
        if matches!(step, TRANSFER | INSTALL) {
            let Some(report) = self.maintenance.package_report.as_ref() else {
                self.maintenance.steps_mut().mark(Outcome::Failure);
                self.log("Check the installed versions before continuing.".to_owned());
                self.mark_dirty();
                return;
            };
            for file in &self.apks {
                let Some(metadata) = file.metadata.as_ref().ok().filter(|metadata| {
                    metadata
                        .version_code
                        .is_some_and(|code| i64::try_from(code).is_ok())
                }) else {
                    self.maintenance.steps_mut().mark(Outcome::Failure);
                    self.log(format!(
                        "Cannot verify the package and versionCode of {}.",
                        file.name
                    ));
                    self.mark_dirty();
                    return;
                };
                if matches!(
                    report.status(file),
                    crate::apk::Installed::Missing | crate::apk::Installed::Different(_)
                ) {
                    work.push((
                        file.path.clone(),
                        metadata.package.clone(),
                        metadata.version_code,
                    ));
                }
            }
        }
        let password = self.settings.password.clone();
        self.next_install_request = self.next_install_request.wrapping_add(1);
        let request = self.next_install_request;
        let pending = PackageRequest::new(request, step);
        let cancelled = Arc::clone(&pending.cancelled);
        self.maintenance.install = Some(pending);
        self.mark_dirty();
        // The result is always reported, a panic included: the running adb
        // command has to finish before the next stage may start, and the
        // window does not close while a stage is running.
        self.sender.spawn(
            move |sender| {
                let mut log = |entry: String| sender.log(entry);
                let result = adb
                    .require_head_unit(&serial, &mut log)
                    .map_err(|error| HeadUnitError::Target(format!("{error:#}")))
                    .and_then(|()| {
                        install_stage(&adb, &serial, &password, step, &work, &cancelled, &mut log)
                            .map_err(|error| HeadUnitError::Operation(format!("{error:#}")))
                    });
                Event::InstallStage {
                    request,
                    step,
                    result,
                }
            },
            move |error| Event::InstallStage {
                request,
                step,
                result: Err(HeadUnitError::Operation(error)),
            },
        );
    }

    pub(super) fn finish_install_stage(
        &mut self,
        request: u64,
        step: usize,
        result: Result<InstallStageOutcome, HeadUnitError>,
    ) {
        let Some(active) = self.maintenance.install.as_ref() else {
            return;
        };
        if request != active.id {
            return;
        }
        let cancelled = active.cancelled.load(Ordering::Relaxed);
        let active_step = active.step;
        // The request is over as soon as its own answer arrives, even if the
        // step it was asked for has moved on: leaving it standing would keep
        // every later stage from starting.
        self.maintenance.install = None;
        if step != active_step {
            return;
        }
        if let Err(error) = &result {
            self.log(format!("Install stage failed: {error}"));
        }
        if !self.maintenance.mode.accepts_head_unit_results() {
            return;
        }
        if self.maintenance.steps().current() != Some(step) {
            return;
        }
        if matches!(step, TRANSFER | INSTALL)
            && matches!(&result, Ok(InstallStageOutcome::Cancelled) | Err(_))
        {
            self.log_text(
                "< Transferred APK copies may remain on the head unit after this interruption.",
                "< После прерывания на ГУ могли остаться копии переданных APK.",
            );
        }
        let from = self.maintenance.steps().fraction();
        let outcome = match result {
            // The installer check also reports whether the property already
            // reads false — then the unlock stage is skipped.
            Ok(InstallStageOutcome::AlreadyPresent) => Outcome::AlreadyPresent,
            Ok(InstallStageOutcome::Complete) => Outcome::Success,
            Ok(InstallStageOutcome::Cancelled) => {
                if matches!(step, TRANSFER | INSTALL) {
                    self.maintenance.package_report = None;
                    self.maintenance.steps_mut().recheck_install_inventory();
                }
                self.log_text(
                    "Stopped before completing the stage. Recheck installed apps before continuing.",
                    "Этап остановлен. Перед продолжением сверьте установленные приложения.",
                );
                self.reset_dialog_hits();
                self.start_motion(Motion::Step { from });
                return;
            }
            Err(error) => {
                if matches!(error, HeadUnitError::Target(_)) {
                    self.maintenance.steps_mut().rediscover_on_retry();
                }
                Outcome::Failure
            }
        };
        let changed = self.maintenance.steps_mut().mark(outcome);
        if !changed {
            return;
        }
        // A failed stage has just been explained by the line above; claiming it
        // finished as well would only muddy the log.
        if matches!(step, INSTALLER_CHECK | INSTALLER_PREPARE)
            && outcome == Outcome::AlreadyPresent
        {
            self.log_text(
                "The installer is already unlocked — the risky stages are skipped.",
                "Установщик уже разблокирован — рисковые этапы пропускаются.",
            );
        }
        if step == INSTALL && outcome == Outcome::Success {
            self.log_text(
                "Checking the installed versions independently.",
                "Проверяем установленные версии отдельно.",
            );
        } else if outcome != Outcome::Failure {
            self.log_text("Install stage finished.", "Этап установки завершён.");
        }
        self.maintenance.steps_mut().advance();
        self.reset_dialog_hits();
        self.start_motion(Motion::Step { from });
        if !cancelled {
            self.request_progress_check();
        }
    }

    pub(super) fn cancel_install_stage(&mut self) {
        // The request stays active until the running adb command returns, so
        // a second stage can never talk to the head unit in parallel.
        if let Some(request) = self.maintenance.install.as_ref() {
            if request.cancelled.swap(true, Ordering::Relaxed) {
                return;
            }
            self.log_text(
                "Installation stops after the current operation.",
                "Установка остановится после текущей операции.",
            );
            self.mark_dirty();
        }
    }

    pub(super) fn request_package_check(&mut self, step: usize) {
        if self.update_in_progress() {
            return;
        }
        if let Some(active) = &self.maintenance.package_request {
            // A cancelled check still holds the head unit until its worker
            // answers; the new one is started then instead of being lost.
            if active.cancelled.load(Ordering::Relaxed) && !self.maintenance.package_recheck {
                self.maintenance.package_recheck = true;
                self.log_text(
                    "< The previous check is still stopping; the new one starts as soon as it has.",
                    "< Предыдущая проверка ещё останавливается; новая начнётся сразу после неё.",
                );
                self.mark_dirty();
            }
            return;
        }
        if self.reading_apks {
            return;
        }
        let (Some(adb), Some(serial)) =
            (self.adb.as_ref(), self.maintenance.target_serial.as_ref())
        else {
            self.maintenance.package_report = None;
            self.maintenance.steps_mut().rediscover_on_retry();
            self.maintenance.steps_mut().mark(Outcome::Failure);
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
        // A cancelled check still answers, so the request is freed only once
        // nothing of it is left talking to the head unit.
        self.sender.spawn(
            move |sender| {
                let stopped = || {
                    Err(HeadUnitError::Operation(
                        "The package check was cancelled".to_owned(),
                    ))
                };
                if cancelled.load(Ordering::Relaxed) {
                    return Event::PackageVersions {
                        request,
                        result: stopped(),
                    };
                }
                let mut log = |entry| sender.log(entry);
                let target = adb.require_head_unit(&serial, &mut log);
                let result = match target {
                    _ if cancelled.load(Ordering::Relaxed) => stopped(),
                    Ok(()) => adb
                        .installed_versions(&serial, &password, &mut log)
                        .map_err(|error| HeadUnitError::Operation(format!("{error:#}"))),
                    Err(error) => Err(HeadUnitError::Target(format!("{error:#}"))),
                };
                Event::PackageVersions { request, result }
            },
            move |error| Event::PackageVersions {
                request,
                result: Err(HeadUnitError::Operation(error)),
            },
        );
    }

    pub(super) fn finish_package_check(
        &mut self,
        request: u64,
        result: Result<BTreeMap<String, u64>, HeadUnitError>,
    ) {
        let Some(active) = self.maintenance.package_request.as_ref() else {
            return;
        };
        if request != active.id {
            return;
        }
        let step = active.step;
        let cancelled = active.cancelled.load(Ordering::Relaxed);
        // As with an install stage, the answer retires the request it belongs
        // to whether or not the step is still waiting for it.
        self.maintenance.package_request = None;
        self.mark_dirty();
        // A cancelled check is only reporting that it has let go of the head
        // unit; whatever it read is no longer what anyone asked for, but a
        // check asked for meanwhile can start now.
        if cancelled {
            if std::mem::take(&mut self.maintenance.package_recheck) {
                self.request_progress_check();
            }
            return;
        }
        if self.maintenance.steps().current() != Some(step) {
            return;
        }
        if !self.maintenance.mode.accepts_head_unit_results() {
            return;
        }
        let from = self.maintenance.steps().fraction();
        let outcome = match result {
            Ok(versions) => {
                let report = PackageReport::compare(&self.apks, versions);
                let outcome = match (step, report.all_match()) {
                    (INVENTORY, true) => Outcome::AlreadyPresent,
                    // Android refuses an older version over a newer one, so
                    // transferring it would only end in a generic failure
                    // minutes later; the reason is known now.
                    (INVENTORY, false) if report.newer > 0 => Outcome::Failure,
                    (APP_CHECK, false) => Outcome::Failure,
                    _ => Outcome::Success,
                };
                self.log(format!(
                    "Package comparison: {} matching, {} missing, {} older on the head unit, {} newer on the head unit, {} unknown",
                    report.matched, report.missing, report.different, report.newer, report.unknown
                ));
                let english = self.settings.language == Language::English;
                let downgrades: Vec<String> = report
                    .downgrades(&self.apks)
                    .into_iter()
                    .map(|(file, package, version, installed)| if english {
                        format!(
                            "< {}: the head unit has {package} {installed}, newer than {version} in this file. Android does not install an older version over a newer one — choose a newer APK, or remove the app on the Installed page first.",
                            escape_log_field(file)
                        )
                    } else {
                        format!(
                            "< {}: на ГУ установлен {package} {installed}, новее версии {version} в этом файле. Android не ставит старую версию поверх новой — выберите APK новее или сначала удалите приложение на странице «Приложения на ГУ».",
                            escape_log_field(file)
                        )
                    })
                    .collect();
                for line in downgrades {
                    self.log(line);
                }
                self.maintenance.package_report = Some(report);
                outcome
            }
            Err(error) => {
                self.log(format!("Read installed packages: {error}"));
                self.maintenance.package_report = None;
                if matches!(error, HeadUnitError::Target(_)) {
                    self.maintenance.steps_mut().rediscover_on_retry();
                }
                Outcome::Failure
            }
        };
        if self.maintenance.steps_mut().mark(outcome) {
            self.reset_dialog_hits();
            self.start_motion(Motion::Step { from });
        }
    }

    pub(super) fn reset_package_steps(&mut self) {
        self.cancel_package_check();
        self.cancel_install_stage();
        self.maintenance.package_report = None;
        self.maintenance.steps_mut().reset_files();
    }

    pub(super) fn cancel_adb_check(&mut self) {
        if matches!(self.maintenance.adb, Some(AdbCheck::Checking { .. })) {
            unsafe { KillTimer(self.window, ADB_POLL_TIMER) };
            self.maintenance.adb = Some(AdbCheck::Cancelled);
            self.mark_dirty();
        }
    }
}
