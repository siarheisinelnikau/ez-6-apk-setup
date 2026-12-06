//! The page that lists the applications on the head unit and removes the
//! selected ones: what a click starts, what a worker thread reports back,
//! and when the list has to be read again.

use super::{Action, App, Device, Event, Page};
use crate::{
    removal::{self, Notice, Phase, Stage},
    ui,
};
use std::os::windows::ffi::OsStrExt;
use std::ptr::null;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

impl App {
    pub(super) fn refresh_removal(&mut self) {
        if !matches!(self.removal.phase, Phase::Idle)
            || self.scanning
            || self.update_in_progress()
            || !self.launch.scans_installed_packages()
        {
            return;
        }
        self.removal.clear_inventory();
        self.removal.notice = None;
        self.reset_dialog_hits();
        // Reading the list enters the shell password after a reboot, which
        // must not race a check or an installation doing the same.
        if self.maintenance.install.is_some()
            || self.maintenance.package_request.is_some()
            || self.opening_settings
        {
            if !self.removal_deferred {
                self.removal_deferred = true;
                self.log_text(
                    "< The applications are read once the head unit finishes the current operation.",
                    "< Список приложений прочитаем, когда ГУ завершит текущую операцию.",
                );
            }
            self.mark_dirty();
            return;
        }
        let (Some(adb), Device::Ready(serial)) = (self.adb.clone(), &self.device) else {
            self.refresh_devices();
            self.mark_dirty();
            return;
        };
        let serial = serial.clone();
        let password = self.settings.password.clone();
        self.removal.phase = Phase::Loading;
        self.mark_dirty();
        self.sender.spawn(
            move |sender| {
                let mut log = |line| sender.log(line);
                // After a head unit reboot every shell command answers with a
                // password prompt until the stored password is entered.
                let result = adb
                    .require_head_unit(&serial, &mut log)
                    .and_then(|()| adb.authorize_shell(&serial, &password, &mut log))
                    .and_then(|()| removal::inventory(&adb, &serial, &mut log))
                    .map_err(|error| format!("{error:#}"));
                Event::RemovalInventory(result)
            },
            |error| Event::RemovalInventory(Err(error)),
        );
    }

    pub(super) fn receive_removal_inventory(&mut self, result: Result<removal::Inventory, String>) {
        if !matches!(self.removal.phase, Phase::Loading) {
            return;
        }
        self.removal.phase = Phase::Idle;
        match result {
            Ok(data) if matches!(&self.device, Device::Ready(serial) if *serial == data.target.serial) =>
            {
                self.log(format!("< {} third-party packages", data.packages.len()));
                self.removal.inventory = Some(data);
            }
            Ok(_) => {
                self.removal.notice = Some(Notice::LoadFailed);
                self.log_text(
                    "< The head unit changed while its applications were being read.",
                    "< ГУ сменилось, пока читался список приложений.",
                );
            }
            Err(error) => {
                self.removal.notice = Some(Notice::LoadFailed);
                self.log(format!("< Could not read applications: {error}"));
            }
        }
        self.mark_dirty();
    }

    pub(super) fn removal_device_scanned(&mut self) {
        if matches!(self.removal.phase, Phase::Running { .. } | Phase::Loading) {
            return;
        }
        if self.removal.inventory.as_ref().is_some_and(
            |data| !matches!(&self.device, Device::Ready(serial) if serial == &data.target.serial),
        ) {
            self.removal.clear_inventory();
            self.removal.phase = Phase::Idle;
            self.reset_dialog_hits();
        }
        if self.page == Page::Installed
            && self.removal.inventory.is_none()
            && matches!(self.device, Device::Ready(_))
        {
            self.refresh_removal();
        }
    }

    pub(super) fn removal_action(&mut self, action: Action) {
        if self.page != Page::Installed {
            return;
        }
        match action {
            Action::InstalledRefresh => self.refresh_removal(),
            Action::InstalledSelect(index)
                if matches!(self.removal.phase, Phase::Idle)
                    && index < self.removal.packages().len() =>
            {
                if !self.removal.selected.remove(&index) {
                    self.removal.selected.insert(index);
                }
                self.mark_dirty();
            }
            Action::InstalledBackup if matches!(self.removal.phase, Phase::Idle) => {
                self.removal.backup = !self.removal.backup;
                self.mark_dirty();
            }
            Action::InstalledRemove if self.can_confirm_removal() => {
                self.removal.phase = Phase::Confirming;
                self.reset_dialog_hits();
                self.focus = Some(Action::InstalledCancel);
                self.mark_dirty();
            }
            Action::InstalledConfirm if matches!(self.removal.phase, Phase::Confirming) => {
                self.begin_removal();
            }
            Action::InstalledCancel if matches!(self.removal.phase, Phase::Confirming) => {
                self.removal.phase = Phase::Idle;
                self.reset_dialog_hits();
                self.focus = Some(Action::InstalledRemove);
                self.mark_dirty();
            }
            Action::InstalledCancel => {
                self.cancel_removal();
            }
            Action::InstalledShowBackups => self.open_backups(),
            Action::ScrollInstalled(delta) => self.scroll_installed(delta),
            _ => {}
        }
    }

    fn can_confirm_removal(&self) -> bool {
        matches!(self.removal.phase, Phase::Idle)
            && self.maintenance.install.is_none()
            // A package check, cancelled or not, may still be entering the
            // shell password; a removal would race it on the head unit.
            && self.maintenance.package_request.is_none()
            && !self.opening_settings
            && self.adb.is_some()
            && !self.update_in_progress()
            && self.removal.inventory.as_ref().is_some_and(|data| {
                matches!(&self.device, Device::Ready(serial) if serial == &data.target.serial)
            })
            && !self.scanning
            && !self.removal.selected.is_empty()
    }

    fn begin_removal(&mut self) {
        self.removal.phase = Phase::Idle;
        if !self.can_confirm_removal() {
            self.mark_dirty();
            return;
        }
        let (Some(adb), Some(data)) = (self.adb.clone(), &self.removal.inventory) else {
            return;
        };
        let target = data.target.clone();
        let selected: Vec<_> = self
            .removal
            .selected
            .iter()
            .filter_map(|&index| data.packages.get(index).cloned())
            .collect();
        let backups = self.removal.backup.then(removal::backups_directory);
        let cancel = Arc::new(AtomicBool::new(false));
        let stage = if backups.is_some() {
            Stage::BackingUp
        } else {
            Stage::Removing
        };
        self.removal.phase = Phase::Running {
            cancel: Arc::clone(&cancel),
            stage,
            done: 0,
            total: selected.len(),
        };
        self.removal.notice = None;
        self.reset_package_steps();
        self.reset_dialog_hits();
        self.focus = Some(Action::InstalledCancel);
        self.log(format!(
            "> Remove {} packages · Android user {}",
            selected.len(),
            target.user
        ));
        let password = self.settings.password.clone();
        let total = selected.len();
        // A batch that stopped without reporting how far it got is reported
        // as having removed nothing it can vouch for; the list is read again.
        let stopped = move |error: String| removal::Batch {
            removed: 0,
            total,
            cancelled: false,
            backup: None,
            error: Some(error),
            inventory: None,
        };
        let failed = stopped;
        self.sender.spawn(
            move |sender| {
                // The head unit may have rebooted since the list was read.
                let mut log = |line| sender.log(line);
                let ready = adb
                    .require_head_unit(&target.serial, &mut log)
                    .and_then(|()| adb.authorize_shell(&target.serial, &password, &mut log));
                let result = match ready {
                    Ok(()) => removal::run_batch(
                        &adb,
                        &target,
                        &selected,
                        backups.as_deref(),
                        &cancel,
                        |stage, done, total| {
                            sender.send(Event::RemovalProgress(stage, done, total))
                        },
                        log,
                    ),
                    Err(error) => {
                        sender.log(format!("< Removal stopped: {error:#}"));
                        stopped(format!("{error:#}"))
                    }
                };
                Event::RemovalDone(result)
            },
            move |error| Event::RemovalDone(failed(error)),
        );
        self.mark_dirty();
    }

    pub(super) fn cancel_removal(&mut self) -> bool {
        if let Phase::Running { cancel, .. } = &self.removal.phase {
            if !cancel.swap(true, Ordering::Relaxed) {
                self.log_text(
                    "> Stop after the current operation",
                    "> Остановить после текущей операции",
                );
                self.mark_dirty();
            }
            return true;
        }
        false
    }

    pub(super) fn finish_removal(&mut self, result: removal::Batch) {
        self.removal.phase = Phase::Idle;
        self.removal.selected.clear();
        self.removal.top = 0;
        self.removal.inventory = result.inventory.filter(
            |data| matches!(&self.device, Device::Ready(serial) if serial == &data.target.serial),
        );
        self.removal.notice = Some(Notice::Finished {
            removed: result.removed,
            total: result.total,
            failed: result.error.is_some(),
            cancelled: result.cancelled,
        });
        if let Some(folder) = result.backup {
            self.log(format!("< Backup folder: {}", folder.display()));
        }
        self.log(format!(
            "< Removed {} of {} selected packages",
            result.removed, result.total
        ));
        self.reset_dialog_hits();
        self.mark_dirty();
    }

    pub(super) fn scroll_installed(&mut self, delta: i32) {
        let last = self
            .removal
            .packages()
            .len()
            .saturating_sub(ui::INSTALLED_VISIBLE);
        let next = self
            .removal
            .top
            .saturating_add_signed(delta as isize)
            .min(last);
        if next != self.removal.top {
            self.removal.top = next;
            self.mark_dirty();
        }
    }

    fn open_backups(&mut self) {
        let path = removal::backups_directory();
        let opened = path.is_absolute() && path.is_dir() && {
            let directory: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
            unsafe {
                ShellExecuteW(
                    self.window,
                    null(),
                    directory.as_ptr(),
                    null(),
                    null(),
                    SW_SHOWNORMAL,
                ) as isize
                    > 32
            }
        };
        if !opened {
            self.removal.notice = Some(Notice::OpenFolderFailed);
            self.mark_dirty();
        }
    }
}
