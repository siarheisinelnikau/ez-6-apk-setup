//! Everything the app asks the head unit to do over ADB, run in a worker
//! thread so the window keeps drawing.

use super::*;
use crate::model::{HeadUnitError, InstallBlock, InstallStageOutcome};
use crate::unlock::Unlock;
pub(super) struct InstallFile {
    pub(super) path: PathBuf,
    pub(super) base_name: String,
    pub(super) package: String,
    pub(super) version: u64,
    pub(super) min_sdk: Option<u32>,
    pub(super) digest: [u8; 32],
    pub(super) splits: Vec<crate::apk::BundlePart>,
    pub(super) base_is_split_required: bool,
    pub(super) required_split_types: Option<String>,
}

/// Run a user-confirmed installation. A started ADB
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
            let needs_split_plan = work.iter().any(|apk| !apk.splits.is_empty());
            let (abis, density) = if needs_split_plan {
                (
                    adb.device_abilist(serial, log)?,
                    adb.device_density(serial, log)?,
                )
            } else {
                (Vec::new(), 0)
            };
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
                let selected: Vec<_> = crate::apk::select_splits(
                    apk.splits.iter(),
                    apk.base_is_split_required,
                    apk.required_split_types.as_deref(),
                    &abis,
                    density,
                )?
                .into_iter()
                .cloned()
                .collect();
                let visible = versions.get(&apk.package).copied();
                let install = needs_install(apk, visible, log)?;
                let splits_missing = !selected.is_empty()
                    && visible == Some(apk.version)
                    && !installed_splits_present(
                        &adb.package_paths(serial, &apk.package, log)?,
                        &selected,
                    );
                if install || splits_missing {
                    if visible.is_none() {
                        adb.require_owner_package_absent(serial, &apk.package, log)?;
                    }
                    candidates.push((apk, selected));
                }
            }
            if cancelled.load(Ordering::Acquire) {
                return Ok(Cancelled);
            }
            if candidates.is_empty() {
                return Ok(Complete);
            }
            if candidates.iter().any(|(apk, _)| apk.min_sdk.is_some()) {
                let sdk = adb.install_sdk(serial, log)?;
                for (apk, _) in &candidates {
                    if let Some(minimum) = apk.min_sdk {
                        ensure!(
                            sdk >= minimum,
                            "{} requires Android SDK {minimum}. The head unit reports SDK {sdk}. No APKs were sent",
                            apk.package
                        );
                    }
                }
            }
            let packages: Vec<_> = candidates
                .iter()
                .map(|(apk, _)| apk.package.as_str())
                .collect();
            if !adb.require_packages_outside_other_profiles(serial, &packages, cancelled, log)? {
                return Ok(Cancelled);
            }

            let mut files = Vec::new();
            for (apk, selected) in candidates {
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(Cancelled);
                }
                let Some(base) = crate::apk::InstallSnapshot::new_named(
                    &apk.path,
                    &apk.digest,
                    &apk.base_name,
                    cancelled,
                )
                .with_context(|| format!("Check selected APK for {}", apk.package))?
                else {
                    return Ok(Cancelled);
                };
                let mut splits = Vec::new();
                for part in selected {
                    let Some(snapshot) = crate::apk::InstallSnapshot::new_named(
                        &part.path,
                        &part.digest,
                        &part.name,
                        cancelled,
                    )
                    .with_context(|| format!("Check split {} for {}", part.name, apk.package))?
                    else {
                        return Ok(Cancelled);
                    };
                    splits.push((part, snapshot));
                }
                files.push((apk, base, splits));
            }
            for (apk, base, splits) in files {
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
                let selected: Vec<_> = splits.iter().map(|(part, _)| part.clone()).collect();
                if !needs_install(apk, version, log)?
                    && (selected.is_empty()
                        || installed_splits_present(
                            &adb.package_paths(serial, &apk.package, log)?,
                            &selected,
                        ))
                {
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
                if !needs_install(apk, version, log)?
                    && (selected.is_empty()
                        || installed_splits_present(
                            &adb.package_paths(serial, &apk.package, log)?,
                            &selected,
                        ))
                {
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
                if splits.is_empty() {
                    log(format!(
                        "< Ready to install {} version {}",
                        apk.package, apk.version
                    ));
                } else {
                    let names: Vec<_> = splits
                        .iter()
                        .map(|(part, _)| part.name.rsplit('/').next().unwrap_or(&part.name))
                        .collect();
                    log(format!(
                        "< Ready to install {} version {}: {} + {}",
                        apk.package,
                        apk.version,
                        apk.base_name,
                        names.join(", ")
                    ));
                }
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(Cancelled);
                }
                let result = if splits.is_empty() {
                    adb.install_apk(serial, &apk.package, base.path(), base.size, cancelled, log)
                } else {
                    let mut paths = vec![base.path()];
                    let mut total = base.size;
                    for (_, snapshot) in &splits {
                        paths.push(snapshot.path());
                        total += snapshot.size;
                    }
                    adb.install_apks(serial, &apk.package, &paths, total, cancelled, log)
                };
                if result
                    .as_ref()
                    .is_err_and(|error| error.is::<adb::InstallDispatchCancelled>())
                {
                    return Ok(Cancelled);
                }
                result.with_context(|| format!("Install {}", apk.package))?;
                if !selected.is_empty() {
                    let paths = adb.package_paths(serial, &apk.package, log)?;
                    let missing: Vec<_> = selected
                        .iter()
                        .map(|part| part.name.rsplit('/').next().unwrap_or(&part.name))
                        .filter(|name| !paths.iter().any(|path| path.ends_with(name)))
                        .collect();
                    ensure!(
                        missing.is_empty(),
                        "The installed package is missing one or more selected splits: {missing:?} from {paths:?}"
                    );
                }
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

fn installed_splits_present(paths: &[String], selected: &[crate::apk::BundlePart]) -> bool {
    let installed: std::collections::BTreeSet<&str> = paths
        .iter()
        .filter_map(|path| path.rsplit('/').next())
        .collect();
    selected.iter().all(|part| {
        let name = part.name.rsplit('/').next().unwrap_or(&part.name);
        installed.contains(name)
    })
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
        // The recovery step exists to wait for the head unit to come back. A
        // missing ADB device is the expected state there, not a reason to
        // reset the workflow to discovery.
        if self.maintenance.steps().current() == Some(RECONNECT)
            && !matches!(self.device, Device::Ready(_))
        {
            return;
        }
        let approved = self.maintenance.target_serial.as_deref();
        let same_device = approved.is_some_and(
            |approved| matches!(&self.device, Device::Ready(found) if found == approved),
        );
        if same_device {
            // The serial is the identity of the head unit, and a reconnection
            // proves the same serial again. The saved transport pin only moves
            // to the fresh connection instead of the whole approval being
            // wiped: one cable, one head unit, no recheck owed to the driver.
            if transport_id != self.maintenance.install_transport {
                self.maintenance.install_transport = transport_id;
                self.log_text(
                    "< The head unit answered on the same serial. The saved USB approval moved to the current connection.",
                    "< ГУ ответил на тот же серийный номер. Сохранённое подтверждение USB перенесено на текущее подключение.",
                );
            }
            return;
        }
        if approved.is_none() {
            return;
        }

        self.cancel_package_check();
        self.cancel_install_stage();
        self.maintenance.target_serial = None;
        self.maintenance.install_transport = None;
        self.maintenance.install_block = None;
        self.maintenance.package_report = None;
        self.maintenance.preparation = Preparation::new();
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

    /// Whether nothing else holds the window or the head unit: an update, a
    /// stage, a version check, a scan, the settings, a removal, or a dialog
    /// that is not the progress one.
    fn stage_slot_is_free(&self) -> bool {
        !(self.update_in_progress()
            || self.maintenance.install.is_some()
            || self.maintenance.package_request.is_some()
            || self.scanning
            || self.opening_settings
            || matches!(self.removal.phase, Phase::Running { .. } | Phase::Loading)
            || self.dialog != Some(Dialog::Progress)
            || !self.maintenance.mode.polls_the_head_unit())
    }

    /// Runs the confirmed pass of the preparation: iterations 2 and 3 of the
    /// card, one procedure, and the permission read again at the end. The
    /// step keeps the outcome of its check while the pass runs, so a failure
    /// here is reported by the head unit and not by the workflow.
    pub(super) fn start_preparation(&mut self) {
        self.start_preparation_with(false);
    }

    /// A restart-only retry from a clean policy: no planting, no property
    /// write, only the framework restart.
    pub(super) fn start_restart_only(&mut self) {
        if self.maintenance.steps().current() != Some(PREPARATION) {
            self.maintenance.steps_mut().focus_preparation();
        }
        self.start_preparation_with(true);
    }

    fn start_preparation_with(&mut self, force_restart_only: bool) {
        if !self.stage_slot_is_free() {
            return;
        }
        if self.maintenance.steps().current() != Some(PREPARATION) {
            return;
        }
        let policy = self.maintenance.preparation.policy;
        if force_restart_only {
            if !matches!(policy, Policy::Allowed | Policy::RestartRefused) {
                return;
            }
        } else if !self.maintenance.preparation.awaiting_confirmation() {
            return;
        }
        let (Some(adb), Some(serial)) = (self.adb.clone(), self.maintenance.target_serial.clone())
        else {
            self.maintenance
                .preparation
                .record_operations(Outcome::Failure, Outcome::Failure);
            self.maintenance.steps_mut().rediscover_on_retry();
            self.log_text(
                "No authorized ADB session for the preparation.",
                "Нет авторизованной ADB-сессии для подготовки.",
            );
            self.mark_dirty();
            return;
        };
        let approved_transport = self.maintenance.install_transport;
        let cleanup_only = policy == Policy::Residue;
        let restart_only = force_restart_only || policy == Policy::RestartRefused;
        self.next_install_request = self.next_install_request.wrapping_add(1);
        let request = self.next_install_request;
        let mut pending = PackageRequest::new(request, PREPARATION);
        pending.confirmed = true;
        self.maintenance.install = Some(pending);
        if restart_only {
            self.log_text(
                "> Restart-only retry entered: the policy is clean, only the framework restart is sent.",
                "> Вход в повторный перезапуск: политика чистая, отправляется только перезапуск framework.",
            );
        } else {
            self.log_text(
                "> Preparation entered: the firmware setting and the install policy.",
                "> Вход в подготовку: настройка прошивки и политика установки.",
            );
        }
        self.mark_dirty();
        self.sender.spawn(
            move |sender| {
                let mut log = |entry: String| sender.log(entry);
                let result = adb
                    .install_transport(&serial, &mut log)
                    .map_err(|error| HeadUnitError::Target(format!("{error:#}")))
                    .and_then(|transport| {
                        if approved_transport.is_some_and(|approved| approved != transport) {
                            return Err(HeadUnitError::Target(
                                "The approved USB connection changed. Recheck the head unit".into(),
                            ));
                        }
                        let answer = adb
                            .prepare_installer(
                                transport,
                                &serial,
                                cleanup_only,
                                restart_only,
                                &mut log,
                            )
                            .map_err(|error| {
                                // A pass whose verdict could not be read on
                                // the approved transport has not answered, and
                                // that is not the same as an answer of no.
                                match adb.install_transport(&serial, &mut log) {
                                    Ok(live) if live != transport => HeadUnitError::Target(
                                        "The approved USB connection changed. Recheck the head unit"
                                            .into(),
                                    ),
                                    _ => HeadUnitError::Operation(format!("{error:#}")),
                                }
                            })?;
                        Ok(answer)
                    });
                Event::Preparation { request, result }
            },
            move |error| Event::Preparation {
                request,
                result: Err(HeadUnitError::Operation(error)),
            },
        );
    }

    /// Reports what the preparation ended as, on the card that names both of
    /// its operations, and moves the workflow only on a verdict the head unit
    /// itself confirmed.
    pub(super) fn finish_preparation(
        &mut self,
        request: u64,
        result: Result<Unlock, HeadUnitError>,
    ) {
        let Some(active) = self.maintenance.install.as_ref() else {
            return;
        };
        if request != active.id {
            return;
        }
        self.maintenance.install = None;
        if self.maintenance.steps().current() != Some(PREPARATION) {
            return;
        }
        if !self.maintenance.mode.accepts_head_unit_results() {
            return;
        }
        let from = self.maintenance.steps().fraction();
        // The audit pair owns its strings: a blocked preparation names the
        // reason the head unit gave, and that line is the whole point of the
        // failure.
        let (outcome, audit): (Outcome, (String, String)) = match &result {
            Ok(Unlock::Unlocked) => (
                Outcome::Success,
                (
                    "< Preparation exited: the firmware allows installation over ADB. The policy is off, the payload was removed and its removal read back, so the head unit keeps nothing of the pass — it is safe to go on."
                        .to_owned(),
                    "< Выход из подготовки. Прошивка разрешает установку через ADB. Политика выключена, взведённая настройка снята и снятие прочитано обратно — на ГУ от прохода ничего не осталось, можно двигаться дальше."
                        .to_owned(),
                ),
            ),
            Ok(Unlock::Ready) => (
                Outcome::Success,
                (
                    "< Preparation exited: the firmware already allowed installation. Nothing was planted, so there is nothing to remove — it is safe to go on."
                        .to_owned(),
                    "< Выход из подготовки. Прошивка уже разрешала установку. Ничего не взводилось, убирать нечего — можно двигаться дальше."
                        .to_owned(),
                ),
            ),
            Ok(Unlock::Cleaned) => (
                Outcome::Success,
                (
                    "< Preparation exited: the firmware already allowed installation. The payload left by an earlier pass was removed and its removal read back — the head unit keeps nothing of it, so it is safe to go on."
                        .to_owned(),
                    "< Выход из подготовки. Прошивка уже разрешала установку. Взведённая прошлым проходом настройка снята и снятие прочитано обратно — на ГУ от неё ничего не осталось, можно двигаться дальше."
                        .to_owned(),
                ),
            ),
            Ok(Unlock::Foreign) => (
                Outcome::Failure,
                (
                    "< Preparation exited: the firmware setting holds a value this program did not write. It was left untouched."
                        .to_owned(),
                    "< Выход из подготовки. Настройка прошивки содержит значение, которое эта программа не записывала. Она оставлена без изменений."
                        .to_owned(),
                ),
            ),
            Ok(Unlock::PolicyChanged) => (
                Outcome::Failure,
                (
                    "< Preparation exited: the install policy changed while the cleanup was confirmed; nothing was written. Recheck permission."
                        .to_owned(),
                    "< Выход из подготовки. Политика установки изменилась, пока подтверждалась очистка; ничего не записано. Повторите проверку."
                        .to_owned(),
                ),
            ),
            Ok(Unlock::RestartRefused) => (
                Outcome::Failure,
                (
                    "< Preparation exited: the policy is off and the setting is clean, but the framework restart was refused. Try the restart again or restart the head unit manually."
                        .to_owned(),
                    "< Выход из подготовки. Политика выключена и настройка снята, но framework отказался перезапускаться. Повторите перезапуск или перезапустите ГУ вручную."
                        .to_owned(),
                ),
            ),
            Ok(Unlock::Restarted) => (
                Outcome::Success,
                (
                    "< Preparation exited: the policy is off and the setting is clean; the framework restart was sent."
                        .to_owned(),
                    "< Выход из подготовки. Политика выключена и настройка снята; перезапуск framework отправлен."
                        .to_owned(),
                ),
            ),
            Ok(Unlock::Blocked { reason, policy, .. }) => (
                Outcome::Failure,
                (
                    format!(
                        "< Preparation exited: the policy is {policy} and the head unit said — {reason}"
                    ),
                    format!(
                        "< Выход из подготовки. Политика: {policy}. ГУ сказал — {reason}"
                    ),
                ),
            ),
            Err(error) => (
                Outcome::Failure,
                (
                    format!("< Preparation exited: {error}"),
                    format!("< Выход из подготовки. {error}"),
                ),
            ),
        };
        // Each operation reports what happened to it. A pass that switched the
        // policy and then left the payload armed failed the setting, not the
        // policy, and the card has to say which one.
        let (android_settings, install_policy) = match &result {
            Ok(Unlock::Unlocked) => (Outcome::Success, Outcome::Success),
            Ok(Unlock::Cleaned) => (Outcome::Success, Outcome::Skipped),
            Ok(Unlock::Ready) => (Outcome::Skipped, Outcome::Skipped),
            Ok(Unlock::Restarted | Unlock::RestartRefused) => (Outcome::Success, Outcome::Success),
            Ok(Unlock::Foreign) | Ok(Unlock::PolicyChanged) => (Outcome::Skipped, Outcome::Skipped),
            Ok(Unlock::Blocked { armed, policy, .. }) => (
                if *armed {
                    Outcome::Failure
                } else {
                    Outcome::Success
                },
                if *policy {
                    Outcome::Success
                } else {
                    Outcome::Failure
                },
            ),
            Err(HeadUnitError::Target(_)) => (Outcome::Pending, Outcome::Pending),
            Err(_) => (Outcome::Failure, Outcome::Failure),
        };
        if outcome == Outcome::Success {
            // The check reported a fact that is no longer the fact on the
            // car: the block it found is gone. The policy is recorded before
            // the operations, because recording a policy resets what the two
            // operations owe.
            self.maintenance.install_block = None;
            self.maintenance.preparation.record_policy(Policy::Allowed);
        } else if matches!(&result, Ok(Unlock::Foreign)) {
            self.maintenance.preparation.record_policy(Policy::Foreign);
        } else if matches!(&result, Ok(Unlock::PolicyChanged)) {
            self.maintenance.preparation.record_policy(Policy::Changed);
        } else if matches!(&result, Ok(Unlock::RestartRefused)) {
            self.maintenance
                .preparation
                .record_policy(Policy::RestartRefused);
        } else if let Err(error) = &result {
            if matches!(error, HeadUnitError::Target(_)) {
                self.maintenance.steps_mut().rediscover_on_retry();
            }
        }
        self.maintenance
            .preparation
            .record_operations(android_settings, install_policy);
        self.log_text(&audit.0, &audit.1);
        // The step answers with its check's failure until this pass reports,
        // so its verdict replaces that outcome instead of joining it.
        let changed = self.maintenance.steps_mut().settle(outcome);
        if changed {
            self.maintenance.steps_mut().advance();
        }
        if matches!(&result, Ok(Unlock::Unlocked | Unlock::Restarted)) {
            // The restart is what drops USB and changes the ADB transport.
            // The recovery is owed again even if a previous check passed.
            self.maintenance.install_transport = None;
            self.maintenance.steps_mut().await_reconnect();
        }
        self.reset_dialog_hits();
        self.start_motion(Motion::Step { from });
        self.request_progress_check();
    }

    /// Runs one installation stage in a worker thread and logs its results.
    pub(super) fn start_install_stage(&mut self, step: usize) {
        if !self.stage_slot_is_free()
            || self.maintenance.steps().current() != Some(step)
            || self.maintenance.steps().outcome() != Outcome::Pending
        {
            return;
        }
        if !matches!(step, PREPARATION | INSTALL) {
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
                let Some(version) = metadata.version_code else {
                    self.maintenance.steps_mut().mark(Outcome::Failure);
                    self.log(format!(
                        "Cannot verify the package and versionCode of {}.",
                        file.name
                    ));
                    self.mark_dirty();
                    return;
                };
                let (path, base_name, digest, splits, base_is_split_required, required_split_types) =
                    if let Some(bundle) = &file.bundle {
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
                        let Some(digest) = file.digest else {
                            self.maintenance.steps_mut().mark(Outcome::Failure);
                            self.log(format!(
                                "Cannot verify the selected bytes of {}.",
                                file.name
                            ));
                            self.mark_dirty();
                            return;
                        };
                        (
                            file.path.clone(),
                            "selected.apk".to_owned(),
                            digest,
                            Vec::new(),
                            false,
                            None,
                        )
                    };
                if let Some(emulator) = &self.emulator {
                    if let Err(error) = emulator.track_apk(&path, &metadata.package, version) {
                        self.maintenance.steps_mut().mark(Outcome::Failure);
                        self.log(format!("Prepare emulator fixture: {error:#}"));
                        self.mark_dirty();
                        return;
                    }
                }
                work.push(InstallFile {
                    path,
                    base_name,
                    package: metadata.package.clone(),
                    version,
                    min_sdk: metadata.min_sdk,
                    digest,
                    splits,
                    base_is_split_required,
                    required_split_types,
                });
            }
        }
        let approved_transport = self.maintenance.install_transport;
        self.next_install_request = self.next_install_request.wrapping_add(1);
        let request = self.next_install_request;
        let mut pending = PackageRequest::new(request, step);
        if step == PREPARATION {
            pending.policy_attempt = Some(1);
        }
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
                "> Permission check entered (read-only).",
                "> Вход в проверку допуска (только чтение).",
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
                        if approved_transport.is_some_and(|approved| approved != transport) {
                            return Err(HeadUnitError::Target(
                                "The approved USB connection changed. Recheck the head unit".into(),
                            ));
                        }
                        let outcome = if step == PREPARATION {
                            adb.check_install_permission(
                                transport,
                                &cancelled,
                                |attempt| sender.send(Event::PolicyReadRetry { request, attempt }),
                                &mut log,
                            )
                        } else {
                            install_stage(
                                &adb, &serial, transport, step, &work, &cancelled, &mut log,
                            )
                        }
                        .map_err(|error| {
                            error.downcast_ref::<InstallBlock>().map_or_else(
                                || HeadUnitError::Operation(format!("{error:#}")),
                                |reason| HeadUnitError::InstallBlocked(*reason),
                            )
                        })?;
                        if step == PREPARATION
                            && outcome == InstallStageOutcome::Complete
                            && !cancelled.load(Ordering::Acquire)
                        {
                            require_approved_transport(&adb, &serial, transport, &mut log)
                                .map_err(|error| HeadUnitError::Target(format!("{error:#}")))?;
                            match adb
                                .setting_state(transport, &mut log)
                                .map_err(|error| HeadUnitError::Operation(format!("{error:#}")))?
                            {
                                crate::unlock::SettingState::Clean => {}
                                crate::unlock::SettingState::Ours => {
                                    return Err(HeadUnitError::InstallBlocked(
                                        InstallBlock::SettingArmed,
                                    ))
                                }
                                crate::unlock::SettingState::Foreign => {
                                    return Err(HeadUnitError::InstallBlocked(
                                        InstallBlock::SettingForeign,
                                    ))
                                }
                            }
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
        let result = if step == PREPARATION
            && cancelled
            && !matches!(&result, Err(HeadUnitError::Target(_)))
        {
            Ok(InstallStageOutcome::Cancelled)
        } else {
            result
        };
        if step == PREPARATION {
            // The first iteration of the preparation: what the firmware and
            // the active user said. The audit pair goes to the log, and the
            // same answer goes to the card that names it.
            let (policy, en, ru) = match &result {
                Ok(InstallStageOutcome::Complete) => (
                    Policy::Allowed,
                    "< Permission check exited: ADB allowed, nothing to prepare.",
                    "< Выход из проверки допуска. ADB разрешён, готовить нечего.",
                ),
                Ok(InstallStageOutcome::Cancelled) => (
                    Policy::Unread,
                    "< Permission check exited: cancelled. No system settings changed.",
                    "< Выход из проверки допуска. Отменено. Настройки не менялись.",
                ),
                Err(HeadUnitError::InstallBlocked(InstallBlock::FirmwareDenied)) => (
                    Policy::Blocked,
                    "< Permission check exited: firmware denied ADB. The two operations are owed.",
                    "< Выход из проверки допуска. Прошивка запретила установку. Две операции ждут подтверждения.",
                ),
                Err(HeadUnitError::InstallBlocked(InstallBlock::UserUnavailable)) => (
                    Policy::UserUnavailable,
                    "< Permission check exited: no authorized shell or user 0.",
                    "< Выход из проверки допуска. Нет авторизованной оболочки или пользователя 0.",
                ),
                Err(HeadUnitError::InstallBlocked(InstallBlock::PolicyUnknown)) => (
                    Policy::Unconfirmed,
                    "< Permission check exited: access unconfirmed. No system settings changed.",
                    "< Выход из проверки допуска. Допуск не подтверждён. Настройки не менялись.",
                ),
                Err(HeadUnitError::InstallBlocked(InstallBlock::SettingArmed)) => (
                    Policy::Residue,
                    "< Permission check exited: installation is allowed, but a setting is still armed. Cleanup is owed.",
                    "< Выход из проверки допуска. Установка разрешена, но настройка всё ещё взведена. Нужна очистка.",
                ),
                Err(HeadUnitError::InstallBlocked(InstallBlock::SettingForeign)) => (
                    Policy::Foreign,
                    "< Permission check exited: the firmware setting holds a value this program did not write. It was left untouched.",
                    "< Выход из проверки допуска. Настройка прошивки содержит значение, которое эта программа не записывала. Она оставлена без изменений.",
                ),
                Err(_) => (
                    Policy::Unread,
                    "< Permission check exited: no answer from the head unit.",
                    "< Выход из проверки допуска. Нет ответа от ГУ.",
                ),
            };
            if !matches!(result, Ok(InstallStageOutcome::Cancelled)) {
                self.maintenance.preparation.record_policy(policy);
            }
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
            if request.step == PREPARATION {
                // The preparation is atomic for the operator: the pass is
                // already on the car and the head unit is asked through to its
                // verdict, so the stop lands after it.
                self.log_text(
                    "The preparation runs to its verdict; the stop lands after it.",
                    "Подготовка дойдёт до вердикта; остановка подействует после неё.",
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
                    Ok(transport)
                        if step == APP_CHECK
                            && approved_transport.is_some_and(|approved| approved != transport) =>
                    {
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
