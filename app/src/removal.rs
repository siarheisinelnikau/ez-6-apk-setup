//! Removing applications from the head unit: listing the third-party
//! packages of one Android user, copying their APKs off the device, and
//! uninstalling them one at a time so a cancelled batch leaves what it
//! managed to do.

use crate::{adb::Adb, apk::Apk, model::Device};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const QUERY_TIMEOUT: Duration = Duration::from_secs(10);
const PULL_TIMEOUT: Duration = Duration::from_secs(180);
const UNINSTALL_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) trait PackageDevice {
    fn device(&self, log: &mut impl FnMut(String)) -> Result<Device>;
    fn checked_command(
        &self,
        args: &[&str],
        timeout: Duration,
        log: &mut impl FnMut(String),
    ) -> Result<String>;
}

impl PackageDevice for Adb {
    fn device(&self, log: &mut impl FnMut(String)) -> Result<Device> {
        Adb::device(self, log)
    }

    fn checked_command(
        &self,
        args: &[&str],
        timeout: Duration,
        log: &mut impl FnMut(String),
    ) -> Result<String> {
        Adb::checked_command(self, args, timeout, log)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    pub serial: String,
    pub user: u32,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub version: u64,
    pub base: String,
}

pub struct Inventory {
    pub target: Target,
    pub packages: Vec<Package>,
}

#[derive(Clone, Copy)]
pub enum Stage {
    BackingUp,
    Removing,
}

pub struct Batch {
    pub removed: usize,
    pub total: usize,
    pub cancelled: bool,
    pub backup: Option<PathBuf>,
    pub error: Option<String>,
    pub inventory: Option<Inventory>,
}

pub struct State {
    pub inventory: Option<Inventory>,
    pub selected: BTreeSet<usize>,
    pub backup: bool,
    pub top: usize,
    pub phase: Phase,
    pub notice: Option<Notice>,
}

pub enum Phase {
    Idle,
    Loading,
    Confirming,
    Running {
        cancel: Arc<AtomicBool>,
        stage: Stage,
        done: usize,
        total: usize,
    },
}

#[derive(Clone, Copy)]
pub enum Notice {
    LoadFailed,
    OpenFolderFailed,
    Finished {
        removed: usize,
        total: usize,
        failed: bool,
        cancelled: bool,
    },
}

impl Default for State {
    fn default() -> Self {
        Self {
            inventory: None,
            selected: BTreeSet::new(),
            backup: true,
            top: 0,
            phase: Phase::Idle,
            notice: None,
        }
    }
}

impl State {
    pub fn packages(&self) -> &[Package] {
        self.inventory.as_ref().map_or(&[], |data| &data.packages)
    }

    pub fn clear_inventory(&mut self) {
        self.inventory = None;
        self.selected.clear();
        self.top = 0;
    }
}

impl Phase {
    /// Whether the operator has asked a running batch to stop. The flag is
    /// shared with the worker thread, which is nobody else's business: what a
    /// screen can ask is whether the batch is stopping.
    pub fn cancelling(&self) -> bool {
        match self {
            Self::Running { cancel, .. } => cancel.load(Ordering::Relaxed),
            _ => false,
        }
    }
}

pub fn inventory(
    adb: &impl PackageDevice,
    serial: &str,
    log: &mut impl FnMut(String),
) -> Result<Inventory> {
    let user = current_user(adb, serial, log)?;
    let target = Target {
        serial: serial.to_owned(),
        user,
    };
    let packages = packages(adb, &target, log)?;
    Ok(Inventory { target, packages })
}

fn current_user(
    adb: &impl PackageDevice,
    serial: &str,
    log: &mut impl FnMut(String),
) -> Result<u32> {
    ensure!(
        matches!(adb.device(log)?, Device::Ready(found) if found == serial),
        "The selected head unit is no longer the only authorized device"
    );
    adb.checked_command(
        &["-s", serial, "shell", "am", "get-current-user"],
        QUERY_TIMEOUT,
        log,
    )?
    .trim()
    .parse()
    .context("Read the current Android user")
}

fn packages(
    adb: &impl PackageDevice,
    target: &Target,
    log: &mut impl FnMut(String),
) -> Result<Vec<Package>> {
    let output = adb.checked_command(
        &[
            "-s",
            &target.serial,
            "shell",
            "pm",
            "list",
            "packages",
            "-3",
            "-f",
            "--show-versioncode",
            "--user",
            &target.user.to_string(),
        ],
        QUERY_TIMEOUT,
        log,
    )?;
    parse_packages(&output)
}

fn parse_packages(output: &str) -> Result<Vec<Package>> {
    let mut packages = BTreeMap::new();
    for line in output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let fields = line
            .strip_prefix("package:")
            .context("Unexpected package list output")?;
        let (identity, version) = fields
            .rsplit_once(" versionCode:")
            .context("Missing package version")?;
        let (base, name) = identity
            .rsplit_once('=')
            .context("Missing package path or name")?;
        if !user_apk_path(base) {
            continue;
        }
        ensure!(
            crate::apk::valid_package_name(name),
            "Invalid Android package name"
        );
        let version = version.parse::<u64>().context("Invalid package version")?;
        ensure!(
            version <= i64::MAX as u64,
            "Unsupported Android package version"
        );
        let package = Package {
            name: name.to_owned(),
            version,
            base: base.to_owned(),
        };
        ensure!(
            packages
                .insert(name, package.clone())
                .is_none_or(|previous| previous == package),
            "Conflicting Android package records"
        );
    }
    Ok(packages.into_values().collect())
}

fn user_apk_path(path: &str) -> bool {
    let adopted = path
        .strip_prefix("/mnt/expand/")
        .and_then(|tail| tail.split_once('/'))
        .is_some_and(|(volume, tail)| !volume.is_empty() && tail.starts_with("app/"));
    (path.starts_with("/data/app/") || adopted)
        && path.ends_with(".apk")
        && path
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"/-_.=+~".contains(&ch))
        && path[1..]
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
}

fn apk_paths<'a>(output: &'a str, base: &str) -> Result<Vec<&'a str>> {
    let mut paths = Vec::new();
    let mut unique = BTreeSet::new();
    let directory = base.rsplit_once('/').map(|(parent, _)| parent);
    for line in output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let path = line
            .strip_prefix("package:")
            .context("Unexpected APK path output")?;
        ensure!(
            paths.len() < 256
                && user_apk_path(path)
                && path.rsplit_once('/').map(|(parent, _)| parent) == directory,
            "Unsupported APK path"
        );
        ensure!(unique.insert(path), "Duplicate APK path");
        paths.push(path);
    }
    ensure!(paths.first() == Some(&base), "The package path changed");
    Ok(paths)
}

fn backup_package(
    adb: &impl PackageDevice,
    target: &Target,
    package: &Package,
    folder: &Path,
    cancelled: &AtomicBool,
    log: &mut impl FnMut(String),
) -> Result<()> {
    let response = adb.checked_command(
        &[
            "-s",
            &target.serial,
            "shell",
            "pm",
            "path",
            "--user",
            &target.user.to_string(),
            &package.name,
        ],
        QUERY_TIMEOUT,
        log,
    )?;
    let paths = apk_paths(&response, &package.base)?;
    let folder = folder.join(format!("apk-{}-{}", package.name, package.version));
    fs::create_dir(&folder).context("Create the package backup folder")?;
    for (index, remote) in paths.iter().enumerate() {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let name = if index == 0 {
            "base.apk".to_owned()
        } else {
            format!(
                "split-{index}-{}",
                remote.rsplit('/').next().unwrap_or("split.apk")
            )
        };
        let path = folder.join(name);
        let local = path.to_str().context("Backup path is not Unicode")?;
        adb.checked_command(
            &["-s", &target.serial, "pull", remote, local],
            PULL_TIMEOUT,
            log,
        )
        .with_context(|| format!("Copy {remote}"))?;
        if cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let response = adb
            .checked_command(
                &["-s", &target.serial, "shell", "sha256sum", remote],
                PULL_TIMEOUT,
                log,
            )
            .with_context(|| format!("Read the source checksum for {remote}"))?;
        let mut fields = response.split_ascii_whitespace();
        let expected = fields.next().context("Missing source checksum")?;
        ensure!(
            expected.len() == 64
                && expected.bytes().all(|byte| byte.is_ascii_hexdigit())
                && fields.next() == Some(*remote)
                && fields.next().is_none(),
            "Invalid source checksum output"
        );
        let mut copied = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .context("Open the copied APK")?;
        let mut digest = Sha256::new();
        io::copy(&mut copied, &mut digest).context("Read the copied APK")?;
        ensure!(
            expected.eq_ignore_ascii_case(&format!("{:x}", digest.finalize())),
            "Copied APK checksum does not match the device"
        );
        copied.sync_all().context("Flush copied APK to disk")?;
        drop(copied);
        let apk = Apk::from_path(path);
        let metadata = apk
            .metadata
            .map_err(anyhow::Error::msg)
            .context("Verify copied APK")?;
        ensure!(
            metadata.package == package.name
                && match metadata.version_code {
                    Some(version) => version == package.version,
                    None => index > 0,
                },
            "Copied APK identity differs from the selected package"
        );
    }
    Ok(())
}

pub fn backups_directory() -> PathBuf {
    crate::model::data_dir().join("Backups")
}

pub fn run_batch(
    adb: &impl PackageDevice,
    target: &Target,
    selected: &[Package],
    backups: Option<&Path>,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(Stage, usize, usize),
    mut log: impl FnMut(String),
) -> Batch {
    let total = selected.len();
    let mut batch = Batch {
        removed: 0,
        total,
        cancelled: false,
        backup: None,
        error: None,
        inventory: None,
    };
    let mut incomplete_backup = None;
    let result = (|| -> Result<()> {
        let initial = inventory(adb, &target.serial, &mut log)?;
        ensure!(
            &initial.target == target
                && selected.iter().all(|item| initial.packages.contains(item)),
            "The user or selected packages changed. Refresh the list and select again."
        );
        if let Some(root) = backups {
            ensure!(
                root.is_absolute(),
                "The application data directory is unavailable"
            );
            fs::create_dir_all(root).context("Create the backups directory")?;
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
            let name = format!("{stamp}-{}-user-{}", std::process::id(), target.user);
            let pending = root.join(format!("{name}.partial"));
            fs::create_dir(&pending).context("Create the backup batch directory")?;
            incomplete_backup = Some(pending.clone());
            for (index, package) in selected.iter().enumerate() {
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(());
                }
                progress(Stage::BackingUp, index, total);
                backup_package(adb, target, package, &pending, cancelled, &mut log)
                    .with_context(|| format!("Back up {}", package.name))?;
            }
            if cancelled.load(Ordering::Relaxed) {
                return Ok(());
            }
            let completed = root.join(name);
            fs::rename(&pending, &completed).context("Finalize the APK backup")?;
            incomplete_backup = None;
            log(format!("< APK backups verified: {}", completed.display()));
            batch.backup = Some(completed);
        }

        for package in selected {
            if cancelled.load(Ordering::Relaxed) {
                return Ok(());
            }
            progress(Stage::Removing, batch.removed, total);
            let fresh = inventory(adb, &target.serial, &mut log)?;
            ensure!(
                &fresh.target == target && fresh.packages.contains(package),
                "Selected package changed: {}",
                package.name
            );
            if cancelled.load(Ordering::Relaxed) {
                return Ok(());
            }
            let output = adb.checked_command(
                &[
                    "-s",
                    &target.serial,
                    "shell",
                    "pm",
                    "uninstall",
                    "--user",
                    &target.user.to_string(),
                    "--versionCode",
                    &package.version.to_string(),
                    &package.name,
                ],
                UNINSTALL_TIMEOUT,
                &mut log,
            )?;
            ensure!(
                output.trim() == "Success",
                "Android did not confirm removal of {}",
                package.name
            );
            let check = adb.checked_command(
                &[
                    "-s",
                    &target.serial,
                    "shell",
                    "pm",
                    "list",
                    "packages",
                    "--user",
                    &target.user.to_string(),
                    &package.name,
                ],
                QUERY_TIMEOUT,
                &mut log,
            )?;
            let expected = format!("package:{}", package.name);
            ensure!(
                check.lines().all(|line| {
                    let line = line.trim();
                    line.is_empty() || (line.starts_with("package:") && line != expected)
                }),
                "Could not verify removal of {}",
                package.name
            );
            batch.removed += 1;
        }
        Ok(())
    })();
    if let Err(error) = result {
        log(format!("< Removal stopped: {error:#}"));
        batch.error = Some(format!("{error:#}"));
    }
    if let Some(pending) = incomplete_backup {
        if let Err(error) = fs::remove_dir_all(&pending) {
            if error.kind() != io::ErrorKind::NotFound {
                let message = format!("Could not clean up incomplete APK backup: {error}");
                log(format!("< {message} ({})", pending.display()));
                match &mut batch.error {
                    Some(previous) => previous.push_str(&format!("\n{message}")),
                    None => batch.error = Some(message),
                }
            }
        }
    }
    batch.cancelled = cancelled.load(Ordering::Relaxed) && batch.removed < total;
    match inventory(adb, &target.serial, &mut log) {
        Ok(current) if &current.target == target => batch.inventory = Some(current),
        Ok(_) => log("< Android user changed; refresh the list".to_owned()),
        Err(error) => log(format!("< Could not refresh applications: {error:#}")),
    }
    batch
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "a test reports a problem by panicking, and unwrap is the shortest way to say which assertion failed"
    )]
    use super::*;
    use std::cell::{Cell, RefCell};

    struct TestDevice {
        removed: Cell<bool>,
        pulls: Cell<usize>,
        deny_backup: bool,
        wrong_checksum: bool,
        /// What `adb devices` reports; the batch must only touch "fixture".
        attached: RefCell<Device>,
        /// The installed versionCode of the sample package.
        version: Cell<u64>,
        /// What `pm uninstall` answers.
        uninstall_answer: &'static str,
        /// What `pm list packages <name>` answers after the uninstall.
        listed_after_removal: &'static str,
        uninstalls: Cell<usize>,
        /// Whether the batch is expected to have copied both APK files before
        /// it uninstalls anything.
        backup_expected: bool,
    }

    impl Default for TestDevice {
        fn default() -> Self {
            Self {
                removed: Cell::new(false),
                pulls: Cell::new(0),
                deny_backup: false,
                wrong_checksum: false,
                attached: RefCell::new(Device::Ready("fixture".to_owned())),
                version: Cell::new(123),
                uninstall_answer: "Success",
                listed_after_removal: "",
                uninstalls: Cell::new(0),
                backup_expected: true,
            }
        }
    }

    impl PackageDevice for TestDevice {
        fn device(&self, _: &mut impl FnMut(String)) -> Result<Device> {
            Ok(self.attached.borrow().clone())
        }

        fn checked_command(
            &self,
            args: &[&str],
            _: Duration,
            log: &mut impl FnMut(String),
        ) -> Result<String> {
            match args {
                ["-s", "fixture", "shell", "am", "get-current-user"] => Ok("10".to_owned()),
                ["-s", "fixture", "shell", "pm", "list", "packages", "-3", "-f", "--show-versioncode", "--user", "10"] => {
                    if self.removed.get() {
                        Ok(String::new())
                    } else {
                        Ok(format!(
                            "package:/data/app/example/base.apk=com.example.sample versionCode:{}",
                            self.version.get()
                        ))
                    }
                }
                ["-s", "fixture", "shell", "pm", "path", "--user", "10", "com.example.sample"] => {
                    Ok("package:/data/app/example/base.apk\npackage:/data/app/example/split_config.en.apk".to_owned())
                }
                ["-s", "fixture", "pull", _, path] => {
                    self.pulls.set(self.pulls.get() + 1);
                    ensure!(!self.deny_backup, "Backup denied");
                    fs::write(path, crate::apk::tests::sample_apk())?;
                    log("Fixture APK copied".to_owned());
                    Ok(String::new())
                }
                ["-s", "fixture", "shell", "sha256sum", remote] => {
                    let hash = if self.wrong_checksum {
                        [0; 32].into()
                    } else {
                        Sha256::digest(crate::apk::tests::sample_apk())
                    };
                    Ok(format!("{hash:x}  {remote}\n"))
                }
                ["-s", "fixture", "shell", "pm", "uninstall", "--user", "10", "--versionCode", "123", "com.example.sample"] =>
                {
                    if !self.deny_backup && self.backup_expected {
                        assert_eq!(self.pulls.get(), 2, "Both APK files must be copied first");
                    }
                    self.uninstalls.set(self.uninstalls.get() + 1);
                    self.removed.set(self.uninstall_answer == "Success");
                    Ok(self.uninstall_answer.to_owned())
                }
                ["-s", "fixture", "shell", "pm", "list", "packages", "--user", "10", "com.example.sample"] => {
                    Ok(self.listed_after_removal.to_owned())
                }
                _ => panic!("Unexpected command {args:?}"),
            }
        }
    }

    fn test_backup_root(case: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("ez6-removal-{case}-{}-{stamp}", std::process::id()))
    }

    #[test]
    fn failed_backup_blocks_uninstall_until_the_user_explicitly_omits_backup() {
        let device = TestDevice {
            deny_backup: true,
            wrong_checksum: false,
            ..TestDevice::default()
        };
        let data = inventory(&device, "fixture", &mut |_| {}).unwrap();
        let root = test_backup_root("failure");
        let cancel = AtomicBool::new(false);
        let failed = run_batch(
            &device,
            &data.target,
            &data.packages,
            Some(&root),
            &cancel,
            |_, _, _| {},
            |_| {},
        );
        assert_eq!(device.pulls.get(), 1);
        assert!(!device.removed.get());
        assert_eq!(failed.removed, 0);
        assert!(failed.error.unwrap().contains("Backup denied"));
        assert!(fs::read_dir(&root).unwrap().next().is_none());
        fs::remove_dir(root).unwrap();

        let removed = run_batch(
            &device,
            &data.target,
            &data.packages,
            None,
            &cancel,
            |_, _, _| {},
            |_| {},
        );
        assert_eq!(removed.removed, 1);
        assert!(removed.error.is_none());
        assert!(removed.inventory.unwrap().packages.is_empty());
    }

    #[test]
    fn backup_keeps_base_and_split_apks_before_verified_removal() {
        let device = TestDevice {
            deny_backup: false,
            wrong_checksum: false,
            ..TestDevice::default()
        };
        let data = inventory(&device, "fixture", &mut |_| {}).unwrap();
        let root = test_backup_root("success");
        let batch = run_batch(
            &device,
            &data.target,
            &data.packages,
            Some(&root),
            &AtomicBool::new(false),
            |_, _, _| {},
            |_| {},
        );
        assert!(batch.error.is_none(), "{:?}", batch.error);
        assert_eq!(batch.removed, 1);
        let completed = batch.backup.unwrap();
        assert_ne!(completed.extension(), Some(std::ffi::OsStr::new("partial")));
        let folder = completed.join("apk-com.example.sample-123");
        for name in ["base.apk", "split-1-split_config.en.apk"] {
            let path = folder.join(name);
            assert_eq!(fs::read(&path).unwrap(), crate::apk::tests::sample_apk());
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(folder).unwrap();
        fs::remove_dir(completed).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn a_valid_apk_with_the_wrong_checksum_blocks_removal_and_cleans_the_batch() {
        let device = TestDevice {
            deny_backup: false,
            wrong_checksum: true,
            ..TestDevice::default()
        };
        let data = inventory(&device, "fixture", &mut |_| {}).unwrap();
        let root = test_backup_root("wrong-checksum");
        let batch = run_batch(
            &device,
            &data.target,
            &data.packages,
            Some(&root),
            &AtomicBool::new(false),
            |_, _, _| {},
            |_| {},
        );
        assert!(batch.error.unwrap().contains("checksum does not match"));
        assert!(!device.removed.get());
        assert!(fs::read_dir(&root).unwrap().next().is_none());
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn cancelling_after_a_copy_cleans_the_batch_without_removing_the_app() {
        let device = TestDevice {
            deny_backup: false,
            wrong_checksum: false,
            ..TestDevice::default()
        };
        let data = inventory(&device, "fixture", &mut |_| {}).unwrap();
        let root = test_backup_root("cancelled");
        let cancel = AtomicBool::new(false);
        let batch = run_batch(
            &device,
            &data.target,
            &data.packages,
            Some(&root),
            &cancel,
            |_, _, _| {},
            |_| {
                if device.pulls.get() > 0 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
        );
        assert!(batch.cancelled);
        assert!(batch.error.is_none());
        assert!(!device.removed.get());
        assert!(fs::read_dir(&root).unwrap().next().is_none());
        fs::remove_dir(root).unwrap();
    }

    /// A batch without backups, run against `device` for the list read
    /// before anything about it changed.
    fn remove_without_backup(device: &TestDevice, before: impl FnOnce(&TestDevice)) -> Batch {
        let data = inventory(device, "fixture", &mut |_| {}).unwrap();
        before(device);
        run_batch(
            device,
            &data.target,
            &data.packages,
            None,
            &AtomicBool::new(false),
            |_, _, _| {},
            |_| {},
        )
    }

    /// The list was read from one head unit; whatever is plugged in when the
    /// batch starts has to be that one, alone, or nothing is removed.
    #[test]
    fn another_device_than_the_one_listed_removes_nothing() {
        for attached in [
            Device::Ready("other".to_owned()),
            Device::Multiple,
            Device::Offline,
            Device::Unsupported,
            Device::Disconnected,
        ] {
            let device = TestDevice {
                backup_expected: false,
                ..TestDevice::default()
            };
            let batch = remove_without_backup(&device, |device| {
                *device.attached.borrow_mut() = attached.clone();
            });
            assert_eq!(device.uninstalls.get(), 0, "{attached:?}");
            assert_eq!(batch.removed, 0);
            assert!(
                batch
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("no longer the only authorized device")),
                "{attached:?}: {:?}",
                batch.error
            );
        }
    }

    /// The backup was taken from the head unit that was listed; if another one
    /// is plugged in before the removal, the removal does not happen.
    #[test]
    fn a_device_swapped_after_the_backup_removes_nothing() {
        let device = TestDevice::default();
        let data = inventory(&device, "fixture", &mut |_| {}).unwrap();
        let root = test_backup_root("swapped");
        let batch = run_batch(
            &device,
            &data.target,
            &data.packages,
            Some(&root),
            &AtomicBool::new(false),
            |_, _, _| {},
            |line| {
                if line.starts_with("< APK backups verified") {
                    *device.attached.borrow_mut() = Device::Ready("other".to_owned());
                }
            },
        );
        assert_eq!(device.uninstalls.get(), 0);
        assert_eq!(batch.removed, 0);
        assert!(batch.error.is_some());
        let completed = batch.backup.unwrap();
        fs::remove_dir_all(completed).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn a_package_updated_since_it_was_listed_is_not_removed() {
        let device = TestDevice {
            backup_expected: false,
            ..TestDevice::default()
        };
        let batch = remove_without_backup(&device, |device| device.version.set(124));
        assert_eq!(device.uninstalls.get(), 0);
        assert!(
            batch
                .error
                .as_deref()
                .is_some_and(|error| error.contains("selected packages changed")),
            "{:?}",
            batch.error
        );
    }

    #[test]
    fn a_removal_counts_only_once_android_confirms_it() {
        let refused = TestDevice {
            backup_expected: false,
            uninstall_answer: "Failure [DELETE_FAILED_INTERNAL_ERROR]",
            ..TestDevice::default()
        };
        let batch = remove_without_backup(&refused, |_| {});
        assert_eq!(batch.removed, 0);
        assert!(batch
            .error
            .as_deref()
            .is_some_and(|error| error.contains("did not confirm removal")));

        let still_listed = TestDevice {
            backup_expected: false,
            listed_after_removal: "package:com.example.sample",
            ..TestDevice::default()
        };
        let batch = remove_without_backup(&still_listed, |_| {});
        assert_eq!(batch.removed, 0);
        assert!(batch
            .error
            .as_deref()
            .is_some_and(|error| error.contains("Could not verify removal")));

        // A package whose name only starts with the removed one is another
        // application, not a sign that the removal failed.
        let neighbour = TestDevice {
            backup_expected: false,
            listed_after_removal: "package:com.example.sample.plugin",
            ..TestDevice::default()
        };
        let batch = remove_without_backup(&neighbour, |_| {});
        assert_eq!(batch.removed, 1, "{:?}", batch.error);
        assert!(batch.error.is_none());
    }

    #[test]
    fn inventory_filters_system_paths_and_rejects_shell_syntax() {
        let result = parse_packages(
            "package:/system/app/Dialer/Dialer.apk=com.android.dialer versionCode:1\n\
             package:/data/app/~~abc==/example.app-def==/base.apk=example.app versionCode:7",
        )
        .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].name, "example.app");
        assert_eq!(result[0].version, 7);
        assert!(parse_packages("package:/data/app/base.apk=bad;cmd versionCode:1").is_err());
        assert!(parse_packages("Error: permission denied").is_err());
        assert!(parse_packages("").unwrap().is_empty());
    }

    #[test]
    fn backup_paths_require_the_selected_base_and_unique_safe_splits() {
        let base = "/data/app/name-123/base.apk";
        let split = "/data/app/name-123/split_config.en.apk";
        assert_eq!(
            apk_paths(&format!("package:{base}\npackage:{split}"), base).unwrap(),
            [base, split]
        );
        assert!(apk_paths(&format!("package:{split}"), base).is_err());
        assert!(apk_paths(&format!("package:{base}\npackage:{base}"), base).is_err());
        assert!(apk_paths(
            &format!("package:{base}\npackage:/data/app/../wrong.apk"),
            base
        )
        .is_err());
    }
}
