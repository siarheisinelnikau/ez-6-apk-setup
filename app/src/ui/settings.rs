//! The settings page: appearance, startup, the service code, and updates.

use super::*;

impl Draw<'_> {
    pub(super) fn settings(&mut self, view: &View<'_>) {
        let p = self.palette;
        let appearance = A::new(24., 66., 282., 245.);
        let engineering = A::new(318., appearance.y, LEFT_WIDTH - 294., appearance.h);
        let updates = A::new(24., 324., LEFT_WIDTH, PANEL_BOTTOM - 324.);
        let engineering_x = engineering.x + 18.;
        let engineering_width = engineering.w - 36.;
        let update_width = updates.w - 36.;
        self.text(
            A::new(24., WORKSPACE_TOP, LEFT_WIDTH, 32.),
            self.t("Preferences", "Параметры установщика"),
            23,
            true,
            p.text,
            Left,
        );
        self.card(appearance);
        self.card(engineering);
        self.text(
            A::new(42., appearance.y + 15., appearance.w - 36., 24.),
            self.t("Appearance", "Внешний вид"),
            16,
            true,
            p.text,
            Left,
        );
        self.text(
            A::new(42., appearance.y + 48., appearance.w - 36., 20.),
            self.t("Language", "Язык"),
            12,
            true,
            p.muted,
            Left,
        );
        for (index, (language, label)) in [
            (Language::English, "English"),
            (Language::Russian, "Русский"),
        ]
        .into_iter()
        .enumerate()
        {
            self.choice(
                A::new(42. + index as f32 * 127., appearance.y + 72., 119., 36.),
                Action::Language(language),
                label,
                view.language == language,
                13,
            );
        }
        self.text(
            A::new(42., appearance.y + 118., appearance.w - 36., 20.),
            self.t("Theme", "Тема"),
            12,
            true,
            p.muted,
            Left,
        );
        for (index, (theme, label)) in [
            (Theme::Graphite, self.t("Graphite", "Графит")),
            (Theme::Amber, self.t("Amber", "Янтарь")),
        ]
        .into_iter()
        .enumerate()
        {
            self.choice(
                A::new(42. + index as f32 * 127., appearance.y + 142., 119., 36.),
                Action::Theme(theme),
                label,
                view.theme == theme,
                13,
            );
        }
        let splash = A::new(42., appearance.y + 191., appearance.w - 36., 36.);
        self.check_mark(
            A::new(splash.x, splash.y + 9., 18., 18.),
            view.show_splash_on_launch,
        );
        self.text(
            A::new(splash.x + 27., splash.y, splash.w - 27., splash.h),
            self.t(
                "Show splash screen on launch",
                "Показывать заставку при запуске",
            ),
            13,
            false,
            p.text,
            Left,
        );
        self.surround(splash, 5., Action::StartupSplash);
        self.hit(Action::StartupSplash, splash);

        self.text(
            A::new(engineering_x, engineering.y + 15., engineering_width, 24.),
            self.t("Service code", "Сервисный код"),
            16,
            true,
            p.text,
            Left,
        );
        self.text(
            A::new(engineering_x, engineering.y + 48., engineering_width, 20.),
            self.t("Code prefix", "Префикс кода"),
            12,
            true,
            p.muted,
            Left,
        );
        self.field(
            A::new(engineering_x, engineering.y + 72., engineering_width, 36.),
            Action::Prefix,
            view.prefix,
            self.t("No prefix", "Пустой префикс"),
        );
        self.text(
            A::new(engineering_x, engineering.y + 118., engineering_width, 20.),
            self.t("ADB shell password", "Пароль ADB shell"),
            12,
            true,
            p.muted,
            Left,
        );
        self.field(
            A::new(engineering_x, engineering.y + 142., engineering_width, 36.),
            Action::Password,
            view.password,
            self.t("No password", "Без пароля"),
        );
        self.text(
            A::new(engineering_x, engineering.y + 182., engineering_width, 18.),
            self.t("Service code length", "Длина сервисного кода"),
            12,
            true,
            p.muted,
            Left,
        );
        self.code_length_options(
            A::new(engineering_x, engineering.y + 205., engineering_width, 29.),
            view.code_length,
        );
        self.card(updates);
        self.text(
            A::new(42., updates.y + 16., 315., 25.),
            self.t("Updates", "Обновления"),
            16,
            true,
            p.text,
            Left,
        );
        self.text(
            A::new(updates.right() - 286., updates.y + 18., 268., 23.),
            &format!(
                "{} {}",
                self.t("Installed version", "Установлена версия"),
                env!("CARGO_PKG_VERSION")
            ),
            12,
            false,
            p.muted,
            Right,
        );
        self.text(
            A::new(42., updates.y + 55., update_width - 54., 28.),
            self.t(
                "Check for updates on startup",
                "Проверять обновления при запуске",
            ),
            14,
            false,
            p.text,
            Left,
        );
        self.switch(
            A::new(updates.right() - 60., updates.y + 58., 42., 22.),
            A::new(42., updates.y + 50., update_width, 40.),
            Action::StartupCheck,
            view.check_on_startup,
        );
        self.line(
            (42., updates.y + 95.),
            (updates.right() - 18., updates.y + 95.),
            p.outline,
            1.,
        );

        let (status, color) = match view.update {
            UpdateDisplay::Blank => (
                self.t(
                    "Check for a newer version.",
                    "Проверьте, доступна ли новая версия.",
                )
                .to_owned(),
                p.muted,
            ),
            UpdateDisplay::Checking => (
                self.t("Checking for updates…", "Проверяем обновления…")
                    .to_owned(),
                p.muted,
            ),
            UpdateDisplay::Current => (
                self.t(
                    "You have the latest version.",
                    "Установлена последняя версия.",
                )
                .to_owned(),
                p.good,
            ),
            UpdateDisplay::Unpublished => (
                self.t(
                    "No compatible releases are available yet.",
                    "Подходящих релизов пока нет.",
                )
                .to_owned(),
                p.muted,
            ),
            UpdateDisplay::Unconfigured => (
                self.t(
                    "This build has no release repository configured.",
                    "Репозиторий релизов не настроен для этой сборки.",
                )
                .to_owned(),
                p.warning,
            ),
            UpdateDisplay::Failed => (
                self.t(
                    "Could not check for updates. See Log for details.",
                    "Ошибка проверки. Подробности в журнале.",
                )
                .to_owned(),
                p.bad,
            ),
            UpdateDisplay::Available(version) => (
                format!(
                    "{} {version}",
                    self.t("Update available", "Доступна версия")
                ),
                p.good,
            ),
            UpdateDisplay::Downloading(percent) => (
                format!(
                    "{} {percent}%",
                    self.t("Downloading update…", "Загрузка обновления…")
                ),
                p.text,
            ),
            UpdateDisplay::Cancelling => (
                self.t("Cancelling download…", "Отмена загрузки…")
                    .to_owned(),
                p.text,
            ),
            UpdateDisplay::Restarting => (self.t("Restarting…", "Перезапуск…").to_owned(), p.text),
            UpdateDisplay::InstallFailed | UpdateDisplay::RestartFailed => (
                self.t(
                    "Could not install the update. See Log for details.",
                    "Ошибка установки. Подробности в журнале.",
                )
                .to_owned(),
                p.bad,
            ),
        };
        self.text(
            A::new(42., updates.y + 110., update_width, 23.),
            &status,
            13,
            false,
            color,
            Left,
        );
        let busy = matches!(
            view.update,
            UpdateDisplay::Checking
                | UpdateDisplay::Downloading(_)
                | UpdateDisplay::Cancelling
                | UpdateDisplay::Restarting
        );
        let available = matches!(
            view.update,
            UpdateDisplay::Available(_) | UpdateDisplay::InstallFailed
        );
        self.button(
            A::new(42., updates.y + 151., 204., 38.),
            Action::UpdateCheck,
            self.t("Check for updates", "Проверить обновления"),
            false,
            !busy,
            13,
        );
        if available {
            self.choice(
                A::new(257., updates.y + 151., 214., 38.),
                Action::UpdateInstall,
                self.t("Download and install", "Скачать и установить"),
                true,
                13,
            );
        }
        if let UpdateDisplay::Downloading(percent) = view.update {
            self.progress(
                A::new(42., updates.y + 207., update_width, 5.),
                f32::from(*percent) / 100.,
            );
        }
    }

    /// The code length choices, which cut the offered engineering menu code.
    pub(super) fn code_length_options(&mut self, area: A, selected: CodeLength) {
        let options = [
            (CodeLength::Six, "6"),
            (CodeLength::Eight, "8"),
            (CodeLength::Twelve, "12"),
            (CodeLength::Any, self.t("Any", "Любая")),
        ];
        let width = (area.w - 24.) / 4.;
        for (index, (option, label)) in options.into_iter().enumerate() {
            self.choice(
                A::new(area.x + index as f32 * (width + 8.), area.y, width, area.h),
                Action::CodeLength(option),
                label,
                option == selected,
                12,
            );
        }
    }
}
