use super::*;
use crate::removal::{Notice, Phase, Stage};
use std::sync::atomic::Ordering;

pub const INSTALLED_VISIBLE: usize = 8;
const ROW_HEIGHT: f32 = 39.;
pub const INSTALLED_ROWS: A = A::new(42., 119., 612., ROW_HEIGHT * INSTALLED_VISIBLE as f32);
const CARD: A = A::new(24., WORKSPACE_TOP, LEFT_WIDTH, PANEL_BOTTOM - WORKSPACE_TOP);

impl Draw<'_> {
    pub(super) fn installed(&mut self, view: &View<'_>) {
        let p = self.palette;
        let state = view.removal;
        let editable = matches!(state.phase, Phase::Idle);
        self.card(CARD);
        self.text(
            A::new(44., 40., 480., 34.),
            self.t("Installed apps", "Приложения на ГУ"),
            22,
            true,
            p.text,
            Left,
        );
        self.button(
            A::new(515., 44., 139., 31.),
            Action::InstalledRefresh,
            self.t("Refresh list", "Обновить список"),
            false,
            editable && !view.scanning,
            12,
        );
        let (subtitle, tone) = match &state.phase {
            Phase::Loading => (
                self.t("Reading installed packages…", "Читаем список приложений…")
                    .to_owned(),
                p.muted,
            ),
            Phase::Running {
                cancel,
                stage,
                done,
                total,
            } => {
                let label = if cancel.load(Ordering::Relaxed) {
                    self.t(
                        "Stopping after the current operation",
                        "Остановка после текущей операции",
                    )
                } else {
                    match stage {
                        Stage::BackingUp => self.t("Creating APK backups", "Сохраняем копии APK"),
                        Stage::Removing => {
                            self.t("Removing selected apps", "Удаляем выбранные приложения")
                        }
                    }
                };
                (format!("{label} · {done}/{total}"), p.accent)
            }
            _ => match state.notice {
                Some(Notice::LoadFailed) => (
                    self.t(
                        "Could not read apps. See the log.",
                        "Не удалось прочитать список. Подробности в журнале.",
                    )
                    .to_owned(),
                    p.bad,
                ),
                Some(Notice::OpenFolderFailed) => (
                    self.t(
                        "No backup folder could be opened.",
                        "Не удалось открыть папку копий.",
                    )
                    .to_owned(),
                    p.warning,
                ),
                Some(Notice::Finished {
                    removed,
                    total,
                    failed,
                    cancelled,
                }) => {
                    let count = format!("{} {removed}/{total}", self.t("Removed", "Удалено"));
                    if failed {
                        (
                            format!(
                                "{count} · {}",
                                self.t("See the log for the error", "Ошибка, см. журнал")
                            ),
                            p.bad,
                        )
                    } else if cancelled {
                        (
                            format!("{count} · {}", self.t("Cancelled", "Отменено")),
                            p.warning,
                        )
                    } else {
                        (count, p.good)
                    }
                }
                None => match &state.inventory {
                    Some(data) => (
                        format!(
                            "{} {} · {} {} · {}",
                            self.t("Third-party apps:", "Сторонних приложений:"),
                            data.packages.len(),
                            self.t("Android user", "Пользователь Android"),
                            data.target.user,
                            data.target.serial
                        ),
                        p.muted,
                    ),
                    None if view.scanning => (
                        self.t(
                            "Checking the ADB connection…",
                            "Проверяем подключение по ADB…",
                        )
                        .to_owned(),
                        p.muted,
                    ),
                    None => (
                        self.t(
                            "Connect one authorized head unit over ADB.",
                            "Подключите одно авторизованное ГУ по ADB.",
                        )
                        .to_owned(),
                        p.muted,
                    ),
                },
            },
        };
        self.text(
            A::new(44., 83., 602., 25.),
            &subtitle,
            13,
            false,
            tone,
            Left,
        );
        let items = state.packages();
        if items.is_empty() {
            self.canvas
                .panel(INSTALLED_ROWS, 10., p.window, Some(p.outline));
            let message = if state.inventory.is_some() {
                self.t(
                    "No third-party apps found for this user.",
                    "У этого пользователя нет сторонних приложений.",
                )
            } else {
                self.t(
                    "Installed apps will appear here.",
                    "Здесь появятся установленные приложения.",
                )
            };
            self.text(
                INSTALLED_ROWS.inset(16., 16.),
                message,
                13,
                false,
                p.muted,
                Center,
            );
        }
        for (index, app) in items
            .iter()
            .enumerate()
            .skip(state.top)
            .take(INSTALLED_VISIBLE)
        {
            let selected = state.selected.contains(&index);
            let action = Action::InstalledSelect(index);
            let row = A::new(
                INSTALLED_ROWS.x,
                INSTALLED_ROWS.y + (index - state.top) as f32 * ROW_HEIGHT,
                INSTALLED_ROWS.w - 14.,
                34.,
            );
            let highlighted = selected || (editable && self.hot == Some(action));
            self.canvas.panel(
                row,
                7.,
                if highlighted { p.raised } else { p.window },
                Some(if selected { p.accent } else { p.outline }),
            );
            self.check_mark(A::new(row.x + 10., row.y + 8., 18., 18.), selected);
            self.text(
                A::new(row.x + 40., row.y, row.w - 188., row.h),
                &app.name,
                13,
                true,
                p.text,
                Left,
            );
            self.text(
                A::new(row.right() - 151., row.y, 137., row.h),
                &format!("{} {}", self.t("Version code", "Код версии"), app.version),
                11,
                false,
                p.muted,
                Right,
            );
            if editable {
                self.surround(row.inset(3., 3.), 5., action);
                self.hit(action, row);
            }
        }
        if let Some(bar) = Scrollbar::new(INSTALLED_ROWS, items.len(), INSTALLED_VISIBLE, state.top)
        {
            self.scrollbar(
                bar,
                Action::ScrollThumbInstalled,
                Action::ScrollInstalled(-(INSTALLED_VISIBLE as i32)),
                Action::ScrollInstalled(INSTALLED_VISIBLE as i32),
            );
        }
        self.line((44., 440.), (652., 440.), p.outline, 1.);
        match &state.phase {
            Phase::Confirming => {
                self.text(
                    A::new(44., 449., 610., 25.),
                    &format!(
                        "{} ({})?",
                        self.t("Remove selected apps", "Удалить выбранные приложения"),
                        state.selected.len()
                    ),
                    15,
                    true,
                    p.warning,
                    Left,
                );
                let detail = if state.backup {
                    self.t(
                        "Copy APKs, then remove the apps and data for this user.",
                        "Сначала сохраним APK, затем удалим приложения и данные этого пользователя.",
                    )
                } else {
                    self.t(
                        "Remove the apps and data for this user without an APK copy.",
                        "Удалим приложения и данные этого пользователя без копии APK.",
                    )
                };
                self.text(
                    A::new(44., 478., 610., 24.),
                    detail,
                    13,
                    false,
                    p.text,
                    Left,
                );
                self.choice(
                    A::new(316., 516., 132., 38.),
                    Action::InstalledCancel,
                    self.t("Cancel", "Отмена"),
                    false,
                    13,
                );
                self.choice(
                    A::new(462., 516., 190., 38.),
                    Action::InstalledConfirm,
                    self.t("Confirm removal", "Подтвердить удаление"),
                    true,
                    13,
                );
            }
            Phase::Running {
                cancel,
                done,
                total,
                ..
            } => {
                self.progress(
                    A::new(44., 467., 608., 5.),
                    *done as f32 / (*total).max(1) as f32,
                );
                self.button(
                    A::new(438., 516., 214., 38.),
                    Action::InstalledCancel,
                    self.t("Stop after current operation", "Остановить после текущей"),
                    false,
                    !cancel.load(Ordering::Relaxed),
                    12,
                );
            }
            _ => {
                let checkbox = A::new(43., 448., 368., 28.);
                self.check_mark(A::new(44., 453., 18., 18.), state.backup);
                self.text(
                    A::new(72., checkbox.y, checkbox.w - 28., checkbox.h),
                    self.t(
                        "Back up APKs before removing",
                        "Сохранить APK перед удалением",
                    ),
                    13,
                    true,
                    p.text,
                    Left,
                );
                if editable {
                    self.surround(checkbox, 5., Action::InstalledBackup);
                    self.hit(Action::InstalledBackup, checkbox);
                }
                self.text(
                    A::new(44., 481., 610., 23.),
                    self.t(
                        "Copies include base and split APKs. App data is deleted.",
                        "В копию входят файлы APK. Данные приложений удаляются.",
                    ),
                    12,
                    false,
                    p.muted,
                    Left,
                );
                self.button(
                    A::new(44., 516., 161., 38.),
                    Action::InstalledShowBackups,
                    self.t("Open backups", "Открыть папку копий"),
                    false,
                    editable,
                    12,
                );
                self.text(
                    A::new(218., 516., 200., 38.),
                    &format!(
                        "{} {}",
                        self.t("Selected:", "Выбрано:"),
                        state.selected.len()
                    ),
                    13,
                    false,
                    p.muted,
                    Right,
                );
                self.button(
                    A::new(432., 516., 220., 38.),
                    Action::InstalledRemove,
                    self.t("Remove selected…", "Удалить выбранные…"),
                    true,
                    editable && !view.scanning && !state.selected.is_empty(),
                    13,
                );
            }
        }
    }

    fn check_mark(&mut self, area: A, checked: bool) {
        let p = self.palette;
        self.canvas.panel(
            area,
            4.,
            if checked { p.accent } else { p.window },
            Some(if checked { p.accent } else { p.muted }),
        );
        if checked {
            let a = (area.x + 4., area.y + 9.);
            let b = (area.x + 8., area.y + 13.);
            let c = (area.x + 14., area.y + 5.);
            self.line(a, b, p.accent_ink, 1.8);
            self.line(b, c, p.accent_ink, 1.8);
        }
    }
}
