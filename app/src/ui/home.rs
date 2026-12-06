//! The home page: the VIN and engineering menu code card, the head unit card,
//! the APK list, and the footer that starts the workflow.

use super::*;

impl Draw<'_> {
    pub(super) fn home(&mut self, view: &View<'_>) {
        self.pin(view);
        self.device(view);
        self.current_step(view.progress, view.demo, &view.motion);
        self.apps(view);
    }

    fn pin(&mut self, view: &View<'_>) {
        let p = self.palette;
        self.canvas.gradient_panel(
            PIN_CARD,
            16.,
            p.hero_top,
            p.panel,
            blend(p.accent, p.outline, 56),
        );
        self.text(
            A::new(42., PIN_CARD.y + 12., 246., 24.),
            self.t("Head unit setup", "Подключение ГУ"),
            16,
            true,
            p.text,
            Left,
        );
        self.text(
            A::new(PIN_CARD.right() - 208., PIN_CARD.y + 15., 191., 20.),
            self.t("Head unit time · UTC+8", "Время ГУ · UTC+8"),
            12,
            false,
            p.muted,
            Right,
        );
        self.text(
            A::new(42., PIN_CARD.y + 43., 175., 20.),
            self.t("Last 4 VIN digits", "Последние 4 цифры VIN"),
            12,
            false,
            p.muted,
            Left,
        );
        let first_missing = view
            .vin_digits
            .iter()
            .position(|digit| !digit.is_ascii_digit());
        for (index, digit) in view.vin_digits.iter().enumerate() {
            let area = A::new(42. + index as f32 * 43., PIN_CARD.y + 70., 36., 42.);
            let action = Action::Vin(index);
            let focused = view.focus == Some(action);
            let needed = !view.demo
                && view.progress.kind() == Some(StepKind::Vin)
                && first_missing == Some(index);
            self.canvas.panel(
                area,
                7.,
                if focused { p.raised } else { p.window },
                Some(if focused || needed {
                    p.accent
                } else {
                    p.outline
                }),
            );
            let shown = if digit.is_ascii_digit() {
                (*digit as char).to_string()
            } else {
                "–".to_owned()
            };
            self.text(area, &shown, 19, true, p.text, Center);
            self.hit(action, area);
        }
        self.line(
            (231., PIN_CARD.y + 45.),
            (231., PIN_CARD.bottom() - 20.),
            p.outline,
            1.,
        );
        // A code printed for yesterday keeps working until the head unit
        // rolls its own date over, so the three days are offered together.
        let vin_ready = view.vin_digits.iter().all(u8::is_ascii_digit);
        let labels = [
            self.t("Yesterday", "Вчера"),
            self.t("Today", "Сегодня"),
            self.t("Tomorrow", "Завтра"),
        ];
        let code_width = (PIN_CARD.right() - 18. - 251. - 14.) / 3.;
        for (index, ((date, value), label)) in view.pins.items.iter().zip(labels).enumerate() {
            let x = 251. + index as f32 * (code_width + 7.);
            let today = index == 1;
            let short_date = date.get(5..).unwrap_or(date);
            self.text(
                A::new(x, PIN_CARD.y + 43., code_width, 20.),
                &format!("{label} · {short_date}"),
                12,
                today,
                p.muted,
                Center,
            );
            let area = A::new(x, PIN_CARD.y + 70., code_width, 42.);
            let copied = view.copied_pin == Some(index);
            let hovered = vin_ready && self.hot == Some(Action::CopyPin(index));
            self.canvas.panel(
                area,
                7.,
                if copied || today {
                    p.accent_panel
                } else {
                    p.window
                },
                Some(if copied {
                    p.accent
                } else if today || hovered {
                    blend(p.accent, p.outline, 92)
                } else {
                    p.outline
                }),
            );
            let shown = if vin_ready { value.as_str() } else { "—" };
            // A twelve character code of a newer firmware is twice as wide as
            // the eight character one this box was laid out for, so the code
            // shrinks until it fits instead of losing its end to an ellipsis.
            let size = self.canvas.fitting_size(shown, 21, true, area.w - 16.);
            self.text(
                area,
                shown,
                size,
                true,
                if !vin_ready {
                    p.muted
                } else if today || copied {
                    p.accent
                } else {
                    p.text
                },
                Center,
            );
            if vin_ready {
                self.hit(Action::CopyPin(index), area);
            }
        }
    }

    fn device(&mut self, view: &View<'_>) {
        let p = self.palette;
        self.card(DEVICE_CARD);
        let (ink, title, detail) = match view.device {
            Device::Checking => (
                p.muted,
                self.t("Checking connection", "Проверка подключения"),
                self.t("Looking for ADB.", "Проверяем доступность ADB."),
            ),
            Device::Unavailable => (
                p.bad,
                self.t("ADB unavailable", "ADB недоступен"),
                self.t(
                    "Select Refresh to look for ADB again.",
                    "Нажмите «Обновить», чтобы повторить поиск ADB.",
                ),
            ),
            Device::ScanFailed => (
                p.bad,
                self.t("ADB check failed", "Ошибка опроса ADB"),
                self.t("See Log for details.", "Подробности в журнале."),
            ),
            Device::Disconnected => (
                p.muted,
                self.t("Head unit disconnected", "ГУ не подключено"),
                self.t(
                    "Enable USB Device on the head unit and connect the cable.",
                    "Включите USB Device на ГУ и подключите кабель.",
                ),
            ),
            Device::Multiple => (
                p.warning,
                self.t(
                    "Multiple devices connected",
                    "Подключено несколько устройств",
                ),
                self.t(
                    "Leave only one head unit connected.",
                    "Оставьте подключённым одно головное устройство.",
                ),
            ),
            Device::Unauthorized => (
                p.warning,
                self.t("ADB reports unauthorized", "ADB сообщает unauthorized"),
                self.t(
                    "Check the head unit connection and refresh the status.",
                    "Проверьте подключение ГУ и обновите статус.",
                ),
            ),
            Device::Offline => (
                p.warning,
                self.t("Device is offline", "Устройство не отвечает"),
                self.t(
                    "Reconnect the cable and refresh the status.",
                    "Переподключите кабель и обновите статус.",
                ),
            ),
            Device::Ready(_) => (
                p.good,
                self.t("Head unit connected", "ГУ подключено"),
                self.t(
                    "Change the language and time zone in Head unit settings.",
                    "Язык и часовой пояс доступны в настройках ГУ.",
                ),
            ),
        };
        let detail = if view.opening_settings {
            self.t(
                "Opening system settings on the head unit…",
                "Открываем системные настройки на экране ГУ…",
            )
        } else {
            match view.device_notice {
                Some(DeviceNotice::ConnectOne) => self.t(
                    "Connect one head unit over ADB and select Refresh.",
                    "Подключите одно ГУ по ADB и нажмите «Обновить».",
                ),
                Some(DeviceNotice::SettingsOpened) => self.t(
                    "Settings opened on the head unit.",
                    "Настройки открыты на экране ГУ.",
                ),
                Some(DeviceNotice::SettingsFailed) => self.t(
                    "Could not open settings. See Log for details.",
                    "Не удалось открыть настройки ГУ. Подробности в журнале.",
                ),
                None => detail,
            }
        };
        let refresh = A::new(DEVICE_CARD.right() - 110., DEVICE_CARD.y + 18., 92., 36.);
        let settings = A::new(refresh.x - 152., refresh.y, 144., refresh.h);
        let text_width = settings.x - 78.;
        self.circle(49., DEVICE_CARD.y + 24., 4., ink);
        self.text(
            A::new(64., DEVICE_CARD.y + 11., text_width, 25.),
            title,
            15,
            true,
            p.text,
            Left,
        );
        for (row, text) in wrap_line(detail, 49).iter().take(2).enumerate() {
            self.text(
                A::new(64., DEVICE_CARD.y + 36. + row as f32 * 15., text_width, 16.),
                text,
                12,
                false,
                p.muted,
                Left,
            );
        }
        self.button(
            settings,
            Action::DeviceSettings,
            if view.opening_settings {
                self.t("Opening…", "Открываем…")
            } else {
                self.t("Language, time zone", "Язык, часовой пояс")
            },
            false,
            !view.scanning && !view.opening_settings,
            12,
        );
        self.button(
            refresh,
            Action::RefreshDevice,
            if view.scanning {
                self.t("Checking…", "Проверяем…")
            } else {
                self.t("Refresh", "Обновить")
            },
            false,
            !view.scanning && !view.opening_settings,
            13,
        );
    }

    fn apps(&mut self, view: &View<'_>) {
        let p = self.palette;
        self.card(APPS_CARD);
        self.text(
            A::new(42., APPS_CARD.y + 6., 105., 25.),
            self.t("APK / bundles", "APK / bundles"),
            15,
            true,
            p.text,
            Left,
        );
        let detail = match view.summary {
            _ if view.reading_apks => self
                .t("Reading APK manifests…", "Читаем манифесты APK…")
                .to_owned(),
            Some(ApkNotice::PickerFailed) => self
                .t(
                    "Could not open the APK picker.",
                    "Не удалось открыть окно выбора APK.",
                )
                .to_owned(),
            Some(ApkNotice::Imported { added, skipped }) => format!(
                "{} {added} · {} {skipped}",
                self.t("Added", "Добавлено"),
                self.t("Skipped", "Пропущено")
            ),
            None => self
                .t("Installation unavailable", "Установка недоступна")
                .to_owned(),
        };
        self.text(
            A::new(150., APPS_CARD.y + 7., 207., 23.),
            &detail,
            11,
            false,
            p.warning,
            Left,
        );
        if !view.apks.is_empty() {
            let size: u64 = view.apks.iter().map(|apk| apk.size).sum();
            self.text(
                A::new(360., APPS_CARD.y + 7., 151., 23.),
                &format!(
                    "{} {} · {}",
                    self.t("Files:", "Файлов:"),
                    view.apks.len(),
                    format_size(size, self.language)
                ),
                11,
                false,
                p.muted,
                Right,
            );
        }
        self.button(
            A::new(APPS_CARD.right() - 154., APPS_CARD.y + 4., 136., 29.),
            Action::AddApks,
            self.t("Add files…", "Добавить файлы…"),
            false,
            !view.reading_apks,
            12,
        );
        if view.apks.is_empty() {
            self.canvas.panel(APPS_ROWS, 8., p.window, Some(p.outline));
            self.text(
                APPS_ROWS.inset(12., 0.),
                self.t(
                    "Add APK, XAPK, APKM, or APKS files to inspect packages and versions.",
                    "Добавьте APK, XAPK, APKM или APKS, чтобы проверить пакеты и версии.",
                ),
                12,
                false,
                p.muted,
                Center,
            );
            return;
        }

        let scrollbar = Scrollbar::new(APPS_ROWS, view.apks.len(), APPS_VISIBLE, view.apps_top);
        for (index, item) in view
            .apks
            .iter()
            .enumerate()
            .skip(view.apps_top)
            .take(APPS_VISIBLE)
        {
            let row = A::new(
                APPS_ROWS.x,
                APPS_ROWS.y + (index - view.apps_top) as f32 * APK_ROW_SPACING,
                APPS_ROWS.w - 14.,
                25.,
            );
            self.canvas.panel(row, 7., p.window, Some(p.outline));
            self.text(
                A::new(row.x + 11., row.y, 192., row.h),
                &item.name,
                12,
                true,
                p.text,
                Left,
            );
            let (label, tone) = match &item.metadata {
                Ok(metadata) => {
                    let bundle = item.bundle.as_ref().map(|bundle| {
                        let splits = bundle.parts.len().saturating_sub(1);
                        format!(
                            " · {} + {splits} {}",
                            self.t("base", "base"),
                            self.t("splits", "split-файлов")
                        )
                    });
                    let bundle = bundle.as_deref().unwrap_or("");
                    if let Some(report) = view.package_report {
                        let (detail, color) = match report.status(item) {
                            apk::Installed::Match => (
                                self.t("Version matches", "Версия совпадает").to_owned(),
                                p.good,
                            ),
                            apk::Installed::Missing => (
                                self.t("Missing on head unit", "Нет на ГУ").to_owned(),
                                p.warning,
                            ),
                            apk::Installed::Different(version) => (
                                format!("{} {version}", self.t("On head unit:", "На ГУ:")),
                                p.warning,
                            ),
                            apk::Installed::Newer(version) => (
                                format!(
                                    "{} {version}",
                                    self.t("Newer on head unit:", "На ГУ новее:")
                                ),
                                p.bad,
                            ),
                            apk::Installed::Unknown => (
                                self.t("Version unconfirmed", "Версия не подтверждена")
                                    .to_owned(),
                                p.muted,
                            ),
                        };
                        (format!("{}{bundle} · {detail}", metadata.package), color)
                    } else {
                        let label = match metadata.version() {
                            Some(version) => {
                                format!("{}{bundle} · {version}", metadata.package)
                            }
                            None => format!(
                                "{}{bundle} · {}",
                                metadata.package,
                                self.t("version unknown", "версия не указана")
                            ),
                        };
                        (label, p.muted)
                    }
                }
                Err(_) => (
                    self.t("Unreadable APK · see Log", "Ошибка APK · см. журнал")
                        .to_owned(),
                    p.bad,
                ),
            };
            self.text(
                A::new(row.x + 216., row.y, row.w - 331., row.h),
                &label,
                11,
                false,
                tone,
                Left,
            );
            self.text(
                A::new(row.right() - 107., row.y, 68., row.h),
                &item.size_text(self.language),
                11,
                false,
                p.muted,
                Right,
            );
            self.icon_button(
                A::new(row.right() - 29., row.y + 2., 23., 21.),
                Action::RemoveApk(index),
                Icon::Close,
                false,
                true,
            );
        }
        if let Some(scrollbar) = scrollbar {
            self.scrollbar(
                scrollbar,
                Action::ScrollThumbApps,
                Action::ScrollApps(-(APPS_VISIBLE as i32)),
                Action::ScrollApps(APPS_VISIBLE as i32),
            );
        }
    }

    pub(super) fn footer(&mut self, view: &View<'_>) {
        let p = self.palette;
        self.line((24., 582.), (PIN_CARD.right(), 582.), p.outline, 1.);
        if view.page == Page::Installed {
            self.button(
                A::new(24., FOOTER_Y, 158., 40.),
                Action::OpenInstalled,
                self.t("Back to home", "На главную"),
                false,
                !matches!(view.removal.phase, crate::removal::Phase::Running { .. }),
                12,
            );
            return;
        }
        let settings_label = match (view.page, view.update) {
            (Page::Settings, _) => self.t("Back to home", "На главную"),
            (_, UpdateDisplay::Available(_)) => self.t("Update available", "Доступно обновление"),
            _ => self.t("Preferences…", "Параметры…"),
        };
        self.choice(
            A::new(24., FOOTER_Y, 158., 40.),
            Action::AppSettings,
            settings_label,
            view.page == Page::Settings,
            12,
        );
        if view.page == Page::Settings {
            if !view.settings_saved {
                self.text(
                    A::new(198., FOOTER_Y + 2., 295., 34.),
                    self.t(
                        "Could not save preferences.",
                        "Не удалось сохранить параметры.",
                    ),
                    13,
                    false,
                    p.bad,
                    Left,
                );
                self.choice(
                    A::new(PIN_CARD.right() - 162., FOOTER_Y, 162., 40.),
                    Action::SaveSettings,
                    self.t("Save preferences", "Сохранить"),
                    false,
                    13,
                );
            }
            return;
        }
        if view.page == Page::Home {
            self.choice(
                A::new(194., FOOTER_Y, 158., 40.),
                Action::OpenInstalled,
                self.t("Installed apps", "Приложения на ГУ"),
                false,
                12,
            );
            self.choice(
                A::new(PIN_CARD.right() - 210., FOOTER_Y, 210., 40.),
                Action::OpenProgress,
                self.t("Maintenance steps…", "Этапы обслуживания…"),
                true,
                13,
            );
        }
    }
}
