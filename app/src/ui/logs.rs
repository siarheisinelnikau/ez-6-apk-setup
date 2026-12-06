//! The command log and the confirmation that guards clearing it.

use super::*;

impl Draw<'_> {
    pub(super) fn logs(&mut self, view: &View<'_>) {
        let p = self.palette;
        let y = LOGS_CARD.y + 10.;
        let clear = A::new(LOGS_ROWS.right() - 69., y, 69., 30.);
        let copy = A::new(clear.x - 100., y, 94., 30.);
        self.text(
            A::new(LOGS_ROWS.x, y, copy.x - LOGS_ROWS.x - 8., 30.),
            self.t("Command log", "Команды и ответы"),
            17,
            true,
            p.text,
            Left,
        );
        if !view.logs.is_empty() && !view.confirm_clear_logs {
            self.choice(
                copy,
                Action::CopyLogs,
                match view.log_copy_feedback {
                    Some(LogCopyFeedback::Copied) => self.t("Copied", "Скопировано"),
                    Some(LogCopyFeedback::Failed) => self.t("Retry Copy", "Повторить"),
                    None => self.t("Copy", "Копировать"),
                },
                false,
                11,
            );
            let hot = self.hot == Some(Action::ClearLogs);
            self.text(
                clear.inset(4., 0.),
                self.t("Clear…", "Очистить…"),
                10,
                false,
                if hot { p.text } else { p.muted },
                Right,
            );
            self.surround(clear, 6., Action::ClearLogs);
            self.hit(Action::ClearLogs, clear);
        }
        let rows = log_rows(view.confirm_clear_logs);
        let count = logs_visible(view.confirm_clear_logs);
        let scrollbar = Scrollbar::new(rows, view.logs.len(), count, view.logs_top);
        for (position, entry) in view.logs.iter().enumerate().skip(view.logs_top).take(count) {
            let y = rows.y + (position - view.logs_top) as f32 * LOG_LINE;
            let (time, message) = entry.split_once(' ').unwrap_or(("", entry.as_str()));
            self.text(
                A::new(rows.x, y, 48., LOG_LINE),
                time,
                10,
                false,
                p.muted,
                Left,
            );
            let command = message.starts_with("> ");
            self.text(
                A::new(rows.x + 51., y, rows.w - 65., LOG_LINE),
                message,
                11,
                command,
                if command { p.accent } else { p.text },
                Left,
            );
        }
        if view.logs.is_empty() {
            self.text(
                rows.inset(0., 40.),
                self.t("No log entries yet", "Записей пока нет"),
                14,
                false,
                p.muted,
                Center,
            );
        }
        if view.confirm_clear_logs {
            self.clear_log_confirmation();
        }
        if view.log_copy_feedback == Some(LogCopyFeedback::Failed) {
            self.text(
                A::new(LOGS_ROWS.x, LOGS_CARD.bottom() - 21., LOGS_ROWS.w, 16.),
                self.t(
                    "Could not copy the log. Try again.",
                    "Не удалось скопировать журнал. Повторите.",
                ),
                11,
                false,
                p.bad,
                Left,
            );
        }
        if let Some(bar) = scrollbar {
            self.scrollbar(
                bar,
                Action::ScrollThumbLogs,
                Action::ScrollLogs(-(count as i32)),
                Action::ScrollLogs(count as i32),
            );
        }
    }

    fn clear_log_confirmation(&mut self) {
        let p = self.palette;
        let area = A::new(LOGS_ROWS.x, LOGS_ROWS.y - 4., LOGS_ROWS.w, 107.);
        self.canvas.panel(area, 10., p.raised, Some(p.outline));
        self.text(
            A::new(area.x + 13., area.y + 10., area.w - 26., 29.),
            self.t("Clear the command log?", "Очистить журнал команд?"),
            13,
            true,
            p.text,
            Left,
        );
        self.choice(
            A::new(area.x + 13., area.y + 55., 106., 34.),
            Action::CancelClearLogs,
            self.t("Cancel", "Отмена"),
            false,
            12,
        );
        self.choice(
            A::new(area.right() - 119., area.y + 55., 106., 34.),
            Action::ConfirmClearLogs,
            self.t("Clear log", "Очистить"),
            false,
            12,
        );
    }
}
