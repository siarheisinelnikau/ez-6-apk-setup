//! Everything the app asks the head unit to do over ADB, run in a worker
//! thread so the window keeps drawing.

use super::*;
use crate::model::{HeadUnitError, InstallBlock, InstallStageOutcome};
pub(super) struct InstallFile {
    pub(super) path: PathBuf,
    pub(super) package: String,
    pub(super) version: u64,
    pub(super) min_sdk: Option<u32>,
    pub(super) digest: [u8; 32],
}

/// Run the policy check or a user-confirmed installation. A started ADB
/// install may finish on the device even if the host loses its answer.
pub(super) fn install_stage(
    adb: &adb::Adb,
    serial: &str,
    transport: u64,
    step: usize,
    work: &[InstallFile],
    cancelled: &AtomicBool,
    log: &mut impl FnMut(String),
) -> anyhow::Result<InstallStageOutcome> {
    use InstallStageOutcome::{Cancelled, Complete};
    if cancelled.load(Ordering::Relaxed) {
        return Ok(Cancelled);
    }
    match step {
        INSTALLER_CHECK => {
            adb.install_ready(transport, log)?;
            Ok(Complete)
        }
        INSTALL => {
            ensure!(
                !work.is_empty(),
                "No verified APKs were selected for installation"
            );
            require_approved_transport(adb, serial, transport, log)?;
            if cancelled.load(Ordering::Acquire) {
                return Ok(Cancelled);
            }
            let versions = adb.installed_versions(serial, log)?;
            if cancelled.load(Ordering::Acquire) {
                return Ok(Cancelled);
            }
            let system = adb.system_packages(serial, log)?;
            // Validate the entire selection before issuing the first install.
            let mut candidates = Vec::new();
            for apk in work {
                if cancelled.load(Ordering::Acquire) {
                    return Ok(Cancelled);
                }
                ensure!(
                    !system.contains_key(&apk.package),
                    "{} is a system package. Installation stopped before sending any APK",
                    apk.package
                );
                let visible = versions.get(&apk.package).copied();
                if needs_install(apk, visible, log)? {
                    if visible.is_none() {
                        adb.require_owner_package_absent(serial, &apk.package, log)?;
                    }
                    candidates.push(apk);
                }
            }
            if cancelled.load(Ordering::Acquire) {
                return Ok(Cancelled);
            }
            if candidates.is_empty() {
                return Ok(Complete);
            }
            if candidates.iter().any(|apk| apk.min_sdk.is_some()) {
                let sdk = adb.install_sdk(serial, log)?;
                for apk in &candidates {
                    if let Some(minimum) = apk.min_sdk {
                        ensure!(
                            sdk >= minimum,
                            "{} requires Android SDK {minimum}. The head unit reports SDK {sdk}. No APKs were sent",
                            apk.package
                        );
                    }
                }
            }
            let packages: Vec<_> = candidates.iter().map(|apk| apk.package.as_str()).collect();
            if !adb.require_packages_outside_other_profiles(serial, &packages, cancelled, log)? {
                return Ok(Cancelled);
            }

            let mut files = Vec::new();
            for apk in candidates {
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(Cancelled);
                }
                let Some(snapshot) =
                    crate::apk::InstallSnapshot::new(&apk.path, &apk.digest, cancelled)
                        .with_context(|| format!("Check selected APK for {}", apk.package))?
                else {
                    return Ok(Cancelled);
                };
                files.push((apk, snapshot));
            }
            for (apk, snapshot) in files {
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(Cancelled);
                }
                require_approved_transport(adb, serial, transport, log)?;
                if cancelled.load(Ordering::Acquire) {
                    return Ok(Cancelled);
                }
                let version = adb.installed_version(serial, &apk.package, log)?;
                if cancelled.load(Ordering::Acquire) {
                    return Ok(Cancelled);
                }
                if !needs_install(apk, version, log)? {
                    continue;
                }
                if !adb.require_packages_outside_other_profiles(
                    serial,
                    &[&apk.package],
                    cancelled,
                    log,
                )? {
                    return Ok(Cancelled);
                }
                adb.install_ready(transport, log)?;
                if cancelled.load(Ordering::Acquire) {
                    return Ok(Cancelled);
                }
                let version = adb.installed_version(serial, &apk.package, log)?;
                if cancelled.load(Ordering::Acquire) {
                    return Ok(Cancelled);
                }
                if !needs_install(apk, version, log)? {
                    continue;
                }
                // Only an ordinary miss needs the expanded owner inventory.
                if version.is_none() {
                    adb.require_owner_package_absent(serial, &apk.package, log)?;
                    if cancelled.load(Ordering::Acquire) {
                        return Ok(Cancelled);
                    }
                }
                require_approved_transport(adb, serial, transport, log)?;
                if cancelled.load(Ordering::Acquire) {
                    return Ok(Cancelled);
                }
                // The exact package and USB checks also take time. Read the
                // current policy and Android user again at the write boundary.
                adb.install_ready(transport, log)?;
                if cancelled.load(Ordering::Acquire) {
                    return Ok(Cancelled);
                }
                adb.confirm_transport_serial(serial, transport, log)?;
                log(format!(
                    "< Ready to install {} version {}",
                    apk.package, apk.version
                ));
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(Cancelled);
                }
                let result = adb.install_apk(
                    serial,
                    &apk.package,
                    snapshot.path(),
                    snapshot.size,
                    cancelled,
                    log,
                );
                if result
                    .as_ref()
                    .is_err_and(|error| error.is::<adb::InstallDispatchCancelled>())
                {
                    return Ok(Cancelled);
                }
                result.with_context(|| format!("Install {}", apk.package))?;
            }
            Ok(Complete)
        }
        other => bail!("Step {other} has no installation stage to run"),
    }
}

fn require_approved_transport(
    adb: &adb::Adb,
    serial: &str,
    transport: u64,
    log: &mut impl FnMut(String),
) -> anyhow::Result<()> {
    ensure!(
        adb.install_transport(serial, log)? == transport,
        "The approved USB connection changed. Recheck the head unit"
    );
    Ok(())
}

fn needs_install(
    apk: &InstallFile,
    installed_version: Option<u64>,
    log: &mut impl FnMut(String),
) -> anyhow::Result<bool> {
    match installed_version {
        Some(version) if version == apk.version => {
            log(format!(
                "< {} version {} is already present",
                apk.package, apk.version
            ));
            Ok(false)
        }
        Some(version) if version > apk.version => {
            bail!(
                "{} now has a newer version ({version}). Recheck installed apps",
                apk.package
            );
        }
        _ => Ok(true),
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
                let scan = adb.map_or(Ok(Device::Unavailable.into()), |adb| {
                    adb.device_scan(&mut log)
                });
                Event::DeviceScan(scan.map_err(|error| format!("{error:#}")))
            },
            |error| Event::DeviceScan(Err(error)),
        );
    }

    pub(super) fn invalidate_changed_install_target(&mut self, transport_id: Option<u64>) {
        let changed = self
            .maintenance
            .target_serial
            .as_ref()
            .is_some_and(|approved| {
                !matches!(&self.device, Device::Ready(found) if found == approved)
                    || self
                        .maintenance
                        .install_transport
                        .is_some_and(|id| transport_id != Some(id))
            });
        if !changed {
            return;
        }

        self.cancel_package_check();
        self.cancel_install_stage();
        self.maintenance.target_serial = None;
        self.maintenance.install_transport = None;
        self.maintenance.install_block = None;
        self.maintenance.package_report = None;
        if matches!(self.maintenance.adb, Some(AdbCheck::Checked { .. })) {
            self.maintenance.adb = None;
        }
        self.maintenance.steps_mut().reset_target();
        self.inspected_step = None;
        self.reset_dialog_hits();
        self.mark_dirty();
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
            || self.scanning
            || self.opening_settings
            || matches!(self.removal.phase, Phase::Running { .. } | Phase::Loading)
            || self.dialog != Some(Dialog::Progress)
            || !self.maintenance.mode.polls_the_head_unit()
            || self.maintenance.steps().current() != Some(step)
            || self.maintenance.steps().outcome() != Outcome::Pending
        {
            return;
        }
        if !matches!(step, INSTALLER_CHECK | INSTALL) {
            return;
        }
        self.maintenance.install_block = None;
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
        if step == INSTALL {
            if self.maintenance.package_report.is_none() {
                self.maintenance.steps_mut().mark(Outcome::Failure);
                self.log("Check the installed versions before continuing.".to_owned());
                self.mark_dirty();
                return;
            }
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
                let (Some(version), Some(digest)) = (metadata.version_code, file.digest) else {
                    self.maintenance.steps_mut().mark(Outcome::Failure);
                    self.log(format!(
                        "Cannot verify the selected bytes of {}.",
                        file.name
                    ));
                    self.mark_dirty();
                    return;
                };
                if let Some(emulator) = &self.emulator {
                    if let Err(error) = emulator.track_apk(&file.path, &metadata.package, version) {
                        self.maintenance.steps_mut().mark(Outcome::Failure);
                        self.log(format!("Prepare emulator fixture: {error:#}"));
                        self.mark_dirty();
                        return;
                    }
                }
                work.push(InstallFile {
                    path: file.path.clone(),
                    package: metadata.package.clone(),
                    version,
                    min_sdk: metadata.min_sdk,
                    digest,
                });
            }
        }
        let approved_transport = self.maintenance.install_transport;
        self.next_install_request = self.next_install_request.wrapping_add(1);
        let request = self.next_install_request;
        let pending = PackageRequest::new(request, step);
        let cancelled = Arc::clone(&pending.cancelled);
        self.maintenance.install = Some(pending);
        if step == INSTALL {
            self.log_text(
                "Install stage: installing the selected APKs…",
                "Этап установки: устанавливаем выбранные APK…",
            );
            // The approved batch may change the head unit as soon as the worker
            // starts. Expose versions again only after a new inventory.
            self.maintenance.package_report = None;
        } else {
            self.log_text(
                "> Risk check entered (read-only).",
                "> Вход в проверку зоны риска (только чтение).",
            );
        }
        self.mark_dirty();
        // The result is always reported, a panic included: the running adb
        // command has to finish before the next stage may start, and the
        // window does not close while a stage is running.
        self.sender.spawn(
            move |sender| {
                let mut log = |entry: String| sender.log(entry);
                let result = adb
                    .install_transport(&serial, &mut log)
                    .map_err(|error| HeadUnitError::Target(format!("{error:#}")))
                    .and_then(|transport| {
                        if approved_transport != Some(transport) {
                            return Err(HeadUnitError::Target(
                                "The approved USB connection changed. Recheck the head unit".into(),
                            ));
                        }
                        let outcome = install_stage(
                            &adb, &serial, transport, step, &work, &cancelled, &mut log,
                        )
                        .map_err(|error| {
                            error.downcast_ref::<InstallBlock>().map_or_else(
                                || HeadUnitError::Operation(format!("{error:#}")),
                                |reason| HeadUnitError::InstallBlocked(*reason),
                            )
                        })?;
                        if step == INSTALLER_CHECK
                            && outcome == InstallStageOutcome::Complete
                            && !cancelled.load(Ordering::Acquire)
                        {
                            require_approved_transport(&adb, &serial, transport, &mut log)
                                .map_err(|error| HeadUnitError::Target(format!("{error:#}")))?;
                        }
                        Ok(outcome)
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
        let result = if step == INSTALLER_CHECK
            && cancelled
            && !matches!(&result, Err(HeadUnitError::Target(_)))
        {
            Ok(InstallStageOutcome::Cancelled)
        } else {
            result
        };
        if step == INSTALLER_CHECK {
            let (en, ru) = match &result {
                Ok(InstallStageOutcome::Complete) => (
                    "< Risk check exited: ADB allowed. System preparation skipped.",
                    "< Выход из проверки зоны риска. Допуск есть, подготовка пропущена.",
                ),
                Ok(InstallStageOutcome::Cancelled) => (
                    "< Risk check exited: cancelled. No system changes.",
                    "< Выход из проверки зоны риска. Отменено, изменений системы нет.",
                ),
                Err(HeadUnitError::InstallBlocked(InstallBlock::FirmwareDenied)) => (
                    "< Risk check exited: firmware denied ADB. No system changes.",
                    "< Выход из проверки зоны риска. Прошивка запретила установку. Система не менялась.",
                ),
                Err(_) => (
                    "< Risk check exited: access unconfirmed. No system changes.",
                    "< Выход из проверки зоны риска. Допуск не подтверждён. Система не менялась.",
                ),
            };
            self.log_text(en, ru);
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
        let from = self.maintenance.steps().fraction();
        let outcome = match result {
            Ok(InstallStageOutcome::Complete) => Outcome::Success,
            Ok(InstallStageOutcome::Cancelled) => {
                if step == INSTALL {
                    self.maintenance.package_report = None;
                    self.maintenance.steps_mut().recheck_install_inventory();
                    self.log_text(
                        "Stopped before completing the stage. Recheck installed apps before continuing.",
                        "Этап остановлен. Перед продолжением сверьте установленные приложения.",
                    );
                }
                self.reset_dialog_hits();
                self.start_motion(Motion::Step { from });
                return;
            }
            Err(error) => {
                if let HeadUnitError::InstallBlocked(reason) = error {
                    self.maintenance.install_block = Some(reason);
                }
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
        if step == INSTALL && outcome == Outcome::Success {
            self.log_text(
                "The installed versions still need independent verification.",
                "Версии на ГУ ещё нужно сверить отдельно.",
            );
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
            if request.cancelled.swap(true, Ordering::AcqRel) {
                return;
            }
            if request.step == INSTALLER_CHECK {
                self.log_text(
                    "Stopping the policy check…",
                    "Останавливаем проверку допуска…",
                );
            } else {
                self.log_text(
                    "Installation stops after the current operation.",
                    "Установка остановится после текущей операции.",
                );
            }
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
        let approved_transport = self.maintenance.install_transport;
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
                let target = adb.install_transport(&serial, &mut log);
                let result = match target {
                    _ if cancelled.load(Ordering::Relaxed) => stopped(),
                    Ok(transport) if step == APP_CHECK && approved_transport != Some(transport) => {
                        Err(HeadUnitError::Target(
                            "The USB connection changed before verification. Recheck the head unit"
                                .into(),
                        ))
                    }
                    Ok(transport) => adb
                        .installed_versions(&serial, &mut log)
                        .map_err(|error| HeadUnitError::Operation(format!("{error:#}")))
                        .and_then(|versions| {
                            if cancelled.load(Ordering::Acquire) {
                                return stopped();
                            }
                            let confirmed = adb
                                .install_transport(&serial, &mut log)
                                .map_err(|error| HeadUnitError::Target(format!("{error:#}")))?;
                            if confirmed != transport {
                                return Err(HeadUnitError::Target(
                                    "The USB connection changed while reading installed versions. Recheck the head unit".into(),
                                ));
                            }
                            Ok((transport, versions))
                        }),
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
        result: Result<(u64, BTreeMap<String, u64>), HeadUnitError>,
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
            Ok((transport, versions)) => {
                self.maintenance.install_transport = Some(transport);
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
                            "< {}: the head unit has {package} {installed}, newer than {version} in this file. Choose an APK with a matching or newer version.",
                            escape_log_field(file)
                        )
                    } else {
                        format!(
                            "< {}: на ГУ установлен {package} {installed}, новее версии {version} в этом файле. Выберите APK той же или более новой версии.",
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
        self.maintenance.install_transport = None;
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
