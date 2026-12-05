//! The command log the operator reads while the head unit works.

use super::*;

impl App {
    pub(super) fn log(&mut self, entry: String) {
        const MAX_ROWS: usize = 512;
        const MAX_ENTRY_ROWS: usize = 18;
        let following = self.logs_top
            == self
                .logs
                .len()
                .saturating_sub(ui::logs_visible(self.confirm_clear_logs));
        let (marker, message) = if let Some(message) = entry.strip_prefix("> ") {
            ("> ", message)
        } else if let Some(message) = entry.strip_prefix("< ") {
            ("< ", message)
        } else {
            ("", entry.as_str())
        };
        let mut characters = message.chars();
        let bounded: String = characters.by_ref().take(4096).collect();
        let mut rows = bounded
            .lines()
            .flat_map(|line| ui::wrap_line(&escape_log_field(line), ui::LOG_COLUMNS))
            .take(MAX_ENTRY_ROWS + 1)
            .collect::<Vec<_>>();
        let clipped = rows.len() > MAX_ENTRY_ROWS || characters.next().is_some();
        rows.truncate(MAX_ENTRY_ROWS);
        if clipped {
            rows.push("…".to_owned());
        }
        let time = stamp();
        self.logs
            .extend(rows.into_iter().enumerate().map(|(index, row)| {
                let time = if index == 0 { time.as_str() } else { "" };
                format!("{time} {marker}{row}")
            }));
        let dropped = self.logs.len().saturating_sub(MAX_ROWS);
        self.logs.drain(..dropped);
        self.logs_top = if following {
            self.logs
                .len()
                .saturating_sub(ui::logs_visible(self.confirm_clear_logs))
        } else {
            self.logs_top.saturating_sub(dropped)
        };
        self.mark_dirty();
    }

    pub(super) fn log_text(&mut self, en: &str, ru: &str) {
        let line = if self.settings.language == Language::English {
            en
        } else {
            ru
        };
        self.log(line.to_owned());
    }

    pub(super) fn log_action(&mut self, action: Action) {
        let (en, ru) = match action {
            Action::DeviceSettings => ("> Open head unit settings", "> Открыть настройки ГУ"),
            Action::AppSettings if self.page == Page::Settings => {
                ("> Back to home", "> На главную")
            }
            Action::AppSettings => ("> Open preferences", "> Открыть параметры"),
            Action::OpenInstalled => ("> Open installed apps", "> Открыть приложения на ГУ"),
            Action::InstalledRefresh => {
                ("> Refresh installed apps", "> Обновить список приложений")
            }
            Action::InstalledRemove => {
                ("> Review app removal", "> Проверить выбор перед удалением")
            }
            Action::Language(_) => ("> Change interface language", "> Изменить язык интерфейса"),
            Action::Theme(_) => ("> Change theme", "> Изменить тему"),
            Action::StartupCheck => (
                "> Change startup update check",
                "> Изменить проверку обновлений при запуске",
            ),
            Action::StartupSplash => (
                "> Change launch splash preference",
                "> Изменить показ заставки при запуске",
            ),
            Action::RefreshDevice => ("> Refresh head unit status", "> Обновить статус ГУ"),
            Action::AddApks => ("> Select APK files", "> Выбрать APK"),
            Action::SaveSettings => ("> Save preferences", "> Сохранить параметры"),
            Action::OpenProgress => ("> Open maintenance steps", "> Открыть этапы обслуживания"),
            Action::DialogClose => ("> Close current view", "> Закрыть текущий экран"),
            Action::ProgressNext => ("> Continue workflow", "> Продолжить маршрут"),
            Action::ProgressShowSummary => ("> Open workflow report", "> Открыть итог"),
            Action::ProgressReset => ("> Restart workflow action", "> Начать действие заново"),
            #[cfg(debug_assertions)]
            Action::ProgressMode => ("> Switch test mode", "> Переключить режим проверки"),
            Action::ProgressInspect(step) if step < STEPS.len() => {
                let (en, ru) = STEPS[step].display_name(!self.maintenance.mode.is_live());
                let title = if self.settings.language == Language::English {
                    en
                } else {
                    ru
                };
                let number = self.maintenance.steps().number(step);
                self.log(format!("> {number} · {title}"));
                return;
            }
            Action::EnterVin => ("> Open VIN entry", "> Перейти к вводу VIN"),
            Action::OpenApkList => ("> Open APK list", "> Перейти к списку APK"),
            Action::ReplayScene => ("> Replay step animation", "> Повторить анимацию этапа"),
            Action::CancelProgressCheck => ("> Cancel check", "> Отменить проверку"),
            Action::CodeLength(_) => ("> Change code length", "> Изменить длину кода"),
            _ => return,
        };
        self.log_text(en, ru);
    }

    /// Reports a step the operator decided in the demo, so the log never
    /// reads like the head unit answered a command it was never given.
    pub(super) fn log_step_result(&mut self, index: usize, outcome: Outcome) {
        let step = &STEPS[index];
        let english = self.settings.language == Language::English;
        let local = |(en, ru)| if english { en } else { ru };
        let Some(caption) = self.maintenance.mode.caption() else {
            return;
        };
        let caption = local(caption);
        let action = match step.kind {
            StepKind::AdbClient => "adb version",
            StepKind::Discovery | StepKind::AdbReady | StepKind::Reconnect => "adb devices -l",
            _ => local(step.name),
        };
        let result = match outcome {
            Outcome::Success => step.success,
            Outcome::Failure => step.failure,
            Outcome::AlreadyPresent if step.kind == StepKind::InstallerCheck => {
                ("The installer API responds.", "API установки уже отвечает.")
            }
            Outcome::AlreadyPresent => (
                "The selected versions already match.",
                "Выбранные версии уже совпадают.",
            ),
            Outcome::Denied => ("Package approval was denied.", "Прошивка отклонила пакет."),
            _ => return,
        };
        self.log(format!("> {caption} · {action}"));
        self.log(format!("< {caption} · {}", local(result)));
    }
}
