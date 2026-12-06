//! What a click or a key means: navigation, dialogs, and the workflow
//! commands the progress dialog sends.

use super::*;

impl App {
    pub(super) fn close(&mut self) {
        if let Some(cancel) = &self.update_cancel {
            if !self.close_requested {
                self.close_requested = true;
                cancel.store(true, Ordering::Release);
                self.update = UpdateDisplay::Cancelling;
                self.log_text(
                    "< Cancelling the update before closing.",
                    "< Отмена обновления перед закрытием.",
                );
                self.mark_dirty();
            }
            return;
        }
        if matches!(self.update, UpdateDisplay::Restarting) {
            return;
        }
        if self.cancel_removal() || self.maintenance.install.is_some() {
            // The head unit is still answering a command that would be wrong
            // to walk away from, so the click becomes an instruction to close
            // once the operation reports back.
            self.close_requested = true;
            self.cancel_install_stage();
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

    /// Closes the window that the operator already asked to close, once
    /// nothing is left running on the head unit.
    pub(super) fn close_once_idle(&mut self) {
        if self.close_requested
            && !self.update_in_progress()
            && self.maintenance.install.is_none()
            && !matches!(self.removal.phase, Phase::Running { .. })
        {
            self.close();
        }
    }

    pub(super) fn navigate(&mut self, page: Page) {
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

    pub(super) fn perform(&mut self, action: Action) {
        match action {
            Action::Close => return self.close(),
            Action::ScrollLogs(delta) => return self.scroll_logs(delta),
            Action::CopyLogs => return self.copy_logs(write_clipboard_text),
            Action::CopyPin(index) => return self.copy_pin(index, write_clipboard_text),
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
            Action::StartupSplash => {
                self.settings.show_splash_on_launch = !self.settings.show_splash_on_launch;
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
                let name = self.apks.remove(index).name.clone();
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

    pub(super) fn reset_dialog_hits(&mut self) {
        self.focus = None;
        self.hot = None;
        self.pressed = None;
        self.hits.clear();
    }

    pub(super) fn open_dialog(&mut self, dialog: Dialog) {
        self.end_pointer_drag(true);
        self.dialog = Some(dialog);
        self.inspected_step = None;
        self.reset_dialog_hits();
        self.start_motion(Motion::Entrance);
        // A pending installation stage on an opened dialog is one the operator
        // stopped by closing it: looking at the steps again must not install
        // anything, so the stage waits for its own button.
        let stopped_installation = self
            .maintenance
            .steps()
            .current_step()
            .is_some_and(|step| step.is_performed_live());
        if dialog == Dialog::Progress && !stopped_installation {
            self.request_progress_check();
        }
    }

    pub(super) fn close_dialog(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        self.stop_motion();
        self.inspected_step = None;
        self.reset_dialog_hits();
        if self.launch.closes_when_the_dialog_closes() {
            self.close();
            return;
        }
        match dialog {
            Dialog::Progress => {
                self.cancel_adb_check();
                self.cancel_package_check();
                self.cancel_install_stage();
                self.focus = Some(Action::OpenProgress);
                self.start_motion(Motion::Step {
                    from: self.maintenance.steps().fraction(),
                });
            }
        }
    }

    pub(super) fn progress_action(&mut self, action: Action) {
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
        if self.maintenance.mode.offers_navigation() && action == Action::EnterVin {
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
        if self.maintenance.mode.offers_navigation() && action == Action::OpenApkList {
            self.close_dialog();
            self.focus = Some(Action::AddApks);
            self.mark_dirty();
            return;
        }
        let changed = match action {
            #[cfg(debug_assertions)]
            Action::ProgressMode if self.launch.offers_the_demo_toggle() => {
                self.cancel_adb_check();
                self.cancel_package_check();
                self.cancel_install_stage();
                let vin_ready = self.vin_ready();
                let adb_available = self.adb.is_some();
                self.maintenance.mode = self.maintenance.mode.toggled(vin_ready, adb_available);
                self.maintenance.adb = None;
                self.maintenance.target_serial = None;
                self.maintenance.install_transport = None;
                self.maintenance.install_block = None;
                self.maintenance.package_report = None;
                self.maintenance.preparation = crate::maintenance::Preparation::new();
                true
            }
            Action::CheckProgressAdb => {
                if matches!(self.maintenance.adb, Some(AdbCheck::Cancelled)) {
                    self.maintenance.adb = None;
                }
                self.request_progress_check();
                false
            }
            Action::InstallApks => {
                if self.inspected_step.is_none_or(|step| step == INSTALL) {
                    self.start_install_stage(INSTALL);
                }
                false
            }
            // The whole preparation is confirmed here: one click writes both
            // of its operations, and only from the card that names them.
            Action::PrepareHeadUnit => {
                if self.inspected_step.is_none_or(|step| step == PREPARATION) {
                    self.start_preparation();
                }
                false
            }
            Action::RestartZygote => {
                if self.inspected_step.is_none_or(|step| step == PREPARATION) {
                    self.start_restart_only();
                }
                false
            }
            Action::CancelProgressCheck => {
                self.cancel_adb_check();
                self.cancel_package_check();
                self.cancel_install_stage();
                false
            }
            Action::ProgressShowSummary => {
                self.cancel_package_check();
                self.maintenance.mode.show_summary()
            }
            Action::ProgressResult(outcome) => match self.maintenance.mode.choose(outcome) {
                Some(step) => {
                    self.log_step_result(step, outcome);
                    true
                }
                None => false,
            },
            Action::ProgressRetry => {
                let changed = self.maintenance.steps_mut().retry();
                if let Some(step) = self.maintenance.steps().current().filter(|_| changed) {
                    if step == DISCOVERY && self.maintenance.mode.is_live() {
                        self.maintenance.target_serial = None;
                        self.maintenance.install_transport = None;
                        self.maintenance.package_report = None;
                    }
                    let title = self.step_title(step);
                    let message = if self.settings.language == Language::English {
                        format!("Retry from {title}")
                    } else {
                        format!("Повтор с этапа «{title}»")
                    };
                    self.log(message);
                }
                changed
            }
            Action::ProgressNext => self.maintenance.steps_mut().advance(),
            Action::ProgressReset if self.maintenance.steps().outcome() == Outcome::Denied => {
                self.maintenance.steps_mut().review_packages_after_denial()
            }
            Action::ProgressReset if self.maintenance.steps().current().is_none() => {
                self.maintenance
                    .mode
                    .restart(self.vin_ready(), self.adb.is_some());
                self.maintenance.target_serial = None;
                self.maintenance.install_transport = None;
                self.maintenance.package_report = None;
                true
            }
            _ => false,
        };
        if changed {
            if self.maintenance.mode.is_live()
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

    pub(super) fn request_progress_check(&mut self) {
        if self.window.is_null()
            || self.dialog != Some(Dialog::Progress)
            || !self.maintenance.mode.polls_the_head_unit()
            || self.opening_settings
            || self.scanning
            || matches!(self.maintenance.adb, Some(AdbCheck::Cancelled))
            || self.maintenance.install.is_some()
            || matches!(self.removal.phase, Phase::Running { .. } | Phase::Loading)
            || self.update_in_progress()
            || self.maintenance.steps().outcome() != Outcome::Pending
        {
            return;
        }
        let Some(step) = self.maintenance.steps().current() else {
            return;
        };
        if step == SUMMARY {
            self.maintenance.steps_mut().mark(Outcome::Success);
            self.mark_dirty();
            return;
        }
        if matches!(step, INVENTORY | APP_CHECK) {
            self.request_package_check(step);
            return;
        }
        if step == PREPARATION {
            self.start_install_stage(step);
            return;
        }
        if !self
            .maintenance
            .steps()
            .current_step()
            .is_some_and(|step| step.reads_the_head_unit())
            || matches!(self.maintenance.adb, Some(AdbCheck::Checking { .. }))
        {
            return;
        }
        if self.adb.is_some() {
            self.maintenance.steps_mut().record_adb_client(true);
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
}

#[cfg(test)]
mod update_tests {
    use super::*;

    #[test]
    fn closing_during_download_waits_for_the_cancelled_worker() {
        let mut app = App::new(null_mut(), Settings::default());
        let cancelled = Arc::new(AtomicBool::new(false));
        app.update_cancel = Some(Arc::clone(&cancelled));
        app.update = UpdateDisplay::Downloading(50);
        app.close();
        assert!(app.close_requested);
        assert!(cancelled.load(Ordering::Acquire));
        assert!(matches!(app.update, UpdateDisplay::Cancelling));

        app.apply(Event::UpdateProgress(75));
        assert!(matches!(app.update, UpdateDisplay::Cancelling));
        app.apply(Event::UpdateDone(Err("Cancelled".to_owned())));
        assert!(app.update_cancel.is_none());
        assert!(matches!(app.update, UpdateDisplay::Blank));
    }

    #[test]
    fn update_gate_refuses_new_head_unit_commands() {
        let mut app = App::new(null_mut(), Settings::default());
        app.update = UpdateDisplay::Downloading(1);
        app.open_hu_settings();
        app.refresh_devices();
        app.refresh_removal();
        assert!(!app.opening_settings && !app.scanning);
        assert!(matches!(app.removal.phase, Phase::Idle));
    }
}
