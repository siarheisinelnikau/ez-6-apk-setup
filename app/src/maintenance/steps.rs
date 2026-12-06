//! The workflow as objects: one type per step, and the one contract they all
//! answer to.
//!
//! Every step is its own type, so the window asks the step what it is called,
//! what it does, what it says in each state, and which rows its card draws —
//! instead of matching on a kind in ten places. A step that has nothing to
//! add takes the shared wording from this module; a step with a say of its
//! own, like the preparation, overrides it.
//!
//! The registry at the bottom is the workflow: the order the steps run in, and
//! the only list the window, the log and the tests read.

use super::preparation::{Policy, Preparation};
use super::{Outcome, StepKind};
use crate::appearance::Language;

/// A sentence the window renders in the operator's language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text(&'static str, &'static str);

impl Text {
    pub const fn new(english: &'static str, russian: &'static str) -> Self {
        Self(english, russian)
    }

    pub const fn get(self, language: Language) -> &'static str {
        match language {
            Language::English => self.0,
            Language::Russian => self.1,
        }
    }
}

/// Builds a [`Text`] at the call site. Both languages are required: a step
/// with one of them would draw an empty half of the window.
pub const fn text(english: &'static str, russian: &'static str) -> Text {
    Text::new(english, russian)
}

/// Which run the window is drawing. The wording differs between them — the
/// demo says it is a simulation — and the workflow does not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Voice {
    /// The run that talks to a head unit.
    #[default]
    Live,
    /// The run that simulates one.
    Demo,
}

impl Voice {
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }

    pub const fn is_demo(self) -> bool {
        !self.is_live()
    }

    /// The wording of the run on screen.
    pub const fn pick(self, live: Text, demo: Text) -> Text {
        if self.is_live() {
            live
        } else {
            demo
        }
    }
}

/// How loudly the window says something: the colour a status is drawn in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Muted,
    Good,
    Warning,
    Bad,
    Accent,
}

/// The short status a step list row and the current-step card show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Label {
    pub text: Text,
    pub tone: Tone,
}

/// One row of a step's card: a part of the step the operator is told about.
#[derive(Clone, Copy, Debug)]
pub struct Iteration {
    pub name: Text,
    /// Whether this part runs only after the operator confirms the step.
    pub confirmed: bool,
}

impl Iteration {
    pub const fn new(name: Text, confirmed: bool) -> Self {
        Self { name, confirmed }
    }
}

/// What one row of a card answers with.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub status: Text,
    pub tone: Tone,
}

impl Row {
    pub const fn new(status: Text, tone: Tone) -> Self {
        Self { status, tone }
    }
}

/// What the window knows about one step while it draws it. One named struct
/// instead of the handful of parameters the reporting used to take.
#[derive(Clone, Copy)]
pub struct StepView {
    /// The outcome the step is in.
    pub outcome: Outcome,
    /// Whether this is the step the workflow rests on.
    pub current: bool,
    /// Which run the wording describes.
    pub voice: Voice,
    /// The head unit is answering this step right now.
    pub running: bool,
    /// The operator asked the running check to stop.
    pub cancelled: bool,
    /// The firmware blocked the installation.
    pub blocked: bool,
    /// The package check is reading the installed versions.
    pub reading_packages: bool,
    /// The installation stops after its current operation.
    pub stopping: bool,
    /// Attempt number for the read-only policy check.
    pub policy_attempt: Option<u8>,
    /// A check after this step stopped the transfer of the APKs.
    pub stopped_later: bool,
    /// The firmware refused while the policy already read `false`: the
    /// property is not what is blocking, and the install service reads it at
    /// its own start.
    pub policy_already_allows: bool,
    /// The three iterations of the preparation step.
    pub preparation: Preparation,
}

impl StepView {
    /// A view of a step that has answered nothing yet.
    pub const fn new(outcome: Outcome) -> Self {
        Self {
            outcome,
            current: false,
            voice: Voice::Live,
            running: false,
            cancelled: false,
            blocked: false,
            reading_packages: false,
            stopping: false,
            policy_attempt: None,
            stopped_later: false,
            policy_already_allows: false,
            preparation: Preparation::new(),
        }
    }

    /// The outcome of one row of the step's card.
    pub fn row_outcome(&self, index: usize) -> Outcome {
        match index {
            0 => match self.preparation.policy {
                Policy::Allowed | Policy::RestartRefused => Outcome::Success,
                Policy::Blocked | Policy::Residue | Policy::Foreign | Policy::Changed => {
                    Outcome::Failure
                }
                Policy::Unconfirmed | Policy::UserUnavailable => Outcome::Failure,
                Policy::Unread => Outcome::Pending,
            },
            _ => self.preparation.operations.get(index - 1),
        }
    }
}

/// The colour an outcome is drawn in, wherever the window draws one.
pub const fn tone_of(outcome: Outcome) -> Tone {
    match outcome {
        Outcome::Pending => Tone::Accent,
        Outcome::Success | Outcome::AlreadyPresent => Tone::Good,
        Outcome::Skipped => Tone::Muted,
        Outcome::Unavailable => Tone::Warning,
        Outcome::Failure | Outcome::Denied => Tone::Bad,
    }
}

/// The wording every step shares, so that a step only writes what it says
/// differently.
const SKIPPED: Text = text("This step was skipped.", "Этот этап пропущен.");
const UNAVAILABLE: Text = text(
    "A supported firmware installer is required.",
    "Нужен поддерживаемый интерфейс установки.",
);
/// The wording under a check that has not answered yet.
const CHECK_CANCELLED: Text = text("Check cancelled.", "Проверка отменена.");
const WAITING_FOR_ADB: Text = text("Waiting to check ADB.", "Ожидает проверки ADB.");
const READING_VERSIONS: Text = text(
    "Reading installed versions…",
    "Читаем версии пакетов на ГУ…",
);
const STOPPING: Text = text(
    "Stopping after the current operation.",
    "Останавливаемся после текущей операции.",
);
const BLOCKED_BY_FIRMWARE: Text = text(
    "The firmware blocked this package.",
    "Прошивка отклонила пакет.",
);

/// A step of the maintenance workflow.
pub trait Step {
    /// What the workflow, the log and the tests name this step.
    fn kind(&self) -> StepKind;

    /// The title on the step list row and on the card.
    fn title(&self) -> Text;

    /// What the step does. The demo says it is a simulation.
    fn purpose(&self, voice: Voice) -> Text;

    /// The notice under the step's title, for the state the step is in.
    fn notice(&self, view: &StepView) -> Text;

    /// The short status the window shows for the step.
    fn label(&self, view: &StepView) -> Label {
        self.label_for(view.outcome, view.current)
    }

    /// The rows the step's card draws. A step that is one operation has none.
    fn iterations(&self) -> &'static [Iteration] {
        &[]
    }

    /// What one row of the card answers with.
    fn row(&self, view: &StepView, index: usize) -> Row {
        let _ = index;
        Row::new(self.notice(view), tone_of(view.outcome))
    }

    /// Whether ADB has to find the head unit before this step can run.
    fn reads_the_head_unit(&self) -> bool {
        false
    }

    /// The one step that changes the head unit.
    fn is_risky(&self) -> bool {
        false
    }

    /// Whether a live run performs this step itself. The stages that need the
    /// firmware installer API answer no, and are hidden from a live run.
    fn is_performed_live(&self) -> bool {
        false
    }

    /// The wording of a step whose check has not answered: what the operator
    /// is told while ADB is polled, and when that poll was cancelled.
    fn checking(&self, view: &StepView, waiting: Text) -> Text {
        if view.cancelled {
            CHECK_CANCELLED
        } else if view.running {
            waiting
        } else {
            WAITING_FOR_ADB
        }
    }

    /// The wording every step shares, so that [`Step::notice`] only has to
    /// answer for the states it says something about.
    fn shared(&self, outcome: Outcome) -> Option<Text> {
        match outcome {
            Outcome::Skipped => Some(SKIPPED),
            Outcome::Unavailable => Some(UNAVAILABLE),
            _ => None,
        }
    }

    /// The default status wording, for a step that adds nothing to it.
    fn label_for(&self, outcome: Outcome, current: bool) -> Label {
        let (text, tone) = match outcome {
            Outcome::Pending if current => (text("Current", "Текущий"), Tone::Accent),
            Outcome::Pending => (text("Waiting", "Ожидание"), Tone::Muted),
            Outcome::Success => (text("Completed", "Готово"), Tone::Good),
            Outcome::AlreadyPresent => (text("Already present", "Уже установлено"), Tone::Good),
            Outcome::Skipped => (text("Skipped", "Пропущено"), Tone::Muted),
            Outcome::Unavailable => (text("Unavailable", "Недоступно"), Tone::Warning),
            Outcome::Failure => (text("Failed", "Сбой"), Tone::Bad),
            Outcome::Denied => (text("Blocked", "Отклонено"), Tone::Bad),
        };
        Label { text, tone }
    }
}

/// Last four VIN digits: the engineering menu code is calculated from them.
pub struct VinStep;

impl Step for VinStep {
    fn kind(&self) -> StepKind {
        StepKind::Vin
    }

    fn title(&self) -> Text {
        text("Last four VIN digits", "Последние 4 цифры VIN")
    }

    fn purpose(&self, voice: Voice) -> Text {
        voice.pick(
            text(
                "Enter the last four digits of your VIN.\nA saved four-digit value completes this step.",
                "Введите последние четыре цифры VIN.\nСохранённое значение завершает этап.",
            ),
            text(
                "Enter the last four digits of your VIN.\nA saved four-digit value completes this step.",
                "Введите последние четыре цифры VIN.\nСохранённое значение завершает этап.",
            ),
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => text(
                "Enter the four digits on the home screen.",
                "Введите четыре цифры на главном экране.",
            ),
            Outcome::Failure => text("The VIN entry is incomplete.", "В VIN не хватает цифр."),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }
}

/// USB Host → Device: the service menu switch that makes the head unit talk.
pub struct ConnectionStep;

impl Step for ConnectionStep {
    fn kind(&self) -> StepKind {
        StepKind::Connection
    }

    fn title(&self) -> Text {
        text("USB Host → Device", "USB Host → Device")
    }

    fn purpose(&self, _voice: Voice) -> Text {
        text(
            "1. Tap the clock 7–10 times on the home screen.\n2. Enter the issued PIN. Tap the left button.\n3. In the first row, switch Host to Device.",
            "1. На рабочем столе ГУ коснитесь часов 7–10 раз\n2. Введите выданный PIN и нажмите левую кнопку\n3. В первой строке смените Host на Device",
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => self.checking(
                view,
                text(
                    "Set Device mode and connect the cable.",
                    "Выберите Device и подключите кабель.",
                ),
            ),
            Outcome::Success => text(
                "The PC sees the ADB interface.",
                "Компьютер видит интерфейс ADB.",
            ),
            Outcome::Failure => text(
                "The USB connection is unavailable.",
                "USB-подключение недоступно.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }

    fn reads_the_head_unit(&self) -> bool {
        true
    }
}

/// Preparing the ADB client on the PC.
pub struct AdbClientStep;

impl Step for AdbClientStep {
    fn kind(&self) -> StepKind {
        StepKind::AdbClient
    }

    fn title(&self) -> Text {
        text("Prepare ADB on the PC", "Подготовка ADB на ПК")
    }

    fn purpose(&self, _voice: Voice) -> Text {
        text(
            "Extract bundled ADB files if needed.\nCheck that adb version runs on the PC.",
            "Готовим встроенные файлы ADB.\nПроверяем запуск командой adb version.",
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => self.checking(
                view,
                text("Preparing the ADB client.", "Готовим клиент ADB."),
            ),
            Outcome::Success => text("ADB runs on the PC.", "ADB запускается на ПК."),
            Outcome::Failure => text(
                "No working ADB client was found.",
                "Рабочий клиент ADB не найден.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }

    fn reads_the_head_unit(&self) -> bool {
        true
    }
}

/// Finding the head unit among the devices ADB reports.
pub struct DiscoveryStep;

impl Step for DiscoveryStep {
    fn kind(&self) -> StepKind {
        StepKind::Discovery
    }

    fn title(&self) -> Text {
        text("Find the head unit", "Поиск ГУ")
    }

    fn purpose(&self, _voice: Voice) -> Text {
        text(
            "Poll the connection until one unambiguous\ndevice is visible.",
            "Опрашиваем подключение, пока ADB\nне обнаружит одно устройство.",
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => self.checking(
                view,
                text(
                    "Waiting for one device.",
                    "Ждём подключения одного устройства.",
                ),
            ),
            Outcome::Success => text("One device is visible.", "В списке видно одно устройство."),
            Outcome::Failure => text(
                "Could not identify a single device.",
                "Не удалось выделить одно устройство.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }

    fn reads_the_head_unit(&self) -> bool {
        true
    }
}

/// ADB reporting the head unit with the device status.
pub struct AdbReadyStep;

impl Step for AdbReadyStep {
    fn kind(&self) -> StepKind {
        StepKind::AdbReady
    }

    fn title(&self) -> Text {
        text("ADB readiness", "Готовность ADB")
    }

    fn purpose(&self, _voice: Voice) -> Text {
        text(
            "Check on the PC that ADB lists the head unit\nwith the device status.",
            "Проверяем на ПК, что ADB видит ГУ\nсо статусом device.",
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => self.checking(
                view,
                text(
                    "Waiting for ADB to report device.",
                    "Ждём статуса device от ADB.",
                ),
            ),
            Outcome::Success => text(
                "ADB lists the head unit with device status.",
                "ADB видит ГУ со статусом device.",
            ),
            Outcome::Failure => text(
                "ADB did not report device status.",
                "Статус device не получен.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }

    fn reads_the_head_unit(&self) -> bool {
        true
    }
}

/// Reading the APK files on the PC.
pub struct ApkReadStep;

impl Step for ApkReadStep {
    fn kind(&self) -> StepKind {
        StepKind::ApkRead
    }

    fn title(&self) -> Text {
        text("Inspect APKs", "Проверка APK")
    }

    fn purpose(&self, _voice: Voice) -> Text {
        text(
            "Read each APK on the PC and extract\nits package name and version.",
            "Читаем каждый APK на ПК и извлекаем\nимя пакета и версию.",
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => text(
                "Add APK files on the home screen.",
                "Добавьте APK на главном экране.",
            ),
            Outcome::Success => text(
                "The selected APK manifests were read.",
                "Манифесты выбранных APK прочитаны.",
            ),
            Outcome::Failure => text(
                "At least one APK could not be read.",
                "Не удалось прочитать один или несколько APK.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }
}

/// Comparing the selected APKs with what the head unit has.
pub struct InventoryStep;

impl Step for InventoryStep {
    fn kind(&self) -> StepKind {
        StepKind::Inventory
    }

    fn title(&self) -> Text {
        text("Check installed apps", "Проверка установленных")
    }

    fn purpose(&self, _voice: Voice) -> Text {
        text(
            "Compare installed package names and versions.\nSkip transfer for matching apps.",
            "Сверяем имена пакетов и версии на ГУ.\nСовпадающие приложения пропускаем.",
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => {
                if view.reading_packages {
                    READING_VERSIONS
                } else {
                    text(
                        "Waiting for the installed app inventory.",
                        "Ждём список установленных приложений.",
                    )
                }
            }
            Outcome::Success => text(
                "The required packages were identified.",
                "Определено, какие пакеты ещё нужны.",
            ),
            Outcome::AlreadyPresent => text(
                "The expected apps are already present.",
                "Ожидаемые приложения уже на ГУ.",
            ),
            Outcome::Failure => text(
                "Installed versions could not be checked.",
                "Не удалось сверить установленные версии.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }
}

/// **Prepare for installation** — the one step that changes the head unit,
/// and the one step with rows of its own. See [`Preparation`] for what its
/// three iterations are and why the last two are one confirmed pass.
pub struct PreparationStep;

/// The three iterations, in the order the card draws them.
const ITERATIONS: &[Iteration] = &[
    Iteration::new(text("ADB install block", "Запрет APK через ADB"), false),
    Iteration::new(text("Android settings", "Настройки Android"), true),
    Iteration::new(text("Install policy", "Политика установки"), true),
];

/// What the two confirmed operations answer with while they wait.
const OWED: Text = text("Waiting for confirmation", "Ждёт подтверждения");
const NOT_RUN: Text = text("Not required", "Не требовалось");
const DONE: Text = text("Done", "Выполнено");
const FAILED: Text = text("Failed", "Сбой");
const RUNNING: Text = text("Running…", "Выполняется…");
const POLICY_ON: Text = text("On", "Включён");
const POLICY_OFF: Text = text("Off", "Выключен");
const POLICY_UNCONFIRMED: Text = text("Unconfirmed", "Не подтверждён");
const POLICY_UNREAD: Text = text("Not checked", "Не проверялся");
const POLICY_SIMULATED: Text = text("Simulated", "Демо");
const OPERATION_SIMULATED: Text = text("Simulated", "Симуляция");
const OPERATION_INCOMPLETE: Text = text("Incomplete", "Не завершено");

impl Step for PreparationStep {
    fn kind(&self) -> StepKind {
        StepKind::Preparation
    }

    fn title(&self) -> Text {
        text("Prepare for installation", "Подготовка к установке")
    }

    fn purpose(&self, voice: Voice) -> Text {
        voice.pick(
            text(
                "Read the firmware policy, then write the\nfirmware setting and the install policy.\nConfirm the two operations to start.",
                "Читаем политику прошивки, затем пишем\nнастройку прошивки и политику установки.\nПодтвердите две операции, чтобы начать.",
            ),
            text(
                "Simulate the stock preparation, which\nchanges the head unit system.",
                "Симулируем штатную подготовку,\nкоторая меняла систему ГУ.",
            ),
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        if view.voice.is_demo() {
            return match view.outcome {
                Outcome::Success => text(
                    "The preparation simulation is complete.",
                    "Подготовка в демо завершена.",
                ),
                Outcome::Failure => text(
                    "Preparation did not finish in the demo.",
                    "В демо подготовка не завершилась.",
                ),
                _ => text(
                    "Waiting for the preparation simulation.",
                    "Ждём окончания симуляции.",
                ),
            };
        }
        if view.blocked {
            return text(
                "Firmware blocks APK installation via ADB.",
                "Прошивка запрещает установку APK через ADB.",
            );
        }
        if view.preparation.policy == Policy::Foreign {
            return text(
                "The firmware setting holds a value this program did not write.\nIt was left untouched.",
                "Настройка прошивки содержит значение, которое эта программа\nне записывала. Она оставлена без изменений.",
            );
        }
        if view.preparation.policy == Policy::Changed {
            return text(
                "The install policy changed after the check.\nRecheck permission before continuing.",
                "Политика установки изменилась после проверки.\nПовторите проверку перед продолжением.",
            );
        }
        if view.preparation.policy == Policy::RestartRefused {
            return text(
                "The policy is off and the setting is clean, but the framework restart was refused.\nTry the restart again, or restart the head unit manually.",
                "Политика выключена и настройка снята, но framework отказался перезапускаться.\nПовторите перезапуск или перезапустите ГУ вручную.",
            );
        }
        if view.preparation.policy == Policy::Residue {
            return if view.running {
                text(
                    "Removing the setting left by an earlier pass.",
                    "Снимаем настройку, оставшуюся от прошлого прохода.",
                )
            } else {
                text(
                    "The install flag is off, but a firmware setting is still armed.\nConfirm to remove it before installing.",
                    "Флаг установки выключен, но настройка прошивки ещё взведена.\nПодтвердите, чтобы снять её перед установкой.",
                )
            };
        }
        if view.policy_attempt.is_some() && view.outcome == Outcome::Pending {
            return text(
                "Checking the install flag. Read-only.",
                "Проверяем флаг установки. Только чтение.",
            );
        }
        match view.outcome {
            Outcome::Pending if view.cancelled => CHECK_CANCELLED,
            Outcome::Pending if view.running && view.stopping => text(
                "Stopping the preparation after this command.",
                "Останавливаем подготовку после этой команды.",
            ),
            Outcome::Pending if view.running => text(
                "One confirmed pass writes both operations.\nThe framework restarts only after a successful verdict.",
                "Одно подтверждение пишет обе операции.\nПерезапуск framework — только после успешного вердикта.",
            ),
            Outcome::Pending => text(
                "One confirmation writes both operations.",
                "Одно подтверждение пишет обе операции.",
            ),
            Outcome::Success => text(
                "The firmware allows installation over ADB.\nIf ADB drops after the restart, restore USB Device.",
                "Прошивка разрешает установку через ADB.\nЕсли после перезапуска пропадёт ADB, верните USB Device.",
            ),
            Outcome::Failure if view.preparation.policy == Policy::UserUnavailable => text(
                "Authorized ADB and Android user 0 required.",
                "Нужны авторизация ADB и пользователь Android 0.",
            ),
            Outcome::Failure if view.preparation.policy == Policy::Unconfirmed => text(
                "Could not read the install flag. Installation stopped.",
                "Не удалось прочитать флаг. Установка остановлена.",
            ),
            Outcome::Failure => text(
                "The head unit still refuses. Read the command log\nfor what it answered.",
                "ГУ продолжает отклонять. Посмотрите\nв журнале, что он ответил.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }

    fn label(&self, view: &StepView) -> Label {
        if view.voice.is_live()
            && view.outcome == Outcome::Failure
            && view.preparation.policy == Policy::Foreign
        {
            return Label {
                text: text("Foreign setting", "Чужая настройка"),
                tone: Tone::Warning,
            };
        }
        if view.voice.is_live()
            && view.outcome == Outcome::Failure
            && view.preparation.policy == Policy::RestartRefused
        {
            return Label {
                text: text("Restart required", "Нужен перезапуск"),
                tone: Tone::Warning,
            };
        }
        if view.voice.is_live()
            && view.outcome == Outcome::Failure
            && view.preparation.policy == Policy::Residue
        {
            return Label {
                text: text("Cleanup required", "Нужна очистка"),
                tone: Tone::Warning,
            };
        }
        if view.voice.is_live() && view.blocked && view.outcome == Outcome::Failure {
            return Label {
                text: text("Blocked", "Запрещено"),
                tone: Tone::Bad,
            };
        }
        if view.voice.is_live()
            && view.outcome == Outcome::Failure
            && !view.preparation.policy.owed()
        {
            // The check failed to read the policy: that is a failed check,
            // not a head unit that refused.
            return Label {
                text: text("Check failed", "Сбой проверки"),
                tone: Tone::Warning,
            };
        }
        self.label_for(view.outcome, view.current)
    }

    fn iterations(&self) -> &'static [Iteration] {
        ITERATIONS
    }

    fn row(&self, view: &StepView, index: usize) -> Row {
        if view.voice.is_demo() {
            return match self.demo_row(view, index) {
                Some(row) => row,
                None => Row::new(self.notice(view), tone_of(view.outcome)),
            };
        }
        let outcome = view.row_outcome(index);
        if index == 0 {
            let (status, tone) = match view.preparation.policy {
                Policy::Unread => (POLICY_UNREAD, Tone::Muted),
                Policy::Allowed | Policy::RestartRefused => (POLICY_OFF, Tone::Good),
                Policy::Blocked => (POLICY_ON, Tone::Bad),
                Policy::Residue => (text("Residue", "Остаток"), Tone::Warning),
                Policy::Foreign => (text("Foreign", "Чужая"), Tone::Warning),
                Policy::Changed => (text("Changed", "Изменился"), Tone::Warning),
                Policy::Unconfirmed => (POLICY_UNCONFIRMED, Tone::Warning),
                Policy::UserUnavailable => (POLICY_UNREAD, Tone::Muted),
            };
            if view.running && view.outcome == Outcome::Pending {
                return match view.policy_attempt {
                    _ if view.stopping => {
                        Row::new(text("Stopping", "Останавливаем"), Tone::Warning)
                    }
                    Some(2) => Row::new(text("Retry 2/3", "Повтор 2/3"), Tone::Warning),
                    Some(3) => Row::new(text("Retry 3/3", "Повтор 3/3"), Tone::Warning),
                    _ => Row::new(text("Checking", "Проверяем"), Tone::Accent),
                };
            }
            return Row::new(status, tone);
        }
        let (status, tone) = match outcome {
            Outcome::Success => (DONE, Tone::Good),
            Outcome::Skipped => (NOT_RUN, Tone::Muted),
            Outcome::Failure => (FAILED, Tone::Bad),
            Outcome::Unavailable => (text("Unavailable", "Недоступно"), Tone::Warning),
            _ if view.running => (RUNNING, Tone::Accent),
            _ if view.preparation.policy.owed() => (OWED, Tone::Muted),
            _ => (NOT_RUN, Tone::Muted),
        };
        Row::new(status, tone)
    }

    fn is_risky(&self) -> bool {
        true
    }

    /// The step proves the transport itself: the workflow does not poll ADB
    /// for it, and a retry repeats the step rather than the connection.
    fn is_performed_live(&self) -> bool {
        true
    }
}

impl PreparationStep {
    /// The demo has no head unit to answer, so its rows report the simulated
    /// step instead.
    fn demo_row(&self, view: &StepView, index: usize) -> Option<Row> {
        let simulated = match view.outcome {
            Outcome::Skipped => Row::new(text("Skipped", "Пропущено"), Tone::Muted),
            Outcome::Success => Row::new(OPERATION_SIMULATED, Tone::Muted),
            Outcome::Failure => Row::new(OPERATION_INCOMPLETE, Tone::Warning),
            _ => Row::new(text("Waiting", "Ожидание"), Tone::Muted),
        };
        match index {
            0 => Some(Row::new(POLICY_SIMULATED, Tone::Muted)),
            _ => Some(simulated),
        }
    }
}

/// Restoring USB Device after a restart.
pub struct ReconnectStep;

impl Step for ReconnectStep {
    fn kind(&self) -> StepKind {
        StepKind::Reconnect
    }

    fn title(&self) -> Text {
        text("Restore USB Device", "Вернуть USB Device")
    }

    fn purpose(&self, _voice: Voice) -> Text {
        text(
            "Enter the issued PIN again and select Device.\nWait for the same head unit to return in ADB.",
            "Снова введите PIN и выберите Device.\nЖдём возвращения того же ГУ в ADB.",
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => text(
                "Waiting for the same head unit in Device mode.",
                "Ждём то же ГУ в режиме Device.",
            ),
            Outcome::Success => text(
                "The same head unit is back in ADB.",
                "То же ГУ снова доступно по ADB.",
            ),
            Outcome::Failure => text(
                "The ADB connection did not return.",
                "Связь по ADB не восстановилась.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }

    fn reads_the_head_unit(&self) -> bool {
        true
    }

    /// The recovery is a live stage: the framework restart at the end of the
    /// preparation can drop USB back to Host, and the operator restores it
    /// before the installation continues.
    fn is_performed_live(&self) -> bool {
        true
    }
}

/// Verifying that the installer API answers.
pub struct InstallerApiStep;

impl Step for InstallerApiStep {
    fn kind(&self) -> StepKind {
        StepKind::InstallerVerify
    }

    fn title(&self) -> Text {
        text("Verify the installer API", "Проверка API установки")
    }

    fn purpose(&self, _voice: Voice) -> Text {
        text(
            "With ADB restored, verify that the installer\nAPI responds before checking package approval.",
            "После возврата ADB проверяем ответ API.\nТолько затем проверяем допуск APK.",
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => text(
                "Waiting for the installer API to respond.",
                "Ждём ответа API установки.",
            ),
            Outcome::Success => text(
                "The installer API is responding.",
                "API установки отвечает.",
            ),
            Outcome::Failure => text(
                "The installer API did not respond.",
                "API установки не ответил.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }
}

/// Asking the firmware whether it accepts the package.
pub struct AdmissionStep;

impl Step for AdmissionStep {
    fn kind(&self) -> StepKind {
        StepKind::Admission
    }

    fn title(&self) -> Text {
        text("Check approval", "Проверка допуска")
    }

    fn purpose(&self, _voice: Voice) -> Text {
        text(
            "Ask the supported install interface\nwhether it accepts the package.",
            "Поддерживаемый интерфейс проверяет,\nдопущен ли пакет к установке.",
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => text(
                "Waiting for an approval decision.",
                "Ждём решения о допуске пакета.",
            ),
            Outcome::Success => text("The package was accepted.", "Пакет допущен к установке."),
            Outcome::Denied => BLOCKED_BY_FIRMWARE,
            Outcome::Failure => text(
                "The approval check did not finish.",
                "Проверка допуска не завершилась.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }
}

/// Sending the approved APK files.
pub struct TransferStep;

impl Step for TransferStep {
    fn kind(&self) -> StepKind {
        StepKind::Transfer
    }

    fn title(&self) -> Text {
        text("Transfer APKs", "Передача APK")
    }

    fn purpose(&self, _voice: Voice) -> Text {
        text(
            "Send approved files through the supported\ninterface and track each file's progress.",
            "Передаём допущенные APK через штатный\nинтерфейс и следим за ходом передачи.",
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => text(
                "Waiting to transfer approved APK files.",
                "Готовим к передаче допущенные APK.",
            ),
            Outcome::Success => text("All required files arrived.", "Все нужные файлы переданы."),
            Outcome::Failure => text("The transfer was interrupted.", "Передача прервалась."),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }
}

/// Installing the APKs, and the only step that writes an application.
pub struct InstallStep;

impl Step for InstallStep {
    fn kind(&self) -> StepKind {
        StepKind::Install
    }

    fn title(&self) -> Text {
        text("Install APKs", "Установка APK")
    }

    fn purpose(&self, voice: Voice) -> Text {
        voice.pick(
            text(
                "Install or update the selected APKs.\nConfirm to start.",
                "Установка или обновление APK на ГУ.\nДля начала подтвердите действие.",
            ),
            text(
                "Wait for the supported installer and\nretain its result for each package.",
                "Ждём штатный установщик и сохраняем\nрезультат каждого пакета.",
            ),
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending if view.voice.is_live() => {
                if view.cancelled {
                    CHECK_CANCELLED
                } else if view.running && view.stopping {
                    STOPPING
                } else if view.running {
                    text(
                        "Android grants all eligible requested permissions.",
                        "Android выдаёт запрошенные разрешения, которые допускает система.",
                    )
                } else {
                    text(
                        "Install or update the selected APKs.\nConfirm to start.",
                        "Установка или обновление APK на ГУ.\nДля начала подтвердите действие.",
                    )
                }
            }
            Outcome::Pending => text(
                "Waiting for installation results.",
                "Ждём результаты установки.",
            ),
            Outcome::Success if view.voice.is_live() => text(
                "The install step finished. The selected versions are checked separately.",
                "Этап установки завершён. Выбранные версии сверяются отдельно.",
            ),
            Outcome::Success => text(
                "Installation and versions are confirmed.",
                "Установка и версии подтверждены.",
            ),
            Outcome::Failure if view.policy_already_allows => text(
                "The firmware allows installation, but the install
service reads the property at its own start.
Restart the head unit and repeat.",
                "Прошивка разрешает установку, но служба
установки читает свойство при своём старте.
Перезапустите ГУ и повторите.",
            ),
            Outcome::Failure if view.voice.is_live() => text(
                "Installation unconfirmed. Recheck installed apps before retrying.",
                "Установка не подтверждена. Перед повтором сверьте приложения.",
            ),
            Outcome::Failure => text(
                "Could not confirm all installations.",
                "Установка всех APK не подтверждена.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }

    fn label(&self, view: &StepView) -> Label {
        if view.voice.is_live() && view.outcome == Outcome::Success {
            return Label {
                text: text("Install step completed", "Этап установки завершён"),
                tone: Tone::Muted,
            };
        }
        self.label_for(view.outcome, view.current)
    }

    fn is_performed_live(&self) -> bool {
        true
    }
}

/// Reading the installed versions again after the install.
pub struct AppCheckStep;

impl Step for AppCheckStep {
    fn kind(&self) -> StepKind {
        StepKind::AppCheck
    }

    fn title(&self) -> Text {
        text("Verify installed versions", "Сверка версий на ГУ")
    }

    fn purpose(&self, _voice: Voice) -> Text {
        text(
            "Read the installed versions again to check\nwhether the expected apps are on the head unit.",
            "Повторно читаем версии на ГУ, чтобы\nпроверить, появились ли нужные приложения.",
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => {
                if view.reading_packages {
                    READING_VERSIONS
                } else {
                    text(
                        "Waiting to verify the installed apps.",
                        "Ждём проверки установленных приложений.",
                    )
                }
            }
            Outcome::Success => text(
                "The expected apps and versions match.",
                "Имена пакетов и версии совпадают.",
            ),
            Outcome::Failure => text(
                "A package or version does not match.",
                "Имя или версия пакета не совпали.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }
}

/// The report of what was installed, skipped, declined and unfinished.
pub struct SummaryStep;

impl Step for SummaryStep {
    fn kind(&self) -> StepKind {
        StepKind::Summary
    }

    fn title(&self) -> Text {
        text("Summary", "Итог")
    }

    fn purpose(&self, voice: Voice) -> Text {
        voice.pick(
            text(
                "Review matches, missing apps, other versions\nand packages that could not be verified.",
                "Посмотрите, какие версии совпали, чего нет\nна ГУ и какие пакеты не удалось сверить.",
            ),
            text(
                "Show installed, already present, declined,\nand unfinished packages separately.",
                "Показываем установленные, уже имеющиеся,\nотклонённые и незавершённые пакеты.",
            ),
        )
    }

    fn notice(&self, view: &StepView) -> Text {
        match view.outcome {
            Outcome::Pending => text(
                "Collecting results for the selected files.",
                "Собираем результаты по выбранным APK.",
            ),
            Outcome::Success => text(
                "The results are ready to review.",
                "Результаты готовы к просмотру.",
            ),
            Outcome::Failure => text(
                "Some results could not be confirmed.",
                "Часть результатов не подтверждена.",
            ),
            _ => self
                .shared(view.outcome)
                .unwrap_or_else(|| self.label_for(view.outcome, view.current).text),
        }
    }
}

/// The workflow, in the order the steps run. The only list the window, the
/// log and the tests read.
pub const STEPS: [&dyn Step; 15] = [
    &VinStep,
    &ConnectionStep,
    &AdbClientStep,
    &DiscoveryStep,
    &AdbReadyStep,
    &ApkReadStep,
    &InventoryStep,
    &PreparationStep,
    &ReconnectStep,
    &InstallerApiStep,
    &AdmissionStep,
    &TransferStep,
    &InstallStep,
    &AppCheckStep,
    &SummaryStep,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maintenance::{StepKind, PREPARATION};

    /// Every step is its own object, and the registry is the workflow: no
    /// duplicate, no gap, and the kinds the tests and the log name are the
    /// ones the registry carries.
    #[test]
    fn the_registry_is_one_object_per_step_in_order() {
        let kinds: Vec<StepKind> = STEPS.iter().map(|step| step.kind()).collect();
        assert_eq!(kinds.len(), STEPS.len());
        for (index, kind) in kinds.iter().enumerate() {
            assert!(
                !kinds[index + 1..].contains(kind),
                "two steps share a kind: {kinds:?}"
            );
        }
        assert_eq!(kinds.first(), Some(&StepKind::Vin));
        assert_eq!(kinds.last(), Some(&StepKind::Summary));
        // The check and the two operations are one step: the demo used to
        // carry them as two, and the operator had to click through both.
        assert!(kinds.contains(&StepKind::Preparation));
        assert_eq!(
            kinds
                .iter()
                .filter(|kind| **kind == StepKind::Preparation)
                .count(),
            1
        );
    }

    /// A step with one language would draw an empty half of the window, and a
    /// step whose two languages match has not been translated.
    #[test]
    fn every_wording_is_written_in_both_languages() {
        let mut empty = Vec::new();
        let mut untranslated = Vec::new();
        for step in STEPS {
            for (name, wording) in [
                ("title", step.title()),
                ("purpose", step.purpose(Voice::Live)),
                ("demo purpose", step.purpose(Voice::Demo)),
            ] {
                let english = wording.get(Language::English);
                let russian = wording.get(Language::Russian);
                if english.trim().is_empty() || russian.trim().is_empty() {
                    empty.push((step.kind(), name));
                }
                if english == russian {
                    untranslated.push((step.kind(), name));
                }
            }
            for outcome in [
                Outcome::Pending,
                Outcome::Success,
                Outcome::AlreadyPresent,
                Outcome::Skipped,
                Outcome::Unavailable,
                Outcome::Failure,
                Outcome::Denied,
            ] {
                let view = StepView::new(outcome);
                let notice = step.notice(&view);
                let label = step.label(&view);
                for (name, wording) in [("notice", notice), ("label", label.text)] {
                    if wording.get(Language::English).trim().is_empty()
                        || wording.get(Language::Russian).trim().is_empty()
                    {
                        empty.push((step.kind(), name));
                    }
                }
            }
        }
        assert!(empty.is_empty(), "empty wording: {empty:?}");
        // The two titles that are the same word in both languages are the
        // ones an operator reads as a command, not as a translation.
        let allowed = [
            (StepKind::Connection, "title"),
            (StepKind::Preparation, "label"),
        ];
        for entry in &untranslated {
            assert!(allowed.contains(entry), "untranslated wording: {entry:?}");
        }
    }

    /// Only the preparation changes the head unit, and only it has rows.
    #[test]
    fn only_the_preparation_is_risky_and_only_it_has_rows() {
        let risky: Vec<StepKind> = STEPS
            .iter()
            .filter(|step| step.is_risky())
            .map(|step| step.kind())
            .collect();
        assert_eq!(risky, vec![StepKind::Preparation]);
        for step in STEPS {
            assert_eq!(
                !step.iterations().is_empty(),
                step.kind() == StepKind::Preparation,
                "{:?}",
                step.kind()
            );
        }
        let preparation = STEPS[PREPARATION];
        assert_eq!(preparation.iterations().len(), 3);
        assert!(!preparation.iterations()[0].confirmed);
        assert!(preparation.iterations()[1].confirmed);
        assert!(preparation.iterations()[2].confirmed);
    }

    /// A row of the card says what the head unit answered, and a row that has
    /// not run says so instead of claiming a verdict.
    #[test]
    fn the_rows_report_the_policy_and_the_two_operations() {
        let preparation = PreparationStep;
        let mut state = Preparation::new();
        let view = StepView {
            outcome: Outcome::Failure,
            blocked: true,
            preparation: state,
            ..StepView::new(Outcome::Failure)
        };
        assert_eq!(preparation.row(&view, 0).status, POLICY_UNREAD);
        assert_eq!(preparation.row(&view, 1).status, NOT_RUN);

        state.record_policy(Policy::Allowed);
        let view = StepView {
            outcome: Outcome::Success,
            preparation: state,
            ..StepView::new(Outcome::Success)
        };
        assert_eq!(preparation.row(&view, 0).status, POLICY_OFF);
        assert_eq!(preparation.row(&view, 0).tone, Tone::Good);
        assert_eq!(preparation.row(&view, 1).status, NOT_RUN);
        assert_eq!(preparation.row(&view, 2).status, NOT_RUN);

        state.record_policy(Policy::Blocked);
        let view = StepView {
            outcome: Outcome::Failure,
            blocked: true,
            preparation: state,
            ..StepView::new(Outcome::Failure)
        };
        assert_eq!(preparation.row(&view, 0).status, POLICY_ON);
        assert_eq!(preparation.row(&view, 0).tone, Tone::Bad);
        assert_eq!(preparation.row(&view, 1).status, OWED);
        assert_eq!(preparation.row(&view, 2).status, OWED);

        state.record_operations(Outcome::Success, Outcome::Success);
        let view = StepView {
            outcome: Outcome::Success,
            preparation: state,
            ..StepView::new(Outcome::Success)
        };
        assert_eq!(preparation.row(&view, 1).status, DONE);
        assert_eq!(preparation.row(&view, 1).tone, Tone::Good);
        assert_eq!(preparation.row(&view, 2).status, DONE);
    }

    /// A blocked preparation is reported as blocked, and a check that could
    /// not read the policy is reported as a failed check: the operator has to
    /// be able to tell a refusal from a silence.
    #[test]
    fn a_refusal_and_a_silence_are_labelled_differently() {
        let preparation = PreparationStep;
        let mut blocked = Preparation::new();
        blocked.record_policy(Policy::Blocked);
        let view = StepView {
            outcome: Outcome::Failure,
            blocked: true,
            preparation: blocked,
            ..StepView::new(Outcome::Failure)
        };
        let label = preparation.label(&view);
        assert_eq!(label.text, text("Blocked", "Запрещено"));
        assert_eq!(label.tone, Tone::Bad);

        let mut unread = Preparation::new();
        unread.record_policy(Policy::Unconfirmed);
        let view = StepView {
            outcome: Outcome::Failure,
            preparation: unread,
            ..StepView::new(Outcome::Failure)
        };
        let label = preparation.label(&view);
        assert_eq!(label.text, text("Check failed", "Сбой проверки"));
        assert_eq!(label.tone, Tone::Warning);
    }

    /// The demo has no head unit, so its rows report the simulation and say
    /// so in both languages.
    #[test]
    fn the_demo_rows_report_the_simulation() {
        let preparation = PreparationStep;
        let state = Preparation::default();
        let view = StepView {
            outcome: Outcome::Pending,
            voice: Voice::Demo,
            preparation: state,
            ..StepView::new(Outcome::Pending)
        };
        assert_eq!(preparation.row(&view, 0).status, POLICY_SIMULATED);
        assert_eq!(
            preparation.row(&view, 1).status,
            text("Waiting", "Ожидание")
        );
    }
}
