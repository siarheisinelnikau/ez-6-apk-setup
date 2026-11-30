//! The one place that turns app state into what the window draws.

use super::*;

impl App {
    pub(super) fn view(&self) -> View<'_> {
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
}
