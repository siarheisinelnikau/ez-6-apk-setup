//! The maintenance dialog: the steps of the workflow and the current one.

use super::*;
use crate::maintenance::{DISCOVERY, INSTALL, INSTALLER_PREPARE};
use crate::model::InstallBlock;

/// How wide the column of step rows is; the detail panel takes the rest of the
/// dialog.
const STEP_LIST_WIDTH: f32 = 224.;

impl ProgressView<'_> {
    fn firmware_blocks_install(self) -> bool {
        !self.demo && self.install_block == Some(InstallBlock::FirmwareDenied)
    }
}

impl Draw<'_> {
    pub(super) fn maintenance_workspace(&mut self, view: ProgressView<'_>, motion: &ModalFrame) {
        let steps = A::new(24., LOGS_CARD.y, LEFT_WIDTH, LOGS_CARD.h);
        self.card(steps);
        self.card(LOGS_CARD);
        self.maintenance_steps(steps, view, motion);
    }

    fn maintenance_steps(&mut self, area: A, view: ProgressView<'_>, motion: &ModalFrame) {
        let ProgressView {
            state: progress,
            demo,
            inspected_step: inspected,
            ..
        } = view;
        let p = self.palette;
        let x = area.x + 22.;
        let y = area.y;
        let width = area.w - 44.;
        let title = if demo {
            self.t("Maintenance demo", "Демо обслуживания")
        } else {
            self.t("Live checks", "Рабочие проверки")
        };
        self.text(
            A::new(x, y + 17., width - 176., 32.),
            title,
            23,
            true,
            p.text,
            Left,
        );
        #[cfg(debug_assertions)]
        if view.can_return_home {
            let label = if demo {
                self.t("Live checks", "К проверкам")
            } else {
                self.t("Try demo", "Открыть демо")
            };
            self.choice(
                A::new(area.right() - 144., y + 18., 122., 33.),
                Action::ProgressMode,
                label,
                false,
                12,
            );
        }
        let description = if demo {
            self.t(
                "Explore the simulated steps and their outcomes.",
                "Симуляция этапов и их результатов.",
            )
        } else {
            self.t(
                "VIN, ADB connection and package versions.",
                "VIN, связь с ГУ и сверка версий пакетов.",
            )
        };
        self.text(
            A::new(x, y + 54., width - 168., 23.),
            description,
            12,
            false,
            p.muted,
            Left,
        );
        self.text(
            A::new(area.right() - 182., y + 54., 160., 23.),
            &format!(
                "{} {}/{}",
                self.t("Completed", "Пройдено"),
                progress.shown_completed(),
                progress.shown().len()
            ),
            13,
            true,
            p.accent,
            Right,
        );
        self.progress(A::new(x, y + 83., width, 5.), motion.completion);

        let index = inspected.or(progress.current()).unwrap_or(STEPS.len() - 1);
        let shown = progress.shown();
        let position = shown.iter().position(|&step| step == index).unwrap_or(0);
        let start = position / PROGRESS_ROWS * PROGRESS_ROWS;
        for (row_index, &step_index) in shown.iter().enumerate().skip(start).take(PROGRESS_ROWS) {
            let step = &STEPS[step_index];
            let row = A::new(
                x,
                y + 107. + (row_index - start) as f32 * 53.,
                STEP_LIST_WIDTH,
                47.,
            );
            let active = progress.current() == Some(step_index);
            let selected = index == step_index;
            let blocked = step_index == INSTALLER_CHECK && view.firmware_blocks_install();
            let (status, tone) = if blocked {
                (self.t("Blocked", "Запрещено"), p.bad)
            } else {
                self.step_status(step.kind, progress.status(step_index), active, demo)
            };
            let action = Action::ProgressInspect(step_index);
            let risk_label = step.kind.risky_label(demo).filter(|_| demo || blocked);
            let mut fill = if self.pressed == Some(action) {
                blend(tone, p.window, 52)
            } else if active {
                blend(tone, p.panel, 26)
            } else if self.hot == Some(action) {
                p.raised
            } else {
                p.window
            };
            if risk_label.is_some() {
                fill = blend(p.bad, fill, 58);
            }
            let edge = if selected {
                blend(tone, p.outline, (145. + 40. * motion.emphasis) as u32)
            } else {
                p.outline
            };
            self.canvas.panel(row, 8., fill, Some(edge));
            self.surround(row.inset(2., 2.), 7., action);
            let badge = A::new(row.x + 10., row.y + 11., 24., 24.);
            self.canvas.panel(badge, 6., blend(tone, fill, 52), None);
            self.text(badge, &(row_index + 1).to_string(), 12, true, tone, Center);
            let text_width = row.w - 53.;
            let status_width = text_width - if risk_label.is_some() { 46. } else { 0. };
            let (en, ru) = step.display_name(demo);
            self.text(
                A::new(row.x + 44., row.y + 4., text_width, 19.),
                self.t(en, ru),
                12,
                selected,
                p.text,
                Left,
            );
            self.text(
                A::new(row.x + 44., row.y + 24., status_width, 18.),
                status,
                11,
                false,
                tone,
                Left,
            );
            if let Some(label) = risk_label {
                self.risky_chip(A::new(row.right() - 48., row.y + 23., 42., 17.), 10, label);
            }
            self.hit(action, row);
        }

        if shown.len() > PROGRESS_ROWS {
            let back = shown[start.saturating_sub(PROGRESS_ROWS)];
            let forward = start + PROGRESS_ROWS;
            self.button(
                A::new(x, y + 427., 36., 31.),
                Action::ProgressInspect(back),
                "←",
                false,
                start > 0,
                14,
            );
            self.button(
                A::new(x + STEP_LIST_WIDTH - 36., y + 427., 36., 31.),
                Action::ProgressInspect(shown[forward.min(shown.len() - 1)]),
                "→",
                false,
                forward < shown.len(),
                14,
            );
            self.text(
                A::new(x + 47., y + 427., STEP_LIST_WIDTH - 94., 31.),
                &format!(
                    "{} / {}",
                    start / PROGRESS_ROWS + 1,
                    shown.len().div_ceil(PROGRESS_ROWS)
                ),
                12,
                false,
                p.muted,
                Center,
            );
        }

        // What the selected step is for, how it ended, and what the workflow
        // knows about the head unit at that moment.
        self.maintenance_detail(x, y, width, index, view, motion);

        // The buttons under the detail panel: what the workflow can be asked
        // for next, given how the step that is on screen ended.
        self.maintenance_buttons(area, x, y, view);
    }

    /// The panel beside the step list: the selected step, what it is for, how
    /// it ended, and the details the workflow has about it.
    fn maintenance_detail(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        index: usize,
        view: ProgressView<'_>,
        motion: &ModalFrame,
    ) {
        let ProgressView {
            state: progress,
            demo,
            checking,
            checked_device,
            check_cancelled,
            package_checking,
            installing,
            stopping_install,
            install_block,
            install_serial,
            package_report,
            ..
        } = view;
        let p = self.palette;
        let detail = A::new(
            x + STEP_LIST_WIDTH + 14.,
            y + 107.,
            width - STEP_LIST_WIDTH - 14.,
            360.,
        );
        let step = &STEPS[index];
        let selected_current = progress.current() == Some(index);
        let outcome = progress.status(index);
        let showing_preparation = step.kind.is_risky(demo);
        let blocked = index == INSTALLER_CHECK && view.firmware_blocks_install();
        let risk_label = step.kind.risky_label(demo).filter(|_| demo || blocked);
        let (fill, edge) = if blocked {
            (blend(p.bad, p.raised, 30), blend(p.bad, p.outline, 80))
        } else {
            (p.raised, p.outline)
        };
        self.canvas.panel(detail, 12., fill, Some(edge));
        let dx = detail.x + 16.;
        let dw = detail.w - 32.;
        let replay_width = if showing_preparation { 0. } else { 115. };
        let title_width = dw - replay_width - if risk_label.is_some() { 52. } else { 0. };
        let (en, ru) = step.display_name(demo);
        self.text(
            A::new(dx, detail.y + 10., title_width, 27.),
            self.t(en, ru),
            15,
            true,
            p.text,
            Left,
        );
        if let Some(label) = risk_label {
            self.risky_chip(
                A::new(
                    detail.right() - 63. - replay_width,
                    detail.y + 11.,
                    46.,
                    25.,
                ),
                11,
                label,
            );
        }
        if showing_preparation {
            self.preparation_detail(A::new(dx, detail.y + 47., dw, 294.), view);
            return;
        }
        self.choice(
            A::new(detail.right() - 126., detail.y + 11., 110., 25.),
            Action::ReplayScene,
            self.t("Replay scene", "Повторить сцену"),
            false,
            11,
        );
        let purpose = if demo {
            step.purpose
        } else {
            step.kind.live_purpose().unwrap_or(step.purpose)
        };
        let purpose = self.t(purpose.0, purpose.1);
        for (line, text) in purpose
            .lines()
            .flat_map(|line| wrap_line(line, 47))
            .take(3)
            .enumerate()
        {
            self.text(
                A::new(dx, detail.y + 40. + line as f32 * 16., dw, 17.),
                &text,
                12,
                false,
                p.muted,
                Left,
            );
        }
        self.step_scene(
            A::new(dx, detail.y + 90., dw, 127.),
            step.kind,
            outcome,
            motion.scene,
            demo,
        );

        let adb_step = !demo && step.kind.can_check_adb();
        let live = if demo {
            None
        } else {
            step.kind.live_outcome(outcome)
        };
        let ((en, ru), color) = match outcome {
            Outcome::Pending if adb_step && selected_current && check_cancelled => {
                (("Check cancelled.", "Проверка отменена."), p.muted)
            }
            Outcome::Pending if adb_step && selected_current && checking => {
                (step.pending, p.accent)
            }
            Outcome::Pending if adb_step => {
                (("Waiting to check ADB.", "Ожидает проверки ADB."), p.muted)
            }
            Outcome::Pending if selected_current && package_checking => (
                (
                    "Reading installed versions…",
                    "Читаем версии пакетов на ГУ…",
                ),
                p.accent,
            ),
            Outcome::Pending if selected_current && stopping_install => (
                (
                    "Stopping after the current operation.",
                    "Останавливаемся после текущей операции.",
                ),
                p.warning,
            ),
            Outcome::Pending if selected_current && installing => (step.pending, p.accent),
            Outcome::Pending if !demo && selected_current && step.kind == StepKind::Install => {
                (live.unwrap_or(step.pending), p.warning)
            }
            Outcome::Pending => (live.unwrap_or(step.pending), p.muted),
            Outcome::Success | Outcome::AlreadyPresent if live.is_some() => {
                (live.unwrap_or(step.success), p.good)
            }
            Outcome::Success => (step.success, p.good),
            Outcome::AlreadyPresent if adb_step => (step.success, p.good),
            Outcome::AlreadyPresent if step.kind == StepKind::InstallerCheck => (
                (
                    "The installer API is already responding.",
                    "API установки уже отвечает.",
                ),
                p.good,
            ),
            Outcome::AlreadyPresent => (
                (
                    "The expected apps are already present.",
                    "Ожидаемые приложения уже на ГУ.",
                ),
                p.good,
            ),
            Outcome::Skipped => (("This step was skipped.", "Этот этап пропущен."), p.muted),
            Outcome::Unavailable => (
                (
                    "A supported firmware installer is required.",
                    "Нужен поддерживаемый интерфейс установки.",
                ),
                p.warning,
            ),
            Outcome::Failure if !demo && selected_current && step.kind.is_install_stage() => (
                install_block
                    .map_or_else(|| live.unwrap_or(step.failure), |reason| reason.message()),
                p.bad,
            ),
            Outcome::Failure => (live.unwrap_or(step.failure), p.bad),
            Outcome::Denied if adb_step => (step.failure, p.bad),
            Outcome::Denied => (
                (
                    "The firmware blocked this package.",
                    "Прошивка отклонила пакет.",
                ),
                p.bad,
            ),
        };
        let message = self.t(en, ru);
        let notice = A::new(dx, detail.y + 229., dw, 114.);
        self.canvas.panel(
            notice,
            8.,
            blend(color, p.panel, 15),
            Some(blend(color, p.outline, 42)),
        );
        let message_lines = wrap_line(message, 40);
        for (line, text) in message_lines.iter().enumerate() {
            self.text(
                A::new(
                    notice.x + 11.,
                    notice.y + 9. + line as f32 * 17.,
                    notice.w - 22.,
                    18.,
                ),
                text,
                12,
                true,
                color,
                Left,
            );
        }
        let package_details = !demo
            && matches!(
                step.kind,
                StepKind::Inventory | StepKind::AppCheck | StepKind::Summary
            );
        let package_counts = package_report.filter(|_| package_details).map(|report| {
            let mut counts = format!(
                "{} {} · {} {}\n{} {} · {} {}",
                self.t("Matching", "Совпало"),
                report.matched,
                self.t("missing", "нет на ГУ"),
                report.missing,
                self.t("Other version", "Другая версия"),
                report.different + report.newer,
                self.t("unknown", "неизвестно"),
                report.unknown
            );
            // The one count that stops the run gets a line of its own.
            if report.newer > 0 {
                counts.push_str(&format!(
                    "\n{} {}",
                    self.t("Newer on head unit:", "На ГУ новее:"),
                    report.newer
                ));
            }
            counts
        });
        let target = install_serial
            .filter(|_| {
                !demo
                    && selected_current
                    && step.kind == StepKind::Install
                    && outcome == Outcome::Pending
            })
            .map(|serial| format!("{} {serial}", self.t("Head unit", "ГУ")));
        let hint = if target.is_some() {
            target.as_deref()
        } else if package_details {
            package_counts.as_deref().or_else(|| {
                if step.kind == StepKind::Summary {
                    Some(self.t(
                        "Installed versions have yet to be verified.",
                        "Сверка версий на ГУ не завершена.",
                    ))
                } else {
                    (outcome == Outcome::Failure)
                        .then_some(self.t("See the log for details.", "Причина указана в журнале."))
                }
            })
        } else if !demo && selected_current && step.kind.can_check_adb() {
            if checking {
                checked_device
                    .map(|device| self.adb_check_detail(device))
                    .or(Some(self.t(
                        "Checking every second for up to 45 seconds.",
                        "Опрос каждую секунду, до 45 секунд.",
                    )))
            } else if outcome == Outcome::Failure {
                checked_device.map(|device| self.adb_check_detail(device))
            } else {
                None
            }
        } else {
            match outcome {
                Outcome::Failure if !demo && selected_current && install_block.is_some() => {
                    match step.kind {
                        StepKind::InstallerCheck => {
                            Some(self.t("No APKs were sent.", "APK не отправлялись."))
                        }
                        StepKind::Install => Some(self.t(
                            "Recheck installed apps before retrying.",
                            "Перед повтором сверьте установленные приложения.",
                        )),
                        _ => None,
                    }
                }
                Outcome::Denied => Some(self.t(
                    "Choose a package approved by the manufacturer.",
                    "Выберите пакет, разрешённый производителем.",
                )),
                Outcome::Failure if !demo && step.kind == StepKind::Install => Some(self.t(
                    "See the command log for the reason.",
                    "Причина указана в журнале.",
                )),
                Outcome::Failure if matches!(step.kind, StepKind::AppCheck | StepKind::Install) => {
                    Some(self.t(
                        "Check package compatibility and the message on the head unit.",
                        "Проверьте совместимость и сообщение на ГУ.",
                    ))
                }
                _ => None,
            }
        };
        if let Some(hint) = hint {
            for (line, text) in hint
                .lines()
                .flat_map(|line| wrap_line(line, 47))
                .take(3)
                .enumerate()
            {
                self.text(
                    A::new(
                        notice.x + 11.,
                        notice.y + 51. + line as f32 * 17.,
                        notice.w - 22.,
                        18.,
                    ),
                    &text,
                    11,
                    false,
                    p.muted,
                    Left,
                );
            }
        }
    }

    fn preparation_detail(&mut self, area: A, view: ProgressView<'_>) {
        let p = self.palette;
        let progress = view.state;
        let checked = progress.status(INSTALLER_CHECK);
        let blocked = view.firmware_blocks_install();
        let user_unavailable = checked == Outcome::Failure
            && view.install_block == Some(InstallBlock::UserUnavailable);
        let (policy, color) = match checked {
            _ if blocked => (self.t("On", "Включён"), p.bad),
            Outcome::Success => (self.t("Off", "Выключен"), p.good),
            Outcome::Skipped => (self.t("Not required", "Не требовался"), p.muted),
            Outcome::Failure if user_unavailable => {
                (self.t("Not checked", "Не проверялся"), p.muted)
            }
            Outcome::Failure => (self.t("Unconfirmed", "Не подтверждён"), p.warning),
            Outcome::Pending if progress.current() == Some(INSTALLER_CHECK) && view.installing => {
                if view.stopping_install {
                    (self.t("Stopping", "Останавливаем"), p.warning)
                } else {
                    (self.t("Checking", "Проверяем"), p.accent)
                }
            }
            _ => (self.t("Not checked", "Не проверялся"), p.muted),
        };
        let (policy, color) = if view.demo {
            (self.t("Simulated", "Демо"), p.muted)
        } else {
            (policy, color)
        };
        let preparation_status = if view.demo {
            match progress.status(INSTALLER_PREPARE) {
                Outcome::Skipped => self.t("Skipped", "Пропущено"),
                Outcome::Success => self.t("Simulated", "Симуляция"),
                Outcome::Failure => self.t("Incomplete", "Не завершено"),
                _ => self.t("Waiting", "Ожидание"),
            }
        } else if checked.succeeded() && !blocked {
            self.t("Skipped", "Пропущено")
        } else {
            self.t("Disabled", "Недоступно")
        };
        self.text(
            A::new(area.x, area.y, area.w, 24.),
            if view.demo {
                self.t(
                    "Simulation. No changes to the head unit.",
                    "Симуляция. ГУ остаётся без изменений.",
                )
            } else if blocked {
                self.t(
                    "Firmware blocks APK installation via ADB.",
                    "Прошивка запрещает установку APK через ADB.",
                )
            } else if user_unavailable {
                self.t(
                    "Authorized ADB and Android user 0 required.",
                    "Нужны авторизация ADB и пользователь Android 0.",
                )
            } else if checked == Outcome::Failure && view.install_block.is_none() {
                self.t(
                    "Check the command log for the reason.",
                    "Причина указана в журнале команд.",
                )
            } else {
                self.t(
                    "Initial policy check. Read-only.",
                    "Первичная проверка допуска. Только чтение.",
                )
            },
            12,
            false,
            p.muted,
            Left,
        );
        for (index, (name, status, tone)) in [
            (
                self.t("ADB install block", "Запрет APK через ADB"),
                policy,
                color,
            ),
            (
                self.t("Android settings", "Настройки Android"),
                preparation_status,
                p.muted,
            ),
            (
                self.t("Install policy", "Политика установки"),
                preparation_status,
                p.muted,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let row = A::new(area.x, area.y + 43. + index as f32 * 51., area.w, 42.);
            let (fill, edge, label_color) = if view.demo || (blocked && index == 0) {
                let fill = if view.demo {
                    p.panel
                } else {
                    blend(p.bad, p.panel, 16)
                };
                (fill, blend(p.bad, p.outline, 68), p.bad)
            } else if index == 0 {
                (p.panel, p.outline, p.text)
            } else {
                (p.panel, p.outline, p.muted)
            };
            self.canvas.panel(row, 8., fill, Some(edge));
            self.text(
                A::new(row.x + 9., row.y, 22., row.h),
                &(index + 1).to_string(),
                12,
                true,
                label_color,
                Center,
            );
            self.text(
                A::new(row.x + 41., row.y, row.w - 178., row.h),
                name,
                12,
                true,
                label_color,
                Left,
            );
            self.text(
                A::new(row.right() - 132., row.y, 121., row.h),
                status,
                12,
                false,
                tone,
                Right,
            );
        }
        if checked == Outcome::Success
            && progress.status(INSTALL) == Outcome::Failure
            && view.install_block.is_some()
        {
            self.text(
                A::new(area.x, area.y + 210., area.w, 24.),
                self.t(
                    "A later check stopped APK transfer.",
                    "Повторная проверка остановила отправку APK.",
                ),
                12,
                true,
                p.bad,
                Left,
            );
        }
    }

    /// The row of buttons at the bottom of the dialog, and the step navigation
    /// under it. Which buttons exist depends on how the step on screen ended,
    /// so the whole decision is kept in one place.
    fn maintenance_buttons(&mut self, area: A, x: f32, y: f32, view: ProgressView<'_>) {
        let ProgressView {
            state: progress,
            demo,
            checking,
            installing,
            stopping_install,
            scanning,
            inspected_step,
            package_checking,
            ..
        } = view;
        let secondary = A::new(x, y + 490., 146., 42.);
        let primary = A::new(area.right() - 182., y + 490., 160., 42.);
        if !demo
            && inspected_step == Some(INSTALLER_CHECK)
            && progress.current() != Some(INSTALLER_CHECK)
        {
            let (action, label) = if let Some(step) = progress.current() {
                (
                    Action::ProgressInspect(step),
                    self.t("Current step", "К текущему этапу"),
                )
            } else {
                (Action::DialogClose, self.t("Done", "Готово"))
            };
            self.choice(primary, action, label, true, 13);
            return;
        }
        if progress.current().is_none() {
            self.choice(
                secondary,
                Action::ProgressReset,
                self.t("Start over", "Начать заново"),
                false,
                13,
            );
            self.choice(
                primary,
                Action::DialogClose,
                self.t("Done", "Готово"),
                true,
                13,
            );
        } else if progress.outcome().succeeded() {
            self.choice(
                secondary,
                Action::DialogClose,
                self.t("Cancel", "Отмена"),
                false,
                13,
            );
            let label = if progress.next().is_none() {
                self.t("Finish", "Завершить")
            } else {
                self.t("Next step", "Следующий этап")
            };
            self.choice(primary, Action::ProgressNext, label, true, 13);
        } else {
            match progress.outcome() {
                Outcome::Unavailable => {
                    self.choice(
                        secondary,
                        Action::DialogClose,
                        self.t("Close", "Закрыть"),
                        false,
                        13,
                    );
                    self.choice(
                        primary,
                        Action::ProgressNext,
                        self.t("Verify versions", "К сверке версий"),
                        true,
                        13,
                    );
                }
                Outcome::Pending | Outcome::Failure
                    if !demo
                        && matches!(
                            progress.kind(),
                            Some(StepKind::Inventory | StepKind::AppCheck)
                        ) =>
                {
                    let cancel = if package_checking {
                        Action::CancelProgressCheck
                    } else {
                        Action::ProgressShowSummary
                    };
                    let label = if package_checking {
                        self.t("Cancel", "Отмена")
                    } else {
                        self.t("View report", "К итогу")
                    };
                    self.choice(secondary, cancel, label, false, 13);
                    let retry = progress.outcome() == Outcome::Failure;
                    self.button(
                        primary,
                        if retry {
                            Action::ProgressRetry
                        } else {
                            Action::CheckProgressAdb
                        },
                        if package_checking {
                            self.t("Checking…", "Проверяем…")
                        } else if retry {
                            self.t("Repeat version check", "Повторить сверку")
                        } else {
                            self.t("Read versions", "Сверить версии")
                        },
                        true,
                        !package_checking,
                        13,
                    );
                }
                Outcome::Pending if !demo && progress.kind() == Some(StepKind::Vin) => {
                    self.choice(
                        primary,
                        Action::EnterVin,
                        self.t("Enter VIN", "Ввести VIN"),
                        true,
                        13,
                    );
                }
                Outcome::Pending | Outcome::Failure
                    if !demo && progress.kind() == Some(StepKind::ApkRead) =>
                {
                    self.choice(
                        secondary,
                        Action::DialogClose,
                        self.t("Close", "Закрыть"),
                        false,
                        13,
                    );
                    self.choice(
                        primary,
                        Action::OpenApkList,
                        self.t("Open APK list", "К списку APK"),
                        true,
                        13,
                    );
                }
                Outcome::Pending if !demo && progress.kind() == Some(StepKind::Reconnect) => {
                    self.choice(
                        secondary,
                        Action::CancelProgressCheck,
                        self.t("Cancel", "Отмена"),
                        false,
                        13,
                    );
                    self.button(
                        primary,
                        Action::CheckProgressAdb,
                        if checking {
                            self.t("Waiting for the head unit…", "Ждём ГУ…")
                        } else {
                            self.t("Restore USB and check", "Проверить USB и API")
                        },
                        true,
                        checking,
                        13,
                    );
                }
                Outcome::Pending
                    if !demo && progress.kind().is_some_and(StepKind::is_install_stage) =>
                {
                    self.button(
                        secondary,
                        if installing {
                            Action::CancelProgressCheck
                        } else {
                            Action::DialogClose
                        },
                        self.t("Cancel", "Отмена"),
                        false,
                        !stopping_install,
                        13,
                    );
                    let reviewing_other_step = progress.current() == Some(INSTALL)
                        && inspected_step.is_some_and(|step| step != INSTALL);
                    let label = match progress.kind() {
                        _ if stopping_install => self.t("Stopping…", "Останавливаем…"),
                        _ if scanning => self.t("Checking USB…", "Проверяем USB…"),
                        Some(StepKind::Install) if installing => {
                            self.t("Installing…", "Устанавливаем…")
                        }
                        Some(StepKind::Install) if reviewing_other_step => {
                            self.t("Review installation", "К установке")
                        }
                        Some(StepKind::Install) => self.t("Install APKs", "Установить APK"),
                        _ if installing => self.t("Checking…", "Проверяем…"),
                        _ => self.t("Check permission", "Проверить допуск"),
                    };
                    self.button(
                        primary,
                        if reviewing_other_step {
                            Action::ProgressInspect(INSTALL)
                        } else if progress.kind() == Some(StepKind::Install) {
                            Action::InstallApks
                        } else {
                            Action::CheckProgressAdb
                        },
                        label,
                        true,
                        !installing && !scanning,
                        13,
                    );
                }
                Outcome::Pending if !demo => {
                    let cancel = if checking {
                        Action::CancelProgressCheck
                    } else {
                        Action::DialogClose
                    };
                    self.choice(secondary, cancel, self.t("Cancel", "Отмена"), false, 13);
                    self.button(
                        primary,
                        Action::CheckProgressAdb,
                        if checking {
                            self.t("Checking…", "Проверяем…")
                        } else {
                            self.t("Check ADB", "Проверить ADB")
                        },
                        true,
                        !checking,
                        13,
                    );
                }
                Outcome::Pending => {
                    self.choice(
                        secondary,
                        Action::ProgressResult(Outcome::Failure),
                        self.t("Simulate failure", "Показать сбой"),
                        false,
                        13,
                    );
                    if progress.kind() == Some(StepKind::Admission) {
                        self.choice(
                            A::new(x + 155., y + 490., 164., 42.),
                            Action::ProgressResult(Outcome::Denied),
                            self.t("Blocked by firmware", "Отклонено прошивкой"),
                            false,
                            12,
                        );
                    }
                    if progress.kind() == Some(StepKind::Inventory) {
                        self.choice(
                            A::new(x + 168., y + 490., 154., 42.),
                            Action::ProgressResult(Outcome::AlreadyPresent),
                            self.t("Already present", "Уже установлено"),
                            false,
                            12,
                        );
                    }
                    let installer = progress.kind() == Some(StepKind::InstallerCheck);
                    if installer {
                        self.choice(
                            A::new(x + 168., y + 490., 154., 42.),
                            Action::ProgressResult(Outcome::AlreadyPresent),
                            self.t("API is responding", "API уже отвечает"),
                            false,
                            12,
                        );
                    }
                    self.choice(
                        primary,
                        Action::ProgressResult(Outcome::Success),
                        if installer {
                            self.t("Needs preparation", "Нужна подготовка")
                        } else {
                            self.t("Simulate success", "Показать успех")
                        },
                        true,
                        13,
                    );
                }
                Outcome::Failure => {
                    self.choice(
                        secondary,
                        Action::DialogClose,
                        self.t("Cancel", "Отмена"),
                        false,
                        13,
                    );
                    let retry = match progress.retry_start() {
                        Some(USB_DEVICE | DISCOVERY) => {
                            self.t("Retry connection", "Повторить подключение")
                        }
                        Some(INSTALLER_CHECK) => self.t("Recheck permission", "Повторить проверку"),
                        Some(RECONNECT) => self.t("Restore USB and check", "Проверить USB и API"),
                        Some(INVENTORY) => self.t("Recheck apps", "Перепроверить APK"),
                        _ => self.t("Retry", "Повторить"),
                    };
                    self.choice(primary, Action::ProgressRetry, retry, true, 12);
                }
                Outcome::Denied => {
                    self.choice(
                        secondary,
                        Action::ProgressReset,
                        self.t("Review APKs", "К проверке APK"),
                        false,
                        13,
                    );
                    self.choice(
                        primary,
                        Action::DialogClose,
                        self.t("Close", "Закрыть"),
                        true,
                        13,
                    );
                }
                Outcome::Success | Outcome::AlreadyPresent | Outcome::Skipped => {}
            }
        }
    }

    pub(super) fn current_step(&mut self, progress: Progress, demo: bool, motion: &ModalFrame) {
        let p = self.palette;
        self.card(CURRENT_CARD);
        let scene = A::new(CURRENT_CARD.right() - 270., CURRENT_CARD.y + 9., 252., 94.);
        let text_width = scene.x - 57.;
        let neighbor_width = (CURRENT_CARD.w - 50.) * 0.5;
        if let Some(index) = progress.current() {
            let step = &STEPS[index];
            let outcome = progress.outcome();
            let (status, color) = self.step_status(step.kind, outcome, true, demo);
            let mode = if demo {
                self.t("Demo · ", "Демо · ")
            } else {
                ""
            };
            let meta = format!(
                "{mode}{} {}/{} · {status}",
                self.t("Step", "Этап"),
                progress.number(index),
                progress.shown().len()
            );
            self.text(
                A::new(42., CURRENT_CARD.y + 7., text_width, 18.),
                &meta,
                11,
                true,
                color,
                Left,
            );
            let (en, ru) = step.display_name(demo);
            self.text(
                A::new(42., CURRENT_CARD.y + 28., text_width, 25.),
                self.t(en, ru),
                17,
                true,
                p.text,
                Left,
            );
            let purpose = if demo {
                step.purpose
            } else {
                step.kind.live_purpose().unwrap_or(step.purpose)
            };
            for (line, text) in self.t(purpose.0, purpose.1).lines().enumerate() {
                self.text(
                    A::new(
                        42.,
                        CURRENT_CARD.y + 54. + line as f32 * 16.,
                        text_width,
                        16.,
                    ),
                    text,
                    12,
                    false,
                    p.muted,
                    Left,
                );
            }
            self.step_scene(scene, step.kind, outcome, motion.scene, demo);
            self.hit(Action::ReplayScene, scene);
        } else {
            self.text(
                A::new(42., CURRENT_CARD.y + 20., text_width, 26.),
                self.t("Report ready", "Итог готов"),
                17,
                true,
                p.good,
                Left,
            );
            self.text(
                A::new(42., CURRENT_CARD.y + 55., text_width, 24.),
                self.t(
                    "Open the steps to review the results.",
                    "Откройте этапы, чтобы посмотреть результаты.",
                ),
                12,
                false,
                p.muted,
                Left,
            );
            self.step_scene(
                scene,
                StepKind::Summary,
                Outcome::Success,
                motion.scene,
                demo,
            );
        }
        let divider = CURRENT_CARD.y + 111.;
        self.progress(A::new(42., divider - 7., text_width, 4.), motion.completion);
        self.line(
            (42., divider),
            (CURRENT_CARD.right() - 18., divider),
            p.outline,
            1.,
        );
        self.step_neighbor(
            A::new(42., divider + 6., neighbor_width, 21.),
            progress.previous(),
            self.t("Previous", "Предыдущий"),
            Left,
            demo,
        );
        self.step_neighbor(
            A::new(
                CURRENT_CARD.right() - 18. - neighbor_width,
                divider + 6.,
                neighbor_width,
                21.,
            ),
            progress.next(),
            self.t("Next", "Следующий"),
            Right,
            demo,
        );
    }

    fn step_neighbor(
        &mut self,
        area: A,
        step: Option<usize>,
        caption: &str,
        align: Align,
        demo: bool,
    ) {
        let p = self.palette;
        if let Some(index) = step {
            let step = &STEPS[index];
            let action = Action::ProgressInspect(index);
            let (en, ru) = step.display_name(demo);
            let label = format!("{caption} · {}", self.t(en, ru));
            let color = if self.hot == Some(action) {
                p.accent
            } else {
                p.text
            };
            self.text(area.inset(3., 0.), &label, 11, false, color, align);
            self.surround(area, 5., action);
            self.hit(action, area);
        } else {
            self.text(
                area.inset(3., 0.),
                &format!("{caption} · —"),
                11,
                false,
                p.muted,
                align,
            );
        }
    }

    /// Marks steps involving system modification.
    fn risky_chip(&mut self, area: A, size: u8, label: (&'static str, &'static str)) {
        let p = self.palette;
        self.canvas
            .panel(area, 5., blend(p.bad, p.raised, 46), None);
        self.text(area, self.t(label.0, label.1), size, true, p.bad, Center);
    }

    fn step_status(
        &self,
        step: StepKind,
        outcome: Outcome,
        current: bool,
        demo: bool,
    ) -> (&'static str, Color) {
        let p = self.palette;
        match outcome {
            Outcome::Pending if current => (self.t("Current", "Текущий"), p.accent),
            Outcome::Pending => (self.t("Waiting", "Ожидание"), p.muted),
            Outcome::Success if !demo && step == StepKind::Install => (
                self.t("Install step completed", "Этап установки завершён"),
                p.muted,
            ),
            Outcome::Success => (self.t("Completed", "Готово"), p.good),
            Outcome::AlreadyPresent => (self.t("Already present", "Уже установлено"), p.good),
            Outcome::Skipped => (self.t("Skipped", "Пропущено"), p.muted),
            Outcome::Unavailable => (self.t("Unavailable", "Недоступно"), p.warning),
            Outcome::Failure if !demo && step == StepKind::InstallerCheck => {
                (self.t("Check failed", "Сбой проверки"), p.warning)
            }
            Outcome::Failure => (self.t("Failed", "Сбой"), p.bad),
            Outcome::Denied => (self.t("Blocked", "Отклонено"), p.bad),
        }
    }

    fn adb_check_detail(&self, device: &Device) -> &'static str {
        match device {
            Device::Ready(_) => self.t("ADB is connected.", "Подключение ADB подтверждено."),
            Device::Unauthorized => self.t(
                "ADB status is unauthorized.",
                "ADB сообщает статус unauthorized.",
            ),
            Device::Multiple => self.t(
                "Disconnect the extra devices and retry.",
                "Оставьте подключённым одно ГУ и повторите.",
            ),
            Device::Unavailable => self.t(
                "ADB is unavailable. See Log for details.",
                "ADB недоступен. Подробности в журнале.",
            ),
            Device::ScanFailed => self.t(
                "ADB check failed. See Log for details.",
                "Ошибка опроса ADB. Подробности в журнале.",
            ),
            Device::Offline => self.t(
                "ADB is offline. Wait for the head unit to reconnect.",
                "ADB не отвечает. Дождитесь подключения ГУ.",
            ),
            _ => self.t(
                "ADB did not find a device. Check the cable and USB mode.",
                "ADB не нашёл устройство. Проверьте кабель и режим USB.",
            ),
        }
    }
}
