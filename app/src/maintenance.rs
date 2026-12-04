//! The maintenance workflow as data: the steps it shows, the outcome each
//! one can reach, and the rules for moving between them. Nothing here knows
//! about the head unit, the window, or the demo — it is the state machine
//! both of those drive, which is why the two can never disagree.

pub struct Step {
    pub kind: StepKind,
    pub name: (&'static str, &'static str),
    pub purpose: (&'static str, &'static str),
    pub pending: (&'static str, &'static str),
    pub success: (&'static str, &'static str),
    pub failure: (&'static str, &'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    Vin,
    Connection,
    AdbClient,
    Discovery,
    AdbReady,
    ApkRead,
    Inventory,
    InstallerCheck,
    InstallerPrepare,
    InstallerRestart,
    Reconnect,
    InstallerVerify,
    Admission,
    Transfer,
    Install,
    AppCheck,
    Summary,
}

impl StepKind {
    pub fn can_check_adb(self) -> bool {
        matches!(
            self,
            Self::Connection | Self::AdbClient | Self::Discovery | Self::AdbReady
        )
    }

    /// Steps a live installation performs by itself: the environment check,
    /// the unlock, the transfer, and the installation. The head unit
    /// restart, the reconnection, and the approval check belong to the
    /// firmware installer API and are never run live.
    pub fn is_install_stage(self) -> bool {
        matches!(
            self,
            Self::InstallerCheck | Self::InstallerPrepare | Self::Transfer | Self::Install
        )
    }

    /// The two steps that rewrite the firmware's own payload and bounce the
    /// head unit: the one that plants the unlock script through
    /// `hidden_api_blacklist_exemptions`, and the one that restarts the
    /// framework to apply the property. They are the stages the MazdaUnlock
    /// manual carried as `codes/unlock1.txt` and `codes/unlock2.txt`, and
    /// the only ones whose outcome survives a cancelled install — a payload
    /// left behind, or a property the framework re-reads at every start.
    pub fn is_risky(self) -> bool {
        matches!(self, Self::InstallerPrepare | Self::InstallerRestart)
    }

    /// The label the UI pins on a risky step: the chip on its row in the
    /// step list and the one on the detail panel. It lives next to
    /// `is_risky`, so the red row and the marker can never disagree about
    /// which step they mark.
    pub fn risky_label(self) -> Option<(&'static str, &'static str)> {
        self.is_risky().then_some(("risky", "риск"))
    }

    /// What a live run says this step does. The step table describes the
    /// firmware installer API that the demo rehearses; a live run drives the
    /// head unit with `pm install -r -g`, and names the work it can
    /// actually point at. `None` keeps the step's own wording for both.
    pub fn live_purpose(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::InstallerCheck => Some((
                "Authorize ADB shell and read the installer property.",
                "Авторизуем ADB shell и читаем свойство установщика.",
            )),
            Self::InstallerPrepare => Some((
                "Plant the unlock payload and switch the checks off.",
                "Сажаем payload разблокировки и выключаем проверки.",
            )),
            Self::Transfer => Some((
                "Send the APKs that need installing to the head unit.",
                "Передаём на ГУ APK, которые нужно установить.",
            )),
            Self::Install => Some((
                "Install each APK with `pm install -r -g`.",
                "Ставим каждый APK командой `pm install -r -g`.",
            )),
            Self::Summary => Some((
                "Review matches, missing apps, other versions\nand packages that could not be verified.",
                "Посмотрите, какие версии совпали, чего нет\nна ГУ и какие пакеты не удалось сверить.",
            )),
            _ => None,
        }
    }

    /// What a live run reports for an outcome the step table only words for
    /// the firmware installer API: the checks it switched off, not the API it
    /// could not reach.
    pub fn live_outcome(self, outcome: Outcome) -> Option<(&'static str, &'static str)> {
        match (self, outcome) {
            (Self::InstallerPrepare, Outcome::Success) => Some((
                "The installer checks are off.",
                "Проверки установщика выключены.",
            )),
            (Self::InstallerCheck, Outcome::AlreadyPresent) => Some((
                "The installer is already unlocked.",
                "Установщик уже разблокирован.",
            )),
            // Nothing approves the files in a live run; the version check
            // decided which ones need installing.
            (Self::Transfer, Outcome::Pending) => Some((
                "Waiting to transfer the APKs that need installing.",
                "Готовим к передаче APK, которые нужно установить.",
            )),
            (Self::Install, Outcome::Success) => Some((
                "The head unit reported Success. Verify the versions in the next step.",
                "ГУ сообщил Success. Сверьте версии на следующем этапе.",
            )),
            _ => None,
        }
    }
}

pub const VIN: usize = 0;
pub const USB_DEVICE: usize = 1;
pub const ADB_CLIENT: usize = 2;
pub const DISCOVERY: usize = 3;
pub const ADB_READY: usize = 4;
pub const APK_READ: usize = 5;
pub const INVENTORY: usize = 6;
pub const INSTALLER_CHECK: usize = 7;
pub const INSTALLER_PREPARE: usize = 8;
pub const RECONNECT: usize = 10;
pub const ADMISSION: usize = 12;
pub const TRANSFER: usize = 13;
pub const INSTALL: usize = 14;
pub const APP_CHECK: usize = 15;
pub const SUMMARY: usize = 16;

pub const STEPS: [Step; 17] = [
    Step {
        kind: StepKind::Vin,
        name: ("Last four VIN digits", "Последние 4 цифры VIN"),
        purpose: ("Enter the last four digits of your VIN.\nA saved four-digit value completes this step.", "Введите последние четыре цифры VIN.\nСохранённое значение завершает этап."),
        pending: ("Enter the four digits on the home screen.", "Введите четыре цифры на главном экране."),
        success: ("All four digits are present.", "Все четыре цифры заполнены."),
        failure: ("The VIN entry is incomplete.", "В VIN не хватает цифр."),
    },
    Step {
        kind: StepKind::Connection,
        name: ("USB Host → Device", "USB Host → Device"),
        purpose: (
            "1. Tap the clock 7–10 times on the home screen.\n2. Enter the issued PIN. Tap the left button.\n3. In the first row, switch Host to Device.",
            "1. На рабочем столе ГУ коснитесь часов 7–10 раз\n2. Введите выданный PIN и нажмите левую кнопку\n3. В первой строке смените Host на Device",
        ),
        pending: ("Set Device mode and connect the cable.", "Выберите Device и подключите кабель."),
        success: ("The PC sees the ADB interface.", "Компьютер видит интерфейс ADB."),
        failure: ("The USB connection is unavailable.", "USB-подключение недоступно."),
    },
    Step {
        kind: StepKind::AdbClient,
        name: ("Prepare ADB on the PC", "Подготовка ADB на ПК"),
        purpose: ("Extract bundled ADB files if needed.\nCheck that adb version runs on the PC.", "Готовим встроенные файлы ADB.\nПроверяем запуск командой adb version."),
        pending: ("Preparing the ADB client.", "Готовим клиент ADB."),
        success: ("ADB runs on the PC.", "ADB запускается на ПК."),
        failure: ("No working ADB client was found.", "Рабочий клиент ADB не найден."),
    },
    Step {
        kind: StepKind::Discovery,
        name: ("Find the head unit", "Поиск ГУ"),
        purpose: ("Poll the connection until one unambiguous\ndevice is visible.", "Опрашиваем подключение, пока ADB\nне обнаружит одно устройство."),
        pending: ("Waiting for one device.", "Ждём подключения одного устройства."),
        success: ("One device is visible.", "В списке видно одно устройство."),
        failure: ("Could not identify a single device.", "Не удалось выделить одно устройство."),
    },
    Step {
        kind: StepKind::AdbReady,
        name: ("ADB readiness", "Готовность ADB"),
        purpose: ("Check on the PC that ADB lists the head unit\nwith the device status.", "Проверяем на ПК, что ADB видит ГУ\nсо статусом device."),
        pending: ("Waiting for ADB to report device.", "Ждём статуса device от ADB."),
        success: ("ADB lists the head unit with device status.", "ADB видит ГУ со статусом device."),
        failure: ("ADB did not report device status.", "Статус device не получен."),
    },
    Step {
        kind: StepKind::ApkRead,
        name: ("Inspect APKs", "Проверка APK"),
        purpose: ("Read each APK on the PC and extract\nits package name and version.", "Читаем каждый APK на ПК и извлекаем\nимя пакета и версию."),
        pending: ("Add APK files on the home screen.", "Добавьте APK на главном экране."),
        success: ("The selected APK manifests were read.", "Манифесты выбранных APK прочитаны."),
        failure: ("At least one APK could not be read.", "Не удалось прочитать один или несколько APK."),
    },
    Step {
        kind: StepKind::Inventory,
        name: ("Check installed apps", "Проверка установленных"),
        purpose: ("Compare installed package names and versions.\nSkip transfer for matching apps.", "Сверяем имена пакетов и версии на ГУ.\nСовпадающие приложения пропускаем."),
        pending: ("Waiting for the installed app inventory.", "Ждём список установленных приложений."),
        success: ("The required packages were identified.", "Определено, какие пакеты ещё нужны."),
        failure: ("Installed versions could not be checked.", "Не удалось сверить установленные версии."),
    },
    Step {
        kind: StepKind::InstallerCheck,
        name: ("Check the installer API", "Готовность API установки"),
        purpose: ("Check whether the supported install service\nis already responding on the head unit.", "Проверяем, отвечает ли штатный\nсервис установки на ГУ."),
        pending: ("Waiting for the installer status.", "Ждём статус установщика."),
        success: ("The installer needs preparation.", "Установщик нужно подготовить."),
        failure: ("Could not determine the installer status.", "Не удалось определить статус установщика."),
    },
    Step {
        kind: StepKind::InstallerPrepare,
        name: ("Prepare the installer", "Подготовка установщика"),
        purpose: ("Prepare the supported installer component.\nThe component in this demo starts at boot.", "Готовим штатный компонент установки.\nВ этом демо он загружается при старте ГУ."),
        pending: ("Waiting for installer preparation.", "Ждём подготовки установщика."),
        success: ("The component is ready for startup.", "Компонент подготовлен к запуску."),
        failure: ("Installer preparation did not complete.", "Не удалось подготовить установщик."),
    },
    Step {
        kind: StepKind::InstallerRestart,
        name: ("Restart to activate", "Перезапуск для активации"),
        purpose: ("The prepared component loads once the head\nunit restarts. USB can return to Host mode.", "Перезапуск загружает подготовленный\nкомпонент. USB может вернуться в Host."),
        pending: ("Waiting for the head unit to restart.", "Ждём перезапуска ГУ."),
        success: ("The head unit started. Restore USB Device mode.", "ГУ запустилось. Восстановите режим Device."),
        failure: ("The head unit did not restart.", "Перезапуск ГУ не подтвердился."),
    },
    Step {
        kind: StepKind::Reconnect,
        name: ("Restore USB Device", "Вернуть USB Device"),
        purpose: ("Enter the issued PIN again and select Device.\nWait for the same head unit to return in ADB.", "Снова введите PIN и выберите Device.\nЖдём возвращения того же ГУ в ADB."),
        pending: ("Waiting for the same head unit in Device mode.", "Ждём то же ГУ в режиме Device."),
        success: ("The same head unit is back in ADB.", "То же ГУ снова доступно по ADB."),
        failure: ("The ADB connection did not return.", "Связь по ADB не восстановилась."),
    },
    Step {
        kind: StepKind::InstallerVerify,
        name: ("Verify the installer API", "Проверка API установки"),
        purpose: ("With ADB restored, verify that the installer\nAPI responds before checking package approval.", "После возврата ADB проверяем ответ API.\nТолько затем проверяем допуск APK."),
        pending: ("Waiting for the installer API to respond.", "Ждём ответа API установки."),
        success: ("The installer API is responding.", "API установки отвечает."),
        failure: ("The installer API did not respond.", "API установки не ответил."),
    },
    Step {
        kind: StepKind::Admission,
        name: ("Check approval", "Проверка допуска"),
        purpose: ("Ask the supported install interface\nwhether it accepts the package.", "Поддерживаемый интерфейс проверяет,\nдопущен ли пакет к установке."),
        pending: ("Waiting for an approval decision.", "Ждём решения о допуске пакета."),
        success: ("The package was accepted.", "Пакет допущен к установке."),
        failure: ("The approval check did not finish.", "Проверка допуска не завершилась."),
    },
    Step {
        kind: StepKind::Transfer,
        name: ("Transfer APKs", "Передача APK"),
        purpose: ("Send approved files through the supported\ninterface and track each file's progress.", "Передаём допущенные APK через штатный\nинтерфейс и следим за ходом передачи."),
        pending: ("Waiting to transfer approved APK files.", "Готовим к передаче допущенные APK."),
        success: ("All required files arrived.", "Все нужные файлы переданы."),
        failure: ("The transfer was interrupted.", "Передача прервалась."),
    },
    Step {
        kind: StepKind::Install,
        name: ("Install apps", "Установка приложений"),
        purpose: ("Wait for the supported installer and\nretain its result for each package.", "Ждём штатный установщик и сохраняем\nрезультат каждого пакета."),
        pending: ("Waiting for installation results.", "Ждём результаты установки."),
        success: ("Installation and versions are confirmed.", "Установка и версии подтверждены."),
        failure: ("Could not confirm all installations.", "Установка всех APK не подтверждена."),
    },
    Step {
        kind: StepKind::AppCheck,
        name: ("Verify installed versions", "Сверка версий на ГУ"),
        purpose: ("Read the installed versions again to check\nwhether the expected apps are on the head unit.", "Повторно читаем версии на ГУ, чтобы\nпроверить, появились ли нужные приложения."),
        pending: ("Waiting to verify the installed apps.", "Ждём проверки установленных приложений."),
        success: ("The expected apps and versions match.", "Имена пакетов и версии совпадают."),
        failure: ("A package or version does not match.", "Имя или версия пакета не совпали."),
    },
    Step {
        kind: StepKind::Summary,
        name: ("Summary", "Итог"),
        purpose: ("Show installed, already present, declined,\nand unfinished packages separately.", "Показываем установленные, уже имеющиеся,\nотклонённые и незавершённые пакеты."),
        pending: ("Collecting results for the selected files.", "Собираем результаты по выбранным APK."),
        success: ("The results are ready to review.", "Результаты готовы к просмотру."),
        failure: ("Some results could not be confirmed.", "Часть результатов не подтверждена."),
    },
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Outcome {
    #[default]
    Pending,
    Success,
    AlreadyPresent,
    Skipped,
    Unavailable,
    Failure,
    Denied,
}

impl Outcome {
    pub fn succeeded(self) -> bool {
        matches!(self, Self::Success | Self::AlreadyPresent | Self::Skipped)
    }
}

#[derive(Clone, Copy, Default)]
pub struct Progress {
    index: usize,
    outcomes: [Outcome; STEPS.len()],
    live: bool,
    redetect_target: bool,
}

impl Progress {
    pub fn live() -> Self {
        let mut progress = Self {
            live: true,
            ..Self::default()
        };
        progress.mark_firmware_only_steps();
        progress
    }

    /// Marks the stages a live installation cannot run — they need the
    /// firmware installer API — while keeping the install stages actionable.
    fn mark_firmware_only_steps(&mut self) {
        for (step, outcome) in self
            .outcomes
            .iter_mut()
            .enumerate()
            .take(APP_CHECK)
            .skip(INSTALLER_CHECK)
        {
            if !STEPS[step].kind.is_install_stage() {
                *outcome = Outcome::Unavailable;
            }
        }
    }

    /// Moves past the firmware stages so the workflow never rests on a step
    /// the live installation is unable to complete.
    fn advance_past_firmware_steps(&mut self) {
        while self.index < STEPS.len() && self.outcomes[self.index] == Outcome::Unavailable {
            self.index += 1;
        }
    }

    pub fn current(self) -> Option<usize> {
        (self.index < STEPS.len()).then_some(self.index)
    }

    /// The shown step before the current one.
    pub fn previous(self) -> Option<usize> {
        self.shown()
            .into_iter()
            .take_while(|&step| step < self.index)
            .last()
    }

    /// The shown step after the current one.
    pub fn next(self) -> Option<usize> {
        self.shown().into_iter().find(|&step| step > self.index)
    }

    pub fn status(self, step: usize) -> Outcome {
        self.outcomes[step]
    }

    pub fn outcome(self) -> Outcome {
        self.current()
            .map_or(Outcome::Pending, |step| self.status(step))
    }

    pub fn kind(self) -> Option<StepKind> {
        self.current().map(|i| STEPS[i].kind)
    }

    /// The steps this run lists, in order: every step of the demo, and of a
    /// live run the ones it can do. The firmware stages a live run never
    /// performs are not shown as four rows that can only ever read
    /// "Unavailable".
    pub fn shown(self) -> Vec<usize> {
        (0..STEPS.len())
            .filter(|&step| self.outcomes[step] != Outcome::Unavailable)
            .collect()
    }

    /// The number a step is listed under, counting only the shown steps.
    pub fn number(self, step: usize) -> usize {
        self.shown()
            .iter()
            .position(|&shown| shown == step)
            .map_or(step + 1, |position| position + 1)
    }

    /// How far along the shown steps the run is.
    pub fn fraction(self) -> f32 {
        let shown = self.shown();
        let done = shown
            .iter()
            .filter(|&&step| self.outcomes[step].succeeded())
            .count();
        done as f32 / shown.len().max(1) as f32
    }

    /// How many of the shown steps are done, for "Completed n/m".
    pub fn shown_completed(self) -> usize {
        self.shown()
            .into_iter()
            .filter(|&step| self.outcomes[step].succeeded())
            .count()
    }

    pub fn sync_vin(&mut self, ready: bool) -> bool {
        if ready && self.current() == Some(VIN) {
            self.outcomes[VIN] = Outcome::Success;
            self.advance()
        } else if !ready && self.index > 0 {
            let adb_client = self.outcomes[ADB_CLIENT];
            *self = Self::live();
            self.outcomes[ADB_CLIENT] = adb_client;
            true
        } else {
            false
        }
    }

    pub fn record_adb_client(&mut self, available: bool) {
        self.outcomes[ADB_CLIENT] = if available {
            Outcome::Success
        } else {
            Outcome::Failure
        };
    }

    pub fn refresh_apk_check(&mut self, outcome: Outcome) -> bool {
        if self.current() != Some(APK_READ) {
            return false;
        }
        let changed = self.outcomes[APK_READ] != outcome;
        if changed {
            self.outcomes[APK_READ] = outcome;
        }
        changed
    }

    pub fn reset_files(&mut self) {
        if self.live && self.index >= APK_READ {
            self.index = APK_READ;
            self.outcomes[APK_READ..].fill(Outcome::Pending);
            self.redetect_target = false;
            self.mark_firmware_only_steps();
        }
    }

    pub fn recheck_install_inventory(&mut self) {
        self.index = INVENTORY;
        self.outcomes[INVENTORY..].fill(Outcome::Pending);
        self.mark_firmware_only_steps();
    }

    pub fn mark(&mut self, outcome: Outcome) -> bool {
        let Some(step) = self.current() else {
            return false;
        };
        if self.outcome() != Outcome::Pending
            || matches!(
                outcome,
                Outcome::Pending | Outcome::Skipped | Outcome::Unavailable
            )
        {
            return false;
        }
        match outcome {
            Outcome::Denied if STEPS[step].kind != StepKind::Admission => return false,
            Outcome::AlreadyPresent
                if !matches!(
                    STEPS[step].kind,
                    StepKind::Inventory | StepKind::InstallerCheck
                ) =>
            {
                return false;
            }
            _ => {}
        }
        self.outcomes[step] = outcome;
        true
    }

    pub fn retry_start(self) -> Option<usize> {
        let step = self.current()?;
        if self.status(step) != Outcome::Failure {
            return None;
        }
        if self.live && self.redetect_target && step >= DISCOVERY {
            return Some(DISCOVERY);
        }
        Some(match STEPS[step].kind {
            kind if kind.can_check_adb() => USB_DEVICE,
            StepKind::InstallerPrepare => INSTALLER_CHECK,
            StepKind::InstallerRestart => USB_DEVICE,
            StepKind::Reconnect | StepKind::InstallerVerify => RECONNECT,
            StepKind::Admission | StepKind::Transfer | StepKind::Install => INVENTORY,
            StepKind::AppCheck if !self.live => INVENTORY,
            _ => step,
        })
    }

    pub fn rediscover_on_retry(&mut self) {
        self.redetect_target = true;
    }

    pub fn retry(&mut self) -> bool {
        let Some(start) = self.retry_start() else {
            return false;
        };
        self.outcomes[start..=self.index].fill(Outcome::Pending);
        if self.live {
            self.mark_firmware_only_steps();
        }
        self.index = start;
        self.redetect_target = false;
        true
    }

    pub fn review_packages_after_denial(&mut self) -> bool {
        if self.outcome() != Outcome::Denied {
            return false;
        }
        self.outcomes[APK_READ..].fill(Outcome::Pending);
        if self.live {
            self.mark_firmware_only_steps();
        }
        self.index = APK_READ;
        true
    }

    pub fn advance(&mut self) -> bool {
        let outcome = self.outcome();
        if !outcome.succeeded() && outcome != Outcome::Unavailable {
            return false;
        }
        match outcome {
            Outcome::AlreadyPresent if self.index == INVENTORY => {
                // The firmware stages a live run never performs stay what
                // they are: marking them skipped would list them again.
                for outcome in &mut self.outcomes[INSTALLER_CHECK..=APP_CHECK] {
                    if *outcome != Outcome::Unavailable {
                        *outcome = Outcome::Skipped;
                    }
                }
                self.index = SUMMARY;
            }
            // Live: the installer is already unlocked, so both risky stages
            // are skipped — the property needs no planting, and the restart
            // belongs to the firmware installer API a live run never
            // performs. The demo models a responding firmware installer API
            // and jumps straight to the approval check.
            Outcome::AlreadyPresent if self.live && self.index == INSTALLER_CHECK => {
                self.outcomes[INSTALLER_PREPARE] = Outcome::Skipped;
                self.index = INSTALLER_PREPARE + 1;
                self.advance_past_firmware_steps();
            }
            // Live: the unlock stage found the property already false and
            // planted nothing — the same outcome as the check above, from
            // the stage of its own.
            Outcome::AlreadyPresent if self.live && self.index == INSTALLER_PREPARE => {
                self.index += 1;
                self.advance_past_firmware_steps();
            }
            Outcome::AlreadyPresent => {
                self.outcomes[INSTALLER_CHECK + 1..ADMISSION].fill(Outcome::Skipped);
                self.index = ADMISSION;
            }
            _ => {
                self.index += 1;
                self.advance_past_firmware_steps();
            }
        }
        true
    }

    pub fn show_summary(&mut self) -> bool {
        if !self.live || !(INVENTORY..SUMMARY).contains(&self.index) {
            return false;
        }
        self.index = SUMMARY;
        self.outcomes[SUMMARY] = Outcome::Success;
        true
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "a test reports a problem by panicking, and unwrap is the shortest way to say which assertion failed"
    )]
    use super::*;

    #[test]
    fn each_demo_step_can_fail_retry_and_succeed() {
        let mut progress = Progress::default();
        for index in 0..STEPS.len() {
            assert_eq!(progress.current(), Some(index));
            assert_eq!(progress.shown_completed(), index);
            assert!(!progress.advance());
            assert!(progress.mark(Outcome::Failure));
            assert!(!progress.advance());
            assert!(!progress.mark(Outcome::Success));
            assert!(progress.retry());
            while progress.current() != Some(index) {
                assert!(progress.mark(Outcome::Success));
                assert!(progress.advance());
            }
            assert!(progress.mark(Outcome::Success));
            assert_eq!(progress.shown_completed(), index + 1);
            assert!(progress.advance());
        }
        assert_eq!(progress.current(), None);
        assert_eq!(progress.fraction(), 1.);
        assert_eq!(progress.previous(), Some(STEPS.len() - 1));
        assert_eq!(progress.next(), None);
    }

    /// The red rows: exactly the two stages that plant the unlock payload
    /// and restart the framework, and no others.
    #[test]
    fn the_unlock_steps_are_the_marked_risky_ones() {
        let risky: Vec<StepKind> = STEPS
            .iter()
            .map(|step| step.kind)
            .filter(|&kind| kind.is_risky())
            .collect();
        assert_eq!(
            risky,
            vec![StepKind::InstallerPrepare, StepKind::InstallerRestart]
        );
    }

    /// Only the risky steps carry the marker, and the marker is written in
    /// both languages: an empty or untranslated chip would name nothing.
    #[test]
    fn only_risky_steps_carry_a_risky_label() {
        for step in &STEPS {
            match step.kind.risky_label() {
                Some((english, russian)) => {
                    assert!(step.kind.is_risky());
                    assert!(!english.trim().is_empty(), "{english:?}");
                    assert!(!russian.trim().is_empty(), "{russian:?}");
                    assert_ne!(english, russian);
                }
                None => assert!(!step.kind.is_risky()),
            }
        }
    }

    /// A failed prepare repeats the check that gates it; a failed restart
    /// repeats the cable, because the restart is what sends USB back to
    /// Host. The risky pair retries like every other step — the red is a
    /// warning, not a different rule.
    #[test]
    fn a_risky_stage_that_failed_repeats_what_it_depends_on() {
        let restart = STEPS
            .iter()
            .position(|step| step.kind == StepKind::InstallerRestart)
            .expect("the workflow carries the restart step");

        let mut progress = Progress::default();
        while progress.kind() != Some(StepKind::InstallerPrepare) {
            assert!(progress.mark(Outcome::Success));
            assert!(progress.advance());
        }
        assert!(progress.mark(Outcome::Failure));
        assert!(!progress.advance());
        assert!(progress.retry());
        assert_eq!(progress.current(), Some(INSTALLER_CHECK));

        while progress.kind() != Some(StepKind::InstallerRestart) {
            assert!(progress.mark(Outcome::Success));
            assert!(progress.advance());
        }
        assert_eq!(progress.current(), Some(restart));
        assert!(progress.mark(Outcome::Failure));
        assert!(progress.retry());
        assert_eq!(progress.current(), Some(USB_DEVICE));
    }

    /// In a live run only the prepare half of the risky pair is on screen:
    /// the restart belongs to the firmware installer API and a live run
    /// never performs it, so it is not listed as a red row that can only
    /// ever read "Unavailable".
    #[test]
    fn a_live_run_lists_the_risky_prepare_stage_only() {
        let restart = STEPS
            .iter()
            .position(|step| step.kind == StepKind::InstallerRestart)
            .expect("the workflow carries the restart step");

        let live = Progress::live();
        assert!(live.shown().contains(&INSTALLER_PREPARE));
        assert!(!live.shown().contains(&restart));
        assert_eq!(live.status(restart), Outcome::Unavailable);

        let demo = Progress::default();
        assert!(demo.shown().contains(&INSTALLER_PREPARE));
        assert!(demo.shown().contains(&restart));
    }

    #[test]
    fn valid_saved_vin_advances_and_exposes_neighbors() {
        let mut progress = Progress::live();
        assert_eq!(progress.current(), Some(VIN));
        assert_eq!(progress.previous(), None);
        assert_eq!(progress.next(), Some(USB_DEVICE));
        assert!(progress.sync_vin(true));
        assert_eq!(progress.status(VIN), Outcome::Success);
        assert_eq!(progress.current(), Some(USB_DEVICE));
        assert_eq!(progress.previous(), Some(VIN));
        assert!(!progress.sync_vin(true));
        assert!(progress.sync_vin(false));
        assert_eq!(progress.current(), Some(VIN));
    }

    #[test]
    fn firmware_denial_and_already_present_have_distinct_paths() {
        let mut inventory = Progress::default();
        for _ in 0..INVENTORY {
            assert!(!inventory.mark(Outcome::Denied));
            assert!(inventory.mark(Outcome::Success));
            assert!(inventory.advance());
        }
        let mut denied = inventory;
        while denied.current() != Some(ADMISSION) {
            assert!(denied.mark(Outcome::Success));
            assert!(denied.advance());
        }
        assert!(denied.mark(Outcome::Denied));
        assert!(!denied.retry());
        assert!(!denied.advance());
        assert!(denied.review_packages_after_denial());
        assert_eq!(denied.current(), Some(APK_READ));

        assert!(inventory.mark(Outcome::AlreadyPresent));
        assert!(inventory.advance());
        assert_eq!(inventory.current(), Some(SUMMARY));
        assert!(inventory.outcomes[INSTALLER_CHECK..=APP_CHECK]
            .iter()
            .all(|&status| status == Outcome::Skipped));
    }

    #[test]
    fn responding_installer_skips_setup_restart_and_reconnect() {
        let mut progress = Progress::default();
        while progress.current() != Some(INSTALLER_CHECK) {
            assert!(progress.mark(Outcome::Success));
            assert!(progress.advance());
        }
        let mut setup_required = progress;
        assert!(setup_required.mark(Outcome::Success));
        assert!(setup_required.advance());
        for kind in [
            StepKind::InstallerPrepare,
            StepKind::InstallerRestart,
            StepKind::Reconnect,
            StepKind::InstallerVerify,
        ] {
            assert!(setup_required.kind() == Some(kind));
            assert!(setup_required.mark(Outcome::Success));
            assert!(setup_required.advance());
        }
        assert_eq!(setup_required.current(), Some(ADMISSION));

        assert!(progress.mark(Outcome::AlreadyPresent));
        assert!(progress.advance());
        assert_eq!(progress.current(), Some(ADMISSION));
        assert!(progress.outcomes[INSTALLER_CHECK + 1..ADMISSION]
            .iter()
            .all(|&status| status == Outcome::Skipped));
    }

    #[test]
    fn retry_reuses_a_confirmed_restart_and_rechecks_packages_before_reinstalling() {
        let mut progress = Progress::default();
        for _ in 0..RECONNECT + 1 {
            assert!(progress.mark(Outcome::Success));
            assert!(progress.advance());
        }
        assert!(progress.kind() == Some(StepKind::InstallerVerify));
        assert!(progress.mark(Outcome::Failure));
        assert!(progress.retry());
        assert_eq!(progress.current(), Some(RECONNECT));
        assert_eq!(progress.status(RECONNECT - 1), Outcome::Success);

        while progress.kind() != Some(StepKind::Install) {
            assert!(progress.mark(Outcome::Success));
            assert!(progress.advance());
        }
        assert!(progress.mark(Outcome::Failure));
        assert!(progress.retry());
        assert_eq!(progress.current(), Some(INVENTORY));
        assert_eq!(progress.status(APK_READ), Outcome::Success);
    }

    fn walk_live_to(step: usize) -> Progress {
        let mut progress = Progress::live();
        while progress.current() != Some(step) {
            if progress.outcome() == Outcome::Pending {
                progress.mark(Outcome::Success);
            }
            assert!(progress.advance());
        }
        progress
    }

    /// The firmware stages a live run never performs stay out of its list
    /// even when everything is already installed and the run jumps ahead.
    #[test]
    fn a_live_run_keeps_its_hidden_steps_hidden_when_everything_is_present() {
        let mut progress = walk_live_to(INVENTORY);
        assert!(progress.mark(Outcome::AlreadyPresent));
        assert!(progress.advance());
        assert_eq!(progress.current(), Some(SUMMARY));
        assert_eq!(progress.shown().len(), STEPS.len() - 4);
        assert_eq!(progress.number(SUMMARY), STEPS.len() - 4);
        assert_eq!(progress.status(RECONNECT), Outcome::Unavailable);
        assert_eq!(progress.status(TRANSFER), Outcome::Skipped);
    }

    /// The neighbours a step names are the ones listed beside it.
    #[test]
    fn the_neighbours_of_a_live_step_are_shown_steps() {
        let progress = walk_live_to(INSTALLER_PREPARE);
        assert_eq!(progress.previous(), Some(INSTALLER_CHECK));
        assert_eq!(progress.next(), Some(TRANSFER));
        let progress = walk_live_to(TRANSFER);
        assert_eq!(progress.previous(), Some(INSTALLER_PREPARE));
        assert_eq!(progress.number(TRANSFER), INSTALLER_PREPARE + 2);
        // The demo lists every step, so its neighbours are adjacent.
        let demo = Progress::default();
        assert_eq!(demo.previous(), None);
        assert_eq!(demo.next(), Some(USB_DEVICE));
    }

    #[test]
    fn live_workflow_keeps_all_steps_and_does_not_complete_unavailable_actions() {
        let mut progress = Progress::live();
        assert_eq!(STEPS.len(), 17);
        while progress.current() != Some(INVENTORY) {
            assert!(progress.mark(Outcome::Success));
            assert!(progress.advance());
        }
        while progress.current() != Some(APP_CHECK) {
            if progress.outcome() == Outcome::Pending {
                assert!(progress.mark(Outcome::Success));
            }
            assert!(progress.advance());
        }
        // The restart, reconnection, verification, and approval stages need
        // the firmware installer API, so they are never completed live.
        assert_eq!(progress.status(RECONNECT), Outcome::Unavailable);
        assert_eq!(progress.status(ADMISSION), Outcome::Unavailable);
        assert!(!progress.mark(Outcome::Skipped));
        assert!(progress.mark(Outcome::Failure));
        assert!(progress.show_summary());
        assert_eq!(progress.current(), Some(SUMMARY));
        assert!(progress.shown_completed() < progress.shown().len());
        progress.reset_files();
        assert_eq!(progress.current(), Some(APK_READ));
        assert_eq!(progress.status(INVENTORY), Outcome::Pending);
    }

    #[test]
    fn live_workflow_runs_every_install_stage_after_the_versions_differ() {
        let mut progress = Progress::live();
        // The firmware stages are not needed, but they are still ahead of the
        // run, so they do not count as completed yet.
        assert_eq!(progress.shown_completed(), 0);
        progress.sync_vin(true);
        while progress.current() != Some(INVENTORY) {
            assert!(progress.mark(Outcome::Success));
            assert!(progress.advance());
        }
        assert!(progress.mark(Outcome::Success));
        assert!(progress.advance());

        // The property still reads true, so the unlock stage runs and the
        // restart, reconnection, verification, and approval stages are
        // stepped over.
        let mut ran = Vec::new();
        while progress.current() != Some(APP_CHECK) {
            let step = progress.current().unwrap();
            assert_eq!(
                progress.outcome(),
                Outcome::Pending,
                "The live workflow stopped at step {}",
                step + 1
            );
            ran.push(STEPS[step].kind);
            assert!(progress.mark(Outcome::Success));
            assert!(progress.advance());
        }
        assert_eq!(
            ran,
            [
                StepKind::InstallerCheck,
                StepKind::InstallerPrepare,
                StepKind::Transfer,
                StepKind::Install,
            ]
        );

        assert!(progress.mark(Outcome::Success));
        assert!(progress.advance());
        assert!(progress.mark(Outcome::Success));
        assert!(progress.advance());
        assert_eq!(progress.current(), None);
        // The four firmware stages were stepped over as not needed, so the
        // run finishes with every stage accounted for.
        assert_eq!(progress.shown_completed(), progress.shown().len());
        // The four firmware stages a live run never performs are not listed.
        assert_eq!(progress.shown().len(), STEPS.len() - 4);
        assert_eq!(progress.fraction(), 1.);
    }

    /// An unlocked head unit skips only the unlock stage: the property
    /// already reads false, so there is nothing to plant, and the transfer
    /// and the installation are still ahead of the run.
    #[test]
    fn an_unlocked_installer_skips_only_the_unlock_stage() {
        let mut progress = Progress::live();
        while progress.current() != Some(INSTALLER_CHECK) {
            if progress.outcome() == Outcome::Pending {
                assert!(progress.mark(Outcome::Success));
            }
            assert!(progress.advance());
        }
        assert!(progress.mark(Outcome::AlreadyPresent));
        assert!(progress.advance());
        assert_eq!(progress.current(), Some(TRANSFER));
        assert_eq!(progress.status(INSTALLER_PREPARE), Outcome::Skipped);
        assert_eq!(progress.status(TRANSFER), Outcome::Pending);
    }

    #[test]
    fn a_live_retry_keeps_the_firmware_stages_unavailable() {
        let mut progress = Progress::live();
        while progress.current() != Some(TRANSFER) {
            if progress.outcome() == Outcome::Pending {
                assert!(progress.mark(Outcome::Success));
            }
            assert!(progress.advance());
        }
        assert!(progress.mark(Outcome::Failure));
        assert!(progress.retry());
        assert_eq!(progress.current(), Some(INVENTORY));
        assert_eq!(progress.status(RECONNECT), Outcome::Unavailable);
        assert_eq!(progress.status(ADMISSION), Outcome::Unavailable);
        assert_eq!(progress.status(INSTALLER_CHECK), Outcome::Pending);
    }

    #[test]
    fn a_version_mismatch_retries_verification_without_repeating_installation() {
        let mut progress = Progress::live();
        while progress.current() != Some(APP_CHECK) {
            assert!(progress.mark(Outcome::Success));
            assert!(progress.advance());
        }
        assert!(progress.mark(Outcome::Failure));
        assert!(progress.retry());
        assert_eq!(progress.current(), Some(APP_CHECK));
        assert_eq!(progress.status(INSTALL), Outcome::Success);
    }
}
