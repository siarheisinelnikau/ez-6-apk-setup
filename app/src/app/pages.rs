//! Commands that belong to a single page: settings, the APK list, the
//! command log, and updates.

use super::*;

impl App {
    pub(super) fn edit_settings(&mut self) {
        self.save_pending = true;
        self.mark_dirty();
        if unsafe { SetTimer(self.window, SAVE_TIMER, 250, None) } == 0 {
            self.persist();
        }
    }

    pub(super) fn persist(&mut self) {
        unsafe { KillTimer(self.window, SAVE_TIMER) };
        self.save_pending = false;
        self.settings.vin = String::from_utf8_lossy(&self.vin_digits)
            .trim_end()
            .to_owned();
        self.settings_saved = match crate::model::save_settings(&self.settings) {
            Ok(()) => true,
            Err(error) => {
                self.log(format!("Could not save preferences: {error:#}"));
                false
            }
        };
        self.mark_dirty();
    }

    pub(super) fn show_clear_confirmation(&mut self, shown: bool) {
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

    pub(super) fn copy_logs(&mut self, write: impl FnOnce(HWND, &str) -> ClipboardWrite) {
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

    pub(super) fn try_copy_logs(&mut self, write: impl FnOnce(HWND, &str) -> ClipboardWrite) {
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

    /// Clicking one of the three codes puts it on the clipboard, so the code
    /// can be typed into the head unit instead of read off the screen digit by
    /// digit. Its box stays highlighted while the clipboard holds it.
    pub(super) fn copy_pin(
        &mut self,
        index: usize,
        write: impl FnOnce(HWND, &str) -> ClipboardWrite,
    ) {
        let Some((_, code)) = self.pins.items.get(index) else {
            return;
        };
        let code = code.clone();
        match write(self.window, &code) {
            ClipboardWrite::Copied => {
                self.copied_pin = Some(index);
                if !self.window.is_null() {
                    unsafe { SetTimer(self.window, PIN_COPY_TIMER, 2_200, None) };
                }
                self.log_text(
                    "Engineering menu code copied to the clipboard.",
                    "Код сервисного меню скопирован в буфер обмена.",
                );
            }
            ClipboardWrite::Busy => {
                self.log_text(
                    "Could not copy the code: the clipboard is busy.",
                    "Не удалось скопировать код: буфер обмена занят.",
                );
            }
            ClipboardWrite::Failed => {
                self.log_text("Could not copy the code.", "Не удалось скопировать код.");
            }
        }
        self.mark_dirty();
    }

    pub(super) fn set_code_length(&mut self, length: CodeLength) {
        if self.settings.code_length != length {
            self.settings.code_length = length;
            // The offered engineering menu code is cut to this length.
            self.refresh_pins(pin::china_date());
            self.edit_settings();
        }
    }

    pub(super) fn open_hu_settings(&mut self) {
        if self.scanning || self.opening_settings || self.update_in_progress() {
            return;
        }
        // Opening Settings enters the shell password after a reboot; two
        // password exchanges at once would race on the head unit.
        if self.head_unit_busy() {
            self.log_text(
                "< Wait for the head unit to finish the current operation, then open Settings.",
                "< Дождитесь, пока ГУ завершит текущую операцию, затем откройте настройки.",
            );
            self.mark_dirty();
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
        self.sender.spawn(
            move |sender| {
                let result = adb.open_settings(&serial, &password, &mut |entry| sender.log(entry));
                Event::DeviceSettings(result.map_err(|error| format!("{error:#}")))
            },
            |error| Event::DeviceSettings(Err(error)),
        );
    }

    pub(super) fn add_apks(&mut self, paths: Result<Vec<PathBuf>>) {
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
        // A file that brings the reader down is listed as unreadable, and the
        // rest of the selection is read as usual.
        self.sender.spawn(
            move |_| Event::ApkFiles(files.into_iter().map(read_apk_safely).collect()),
            |_| Event::ApkFiles(Vec::new()),
        );
    }

    pub(super) fn sync_apk_step(&mut self) {
        if self.maintenance.steps().current() != Some(APK_READ) {
            return;
        }
        let outcome = if self.apks.is_empty() || self.reading_apks {
            Outcome::Pending
        } else if self.apks.iter().all(|apk| apk.metadata.is_ok()) {
            Outcome::Success
        } else {
            Outcome::Failure
        };
        let from = self.maintenance.steps().fraction();
        if self.maintenance.mode.refresh_apk_check(outcome) {
            self.start_motion(Motion::Step { from });
        }
    }

    pub(super) fn check_update(&mut self) {
        if matches!(self.update, UpdateDisplay::Checking) || self.update_in_progress() {
            return;
        }
        self.update = UpdateDisplay::Checking;
        self.log_text("> Check for updates", "> Проверить обновления");
        self.sender.spawn(
            |_| Event::UpdateReady(updates::check().map_err(|error| format!("{error:#}"))),
            |error| Event::UpdateReady(Err(error)),
        );
    }

    /// Whether a worker is talking to the head unit right now.
    pub(super) fn head_unit_busy(&self) -> bool {
        self.maintenance.install.is_some()
            || self.maintenance.package_request.is_some()
            || self.opening_settings
            || matches!(
                self.removal.phase,
                crate::removal::Phase::Running { .. } | crate::removal::Phase::Loading
            )
    }

    /// Whether an update is being downloaded or is about to replace this
    /// process, which no new head unit command may outlive.
    pub(super) fn update_in_progress(&self) -> bool {
        self.update_restart.is_some()
            || matches!(
                self.update,
                UpdateDisplay::Downloading(_)
                    | UpdateDisplay::Cancelling
                    | UpdateDisplay::Restarting
            )
    }

    pub(super) fn install_update(&mut self) {
        if !matches!(
            self.update,
            UpdateDisplay::Available(_) | UpdateDisplay::InstallFailed
        ) {
            return;
        }
        // A finished download ends this process, and with it any command the
        // head unit is still running for us: an installation would be left
        // unverified, a removal without its cleanup.
        if self.head_unit_busy()
            || self.scanning
            || matches!(self.maintenance.adb, Some(AdbCheck::Checking { .. }))
        {
            self.log_text(
                "< Wait for the head unit to finish the current operation, then update.",
                "< Дождитесь, пока ГУ завершит текущую операцию, затем обновите.",
            );
            self.mark_dirty();
            return;
        }
        let Some(release) = self.release.clone() else {
            return;
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        self.update_cancel = Some(Arc::clone(&cancelled));
        self.update = UpdateDisplay::Downloading(0);
        self.log_text(
            "> Download and install update",
            "> Скачать и установить обновление",
        );
        self.sender.spawn(
            move |sender| {
                let result = updates::download(&release, &cancelled, |percent| {
                    sender.send(Event::UpdateProgress(percent));
                });
                Event::UpdateDone(result.map_err(|error| format!("{error:#}")))
            },
            |error| Event::UpdateDone(Err(error)),
        );
    }

    pub(super) fn finish_update_download(&mut self, result: Result<updates::StagedUpdate, String>) {
        self.update_cancel = None;
        if self.close_requested {
            // Drop prepared files before closing. A queued close never starts the helper.
            drop(result);
            self.update = UpdateDisplay::Blank;
            self.close();
            return;
        }
        let result = result.and_then(|staged| {
            if self.save_pending {
                self.persist();
                if !self.settings_saved {
                    return Err("Could not save preferences before restarting".to_owned());
                }
            }
            staged.start().map_err(|error| format!("{error:#}"))
        });
        match result {
            Ok(()) => {
                self.update = UpdateDisplay::Restarting;
                unsafe { PostQuitMessage(0) };
            }
            Err(error) => {
                self.update = UpdateDisplay::InstallFailed;
                self.log(format!("Update: {error}"));
            }
        }
    }

    pub(super) fn confirm_update_restart(&mut self) {
        let Some(restart) = self.update_restart.take() else {
            return;
        };
        if let Err(error) = restart.confirm() {
            self.log(format!("Update: {error:#}"));
            unsafe { PostQuitMessage(1) };
            return;
        }
        self.refresh_devices();
        if self.settings.check_on_startup {
            self.check_update();
        }
    }
}

/// Reads one selected file; a manifest that makes the reader panic is
/// reported as that file's error instead of ending the whole selection.
fn read_apk_safely(path: PathBuf) -> Apk {
    let fallback = path.clone();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Apk::from_path(path))).unwrap_or_else(
        |_| Apk {
            name: fallback
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            size: std::fs::metadata(&fallback).map_or(0, |file| file.len()),
            digest: None,
            metadata: Err("This file could not be read".to_owned()),
            path: fallback,
            bundle: None,
        },
    )
}
