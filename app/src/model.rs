//! What the program keeps and what it is told. The settings live in
//! `settings.json`, the head unit answers arrive as `Event`s from a worker
//! thread, and neither knows anything about the window that reads them.

use crate::appearance::{Language, Theme};
use std::path::{Path, PathBuf};
use std::{fs, io, os::windows::fs::OpenOptionsExt};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Device {
    Checking,
    Unavailable,
    ScanFailed,
    Disconnected,
    Multiple,
    Unauthorized,
    Offline,
    Ready(String),
}

pub struct DeviceScan {
    pub device: Device,
    pub transport_id: Option<u64>,
}

impl From<Device> for DeviceScan {
    fn from(device: Device) -> Self {
        Self {
            device,
            transport_id: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallStageOutcome {
    Complete,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallBlock {
    UserUnavailable,
    FirmwareDenied,
    PolicyUnknown,
    SettingArmed,
    SettingForeign,
}

impl InstallBlock {
    pub fn message(self) -> (&'static str, &'static str) {
        match self {
            Self::UserUnavailable => (
                "Installation requires an authorized ADB shell and Android user 0.",
                "Для установки нужны авторизованная оболочка ADB и пользователь Android 0.",
            ),
            Self::FirmwareDenied => (
                "The head unit firmware blocks installation over ADB.",
                "Прошивка запрещает установку через ADB.",
            ),
            Self::PolicyUnknown => (
                "Could not confirm firmware permission for ADB installation.",
                "Не удалось подтвердить разрешение прошивки на установку через ADB.",
            ),
            Self::SettingArmed => (
                "A firmware setting is still armed on the head unit. Clean it up before installing.",
                "На ГУ осталась взведённая настройка прошивки. Снимите её перед установкой.",
            ),
            Self::SettingForeign => (
                "A firmware setting holds a value this program did not write. It was left untouched.",
                "Настройка прошивки содержит значение, которое эта программа не записывала. Она оставлена без изменений.",
            ),
        }
    }
}

impl std::fmt::Display for InstallBlock {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message().0)
    }
}

impl std::error::Error for InstallBlock {}

#[derive(Debug)]
pub enum HeadUnitError {
    InstallBlocked(InstallBlock),
    Target(String),
    Operation(String),
}

impl std::fmt::Display for HeadUnitError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Target(message) | Self::Operation(message) => formatter.write_str(message),
            Self::InstallBlocked(reason) => reason.fmt(formatter),
        }
    }
}

pub enum Event {
    Log(String),
    PolicyReadRetry {
        request: u64,
        attempt: u8,
    },
    AdbClientChecked(Option<crate::adb::Adb>),
    DeviceScan(Result<DeviceScan, String>),
    DeviceSettings(Result<(), String>),
    ApkFiles(Vec<crate::apk::Apk>),
    PackageVersions {
        request: u64,
        result: Result<(u64, std::collections::BTreeMap<String, u64>), HeadUnitError>,
    },
    RemovalInventory(Result<crate::removal::Inventory, String>),
    RemovalProgress(crate::removal::Stage, usize, usize),
    RemovalDone(crate::removal::Batch),
    InstallStage {
        request: u64,
        step: usize,
        result: Result<InstallStageOutcome, HeadUnitError>,
    },
    /// The confirmed preparation answered: both of its operations, one verdict.
    Preparation {
        request: u64,
        result: Result<crate::unlock::Unlock, HeadUnitError>,
    },
    UpdateReady(Result<crate::updates::Check, String>),
    UpdateProgress(u8),
    UpdateDone(Result<crate::updates::StagedUpdate, String>),
}

#[derive(Clone, Copy)]
pub enum DeviceNotice {
    ConnectOne,
    SettingsOpened,
    SettingsFailed,
}

#[derive(Clone, Copy)]
pub enum ApkNotice {
    PickerFailed,
    Imported { added: usize, skipped: usize },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodeLength {
    Six,
    #[default]
    Eight,
    Twelve,
    Any,
}

impl CodeLength {
    pub fn exact(self) -> Option<usize> {
        match self {
            Self::Six => Some(6),
            Self::Eight => Some(8),
            Self::Twelve => Some(12),
            Self::Any => None,
        }
    }
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join("MazdaEZ6Installer")
}

pub(crate) fn try_instance_lease() -> io::Result<Option<fs::File>> {
    let profile = data_dir();
    fs::create_dir_all(&profile)?;
    try_file_lease(&profile.join("instance.lock"))
}

pub(crate) fn try_file_lease(path: &Path) -> io::Result<Option<fs::File>> {
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;

    // Keep an empty file. Its Windows handle releases ownership even if the
    // process is killed, so an abandoned lease never blocks another launch.
    match fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(path)
    {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => Ok(None),
        Err(error) => Err(error),
    }
}

// User preferences.

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub vin: String,
    /// What the engineering menu code is calculated with: empty for the EZ-6
    /// before OS 3.0, otherwise `C385`, `C385_MCA`, or `S202`.
    #[serde(default)]
    pub prefix: String,
    #[serde(default = "default_password")]
    pub password: String,
    #[serde(default = "enabled")]
    pub check_on_startup: bool,
    #[serde(default = "enabled")]
    pub show_splash_on_launch: bool,
    #[serde(default = "legacy_language")]
    pub language: Language,
    #[serde(default)]
    pub theme: Theme,
    #[serde(default)]
    pub code_length: CodeLength,
}

fn enabled() -> bool {
    true
}

pub(crate) const DEFAULT_PASSWORD: &str = "*2@#Shell";
/// The longest shell password the Preferences field accepts.
pub(crate) const PASSWORD_LIMIT: usize = 40;
/// The longest shell password a hand-edited `settings.json` may hold.
const STORED_PASSWORD_LIMIT: usize = 256;
/// The longest code prefix the Preferences field accepts.
pub(crate) const PREFIX_LIMIT: usize = 16;

pub(crate) fn valid_prefix_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

impl Settings {
    /// Holds a hand-edited `settings.json` to the limits the Preferences
    /// fields keep to. A password with a line break would be sent to the
    /// shell as two lines, and one the field cannot show cannot be fixed
    /// either. Returns what had to be changed, for the log.
    pub fn repair(&mut self) -> Vec<&'static str> {
        let mut notes = Vec::new();
        // A line break would send the shell two lines. Length alone is no
        // reason to throw a hand-set password away, only an absurd one is.
        if self.password.chars().count() > STORED_PASSWORD_LIMIT
            || self.password.chars().any(char::is_control)
        {
            self.password = default_password();
            notes.push(
                "The stored shell password had control characters or was unreasonably long; the default password is used instead.",
            );
        }
        if self.prefix.chars().count() > PREFIX_LIMIT || !self.prefix.chars().all(valid_prefix_char)
        {
            self.prefix.clear();
            notes.push("The stored code prefix was not valid and has been cleared.");
        }
        notes
    }
}

fn default_password() -> String {
    DEFAULT_PASSWORD.to_owned()
}

fn legacy_language() -> Language {
    Language::Russian
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            vin: String::new(),
            prefix: String::new(),
            password: default_password(),
            check_on_startup: true,
            show_splash_on_launch: true,
            language: Language::English,
            theme: Theme::Graphite,
            code_length: CodeLength::Eight,
        }
    }
}

pub fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn load_settings() -> anyhow::Result<Option<Settings>> {
    match fs::read(settings_path()) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub fn save_settings(settings: &Settings) -> anyhow::Result<()> {
    fs::create_dir_all(data_dir())?;
    let mut bytes = serde_json::to_vec_pretty(settings)?;
    bytes.push(b'\n');
    write_atomic(&settings_path(), &bytes)?;
    Ok(())
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_WRITE: AtomicU64 = AtomicU64::new(0);
    let temp = path.with_file_name(format!(
        ".mazda-write-{}-{}.tmp",
        std::process::id(),
        NEXT_WRITE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        // Cleaning up after a failed save must not hide the failure itself.
        let _ = fs::remove_file(&temp);
    }
    result
}

pub fn format_size(size: u64, language: Language) -> String {
    if size < 1024 {
        return format!("{size} {}", language.text("B", "Б"));
    }
    let size = size as f64;
    if size >= 1024. * 1024. * 1024. {
        format!(
            "{:.1} {}",
            size / (1024. * 1024. * 1024.),
            language.text("GB", "ГБ")
        )
    } else if size >= 1024. * 1024. {
        format!(
            "{:.1} {}",
            size / (1024. * 1024.),
            language.text("MB", "МБ")
        )
    } else {
        format!("{:.0} {}", size / 1024., language.text("KB", "КБ"))
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "a test reports a problem by panicking, and unwrap is the shortest way to say which assertion failed"
    )]
    use super::*;

    #[test]
    fn sub_kilobyte_files_display_the_byte_count() {
        assert_eq!(format_size(0, Language::English), "0 B");
        assert_eq!(format_size(1023, Language::Russian), "1023 Б");
        assert_eq!(format_size(1024, Language::English), "1 KB");
    }

    #[test]
    fn legacy_settings_use_defaults_for_missing_keys() {
        let settings: Settings = serde_json::from_str(r#"{"vin":"0050"}"#).unwrap();
        assert_eq!(settings.vin, "0050");
        assert!(settings.check_on_startup);
        assert!(settings.show_splash_on_launch);
        assert_eq!(settings.language, Language::Russian);
        assert_eq!(settings.theme, Theme::Graphite);
        assert_eq!(settings.code_length, CodeLength::Eight);
        assert_eq!(Settings::default().language, Language::English);

        let settings: Settings = serde_json::from_str(r#"{"check_on_startup":false}"#).unwrap();
        assert!(!settings.check_on_startup);
    }

    #[test]
    fn appearance_and_code_length_round_trip() {
        let settings = Settings {
            language: Language::Russian,
            theme: Theme::Amber,
            code_length: CodeLength::Twelve,
            show_splash_on_launch: false,
            ..Settings::default()
        };
        let stored = serde_json::to_vec(&settings).unwrap();
        let restored: Settings = serde_json::from_slice(&stored).unwrap();
        assert_eq!(restored.language, Language::Russian);
        assert_eq!(restored.theme, Theme::Amber);
        assert_eq!(restored.code_length.exact(), Some(12));
        assert!(!restored.show_splash_on_launch);
    }

    #[test]
    fn a_hand_edited_password_or_prefix_is_held_to_the_field_limits() {
        let mut settings: Settings =
            serde_json::from_str(r#"{"password":"one\ntwo","prefix":"C385;rm"}"#).unwrap();
        assert_eq!(settings.repair().len(), 2);
        assert_eq!(settings.password, DEFAULT_PASSWORD);
        assert_eq!(settings.prefix, "");

        let mut settings: Settings =
            serde_json::from_str(r#"{"password":"s3cret","prefix":"C385_MCA"}"#).unwrap();
        assert!(settings.repair().is_empty());
        assert_eq!(settings.password, "s3cret");
        assert_eq!(settings.prefix, "C385_MCA");

        // Longer than the field takes, but set by hand on purpose.
        let long = "p".repeat(60);
        let mut settings = Settings {
            password: long.clone(),
            ..Settings::default()
        };
        assert!(settings.repair().is_empty());
        assert_eq!(settings.password, long);
    }
}
