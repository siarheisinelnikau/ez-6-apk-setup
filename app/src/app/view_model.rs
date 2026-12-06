//! The one place that turns app state into what the window draws.

use super::*;

impl App {
    pub(super) fn view(&self) -> View<'_> {
        let progress = self.maintenance.steps();
        let demo = !self.maintenance.mode.is_live();
        // What the head unit is busy with only belongs to a live run; the
        // demo has the operator at the controls instead.
        let running = self.maintenance.mode.accepts_head_unit_results();
        let dialog = self.dialog.map(|dialog| match dialog {
            Dialog::Progress => DialogView::Progress(ProgressView {
                state: progress,
                demo,
                can_return_home: self.launch.returns_home(),
                checking: running
                    && progress
                        .current_step()
                        .is_some_and(|step| step.reads_the_head_unit())
                    && matches!(self.maintenance.adb, Some(AdbCheck::Checking { .. }))
                    && progress.outcome() == Outcome::Pending,
                checked_device: match &self.maintenance.adb {
                    Some(AdbCheck::Checked { step, device })
                        if running && progress.current() == Some(*step) =>
                    {
                        Some(device)
                    }
                    Some(AdbCheck::Checking { last, .. }) if running => last.as_ref(),
                    _ => None,
                },
                inspected_step: self.inspected_step,
                check_cancelled: running
                    && matches!(self.maintenance.adb, Some(AdbCheck::Cancelled)),
                // A cancelled check is only waiting for its worker to let go.
                package_checking: running
                    && self
                        .maintenance
                        .package_request
                        .as_ref()
                        .is_some_and(|request| {
                            !request.cancelled.load(std::sync::atomic::Ordering::Relaxed)
                        }),
                installing: running && self.maintenance.install.is_some(),
                // The confirmed pass holds the window: a click that closes the
                // app or walks to another step is a click the operator did not
                // mean to make while the head unit is being written to. It is
                // released by the verdict, errors and rollbacks included, since
                // the verdict is what ends the request.
                locked: running
                    && self
                        .maintenance
                        .install
                        .as_ref()
                        .is_some_and(|request| request.confirmed),
                policy_attempt: self
                    .maintenance
                    .install
                    .as_ref()
                    .filter(|_| running)
                    .and_then(|request| request.policy_attempt),
                preparation: if running {
                    self.maintenance.preparation
                } else {
                    crate::maintenance::Preparation::new()
                },
                stopping_install: running
                    && self
                        .maintenance
                        .install
                        .as_ref()
                        .is_some_and(|request| request.cancelled.load(Ordering::Relaxed)),
                install_block: self.maintenance.install_block,
                install_serial: self.maintenance.target_serial.as_deref(),
                scanning: running && self.scanning,
                package_report: running
                    .then_some(self.maintenance.package_report.as_ref())
                    .flatten(),
            }),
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
            demo,
            code_length: self.settings.code_length,
            vin_digits: &self.vin_digits,
            pins: &self.pins,
            password: &self.settings.password,
            prefix: &self.settings.prefix,
            copied_pin: self.copied_pin,
            settings_saved: self.settings_saved,
            device: &self.device,
            removal: &self.removal,
            device_notice: self.device_notice,
            scanning: self.scanning,
            opening_settings: self.opening_settings,
            check_on_startup: self.settings.check_on_startup,
            show_splash_on_launch: self.settings.show_splash_on_launch,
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
}
