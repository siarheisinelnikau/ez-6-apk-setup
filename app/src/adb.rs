//! The `adb` client: unpacking the bundled binary and every command the
//! head unit answers. Each command is bounded by a timeout and a size limit,
//! because a head unit that has gone quiet has to be reported rather than
//! waited on. The shell password goes only to the bundled `adb.exe` (as the
//! argument of `adb shell password` and on the stdin of shell commands) and
//! never reaches a log line.

use crate::model::{
    data_dir, write_atomic, Device, DeviceScan, InstallBlock, InstallStageOutcome, DEFAULT_PASSWORD,
};
use crate::unlock::{self, Unlock};
use anyhow::{ensure, Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub mod emulator;
mod profiles;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const OUTPUT_LIMIT: u64 = 1024 * 1024;
/// The GitHub token the updater may be given has no business in `adb.exe`,
/// let alone in the adb server daemon that outlives this process.
const RELEASE_TOKEN_VARIABLE: &str = "MAZDA_EZ6_RELEASE_TOKEN";
const BUNDLED_ADB_VERSION: &str = env!("BUNDLED_ADB_VERSION");

/// USB product/model pairs the installer treats as a supported EZ-6 head
/// unit. The check stays an explicit allowlist: a device that reports anything
/// else is reported and left alone, not guessed at.
const SUPPORTED_IDENTITIES: &[(&str, &str)] =
    &[("j90a", "MZ680"), ("huron", "SA8155_Digital_Cockpit")];

/// Shell commands time out faster than the connection checks: a lost head
/// unit should be reported instead of blocking the stage.
const SHELL_TIMEOUT: Duration = Duration::from_secs(15);
const POLICY_ATTEMPTS: u8 = 3;
const POLICY_READ_TIMEOUT: Duration = Duration::from_secs(4);
const POLICY_RETRY_DELAY: Duration = Duration::from_millis(350);
/// What an installation is given before its size is counted: the head unit
/// copies the APK into the session, optimizes it, and publishes the package.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(180);
/// The slowest the head unit is expected to copy and optimize an APK, in
/// bytes per second: two seconds per MiB on top of `INSTALL_TIMEOUT`.
const INSTALL_RATE: u64 = 512 * 1024;
/// The wait between planting the payload and asking the shell it raises:
/// zygote reads the setting when it starts a process, and that takes a moment.
const ZYGOTE_RAISES: Duration = Duration::from_secs(2);
/// The wait between two attempts to remove a setting that refused to go.
const CLEAN_SETTLE: Duration = Duration::from_secs(1);

const INSTALL_POLICY: &str = unlock::PROPERTY;

fn sized_timeout(base: Duration, size: u64, bytes_per_second: u64) -> Duration {
    base + Duration::from_secs(size.div_ceil(bytes_per_second))
}

/// Read the one `product:` and one `model:` field ADB reported for the device
/// and check them against the explicit allowlist. A missing or duplicated
/// field is refused rather than guessed at.
fn supported_identity<'a>(fields: &[&'a str]) -> Result<(&'a str, &'a str)> {
    let mut products = fields
        .iter()
        .filter_map(|field| field.strip_prefix("product:"));
    let product = products
        .next()
        .context("ADB did not report the product of this USB device")?;
    ensure!(
        products.next().is_none(),
        "ADB reported more than one product for this USB device; refusing to guess"
    );
    let mut models = fields
        .iter()
        .filter_map(|field| field.strip_prefix("model:"));
    let model = models
        .next()
        .context("ADB did not report the model of this USB device")?;
    ensure!(
        models.next().is_none(),
        "ADB reported more than one model for this USB device; refusing to guess"
    );
    ensure!(
        SUPPORTED_IDENTITIES.contains(&(product, model)),
        "This head unit reports product:{product} model:{model}. Supported identities: {}. Nothing was sent.",
        supported_identity_text()
    );
    Ok((product, model))
}

fn supported_identity_text() -> String {
    SUPPORTED_IDENTITIES
        .iter()
        .map(|(product, model)| format!("{product} / {model}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A command that outlived its timeout.
#[derive(Debug)]
pub(crate) struct TimedOut {
    what: &'static str,
    timeout: Duration,
    pub(crate) output: Output,
}

impl std::fmt::Display for TimedOut {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{} timed out after {}",
            self.what,
            describe_timeout(self.timeout)
        )?;
        let partial = text(&self.output);
        if !partial.is_empty() {
            write!(formatter, " (partial output: {partial})")?;
        }
        Ok(())
    }
}

impl std::error::Error for TimedOut {}

/// The operator cancelled before the current APK's ADB process was dispatched.
#[derive(Debug)]
pub(crate) struct InstallDispatchCancelled;

impl std::fmt::Display for InstallDispatchCancelled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Install cancelled before ADB started")
    }
}

impl std::error::Error for InstallDispatchCancelled {}

const BUNDLED_FILES: &[(&str, &[u8])] = &[
    (
        "AdbWinApi.dll",
        include_bytes!("../Assets/adb/AdbWinApi.dll"),
    ),
    (
        "AdbWinUsbApi.dll",
        include_bytes!("../Assets/adb/AdbWinUsbApi.dll"),
    ),
    ("NOTICE.txt", include_bytes!("../Assets/adb/NOTICE.txt")),
    ("adb.exe", include_bytes!("../Assets/adb/adb.exe")),
];

#[derive(Clone)]
pub struct Adb {
    pub path: PathBuf,
    #[cfg(test)]
    install_timeout: Option<Duration>,
}

pub fn locate(log: &mut impl FnMut(String)) -> Option<Adb> {
    log(format!("> Prepare bundled ADB {BUNDLED_ADB_VERSION}"));
    match bundled_adb(&data_dir().join("adb").join(BUNDLED_ADB_VERSION), log) {
        Ok(adb) => Some(adb),
        Err(error) => {
            log(format!("< Bundled ADB: {error:#}"));
            None
        }
    }
}

fn bundled_adb(folder: &Path, log: &mut impl FnMut(String)) -> Result<Adb> {
    ensure!(
        folder.is_absolute(),
        "Local application data path is unavailable"
    );
    fs::create_dir_all(folder).context("Create the bundled ADB directory")?;
    for directory in folder.ancestors().take(3) {
        let metadata = fs::symlink_metadata(directory)?;
        ensure!(
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "ADB directory is redirected: {}",
            directory.display()
        );
    }
    for &(name, bytes) in BUNDLED_FILES {
        let path = folder.join(name);
        if !matches_bundle(&path, bytes)? {
            if let Err(error) = write_atomic(&path, bytes) {
                if !matches_bundle(&path, bytes)? {
                    return Err(error).with_context(|| format!("Extract {name}"));
                }
            }
            log(format!("< Prepared {name}"));
        }
    }
    let adb = Adb::new(folder.join("adb.exe"));
    let output = adb.run_logged(&["version"], log)?;
    ensure!(
        output.status.success(),
        "Bundled adb version returned an error"
    );
    Ok(adb)
}

fn matches_bundle(path: &Path, bytes: &[u8]) -> Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        metadata.is_file() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Unexpected ADB file type: {}",
        path.display()
    );
    if metadata.len() != bytes.len() as u64 {
        return Ok(false);
    }
    let mut actual = Vec::with_capacity(bytes.len());
    fs::File::open(path)?
        .take(bytes.len() as u64 + 1)
        .read_to_end(&mut actual)?;
    Ok(actual == bytes)
}

impl Adb {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            #[cfg(test)]
            install_timeout: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_install_timeout(mut self, timeout: Duration) -> Self {
        self.install_timeout = Some(timeout);
        self
    }

    fn run_logged(&self, args: &[&str], log: &mut impl FnMut(String)) -> Result<Output> {
        self.run_with_timeout(args, Duration::from_secs(4), log)
    }

    pub(crate) fn checked_command(
        &self,
        args: &[&str],
        timeout: Duration,
        log: &mut impl FnMut(String),
    ) -> Result<String> {
        let output = self.run_with_timeout(args, timeout, log)?;
        ensure!(
            output.status.success(),
            "ADB command failed: {}",
            text(&output)
        );
        String::from_utf8(output.stdout).context("ADB returned invalid UTF-8")
    }

    fn run_with_timeout(
        &self,
        args: &[&str],
        timeout: Duration,
        log: &mut impl FnMut(String),
    ) -> Result<Output> {
        self.run_with_dispatch_check(args, timeout, None, log)
    }

    fn run_with_dispatch_check(
        &self,
        args: &[&str],
        timeout: Duration,
        cancelled: Option<&AtomicBool>,
        log: &mut impl FnMut(String),
    ) -> Result<Output> {
        log(format!("> adb {}", args.join(" ")));
        let result = self.execute(args, None, timeout, "ADB command", cancelled);
        match &result {
            Ok(output) => {
                let message = text(output);
                let code = output.status.code().unwrap_or(-1);
                log(format!("< [exit {code}] {message}"));
            }
            Err(error) => log(format!("< {error:#}")),
        }
        result
    }

    /// Runs `adb.exe` once: the output goes to delete-on-close files rather
    /// than pipes, so an adb server that inherits the handles cannot keep the
    /// read waiting, and the process is killed once `timeout` has passed.
    /// `input` is written to stdin as one line; without it stdin is empty.
    fn execute(
        &self,
        args: &[&str],
        input: Option<&str>,
        timeout: Duration,
        what: &'static str,
        cancelled: Option<&AtomicBool>,
    ) -> Result<Output> {
        let input = input.filter(|input| !input.is_empty());
        let mut stdout = capture_file()?;
        let mut stderr = capture_file()?;
        let mut command = Command::new(&self.path);
        command
            .args(args)
            .env_remove(RELEASE_TOKEN_VARIABLE)
            .env_remove("ADB_SERVER_SOCKET")
            .env_remove("ANDROID_ADB_SERVER_ADDRESS")
            .env_remove("ANDROID_ADB_SERVER_PORT")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?);
        // The APK becomes the current operation at this last check, after
        // preparing local captures and immediately before spawning ADB.
        if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Err(InstallDispatchCancelled.into());
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("Start {}", self.path.display()))?;
        if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
            // A stdin that refuses the line shows up as a shell that never
            // authenticated, which is reported from the output.
            let _ = writeln!(stdin, "{input}");
        }
        let deadline = Instant::now() + timeout;
        let finished = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(30));
                }
                Ok(None) => break None,
                Err(error) => {
                    // Waiting already failed and that is what the user is
                    // told about; a kill that fails has nothing to add.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error.into());
                }
            }
        };
        let timed_out = finished.is_none();
        let status = match finished {
            Some(status) => status,
            None => {
                // The timeout is what the user is told about; a kill that
                // fails has nothing to add, and the wait still reaps it.
                let _ = child.kill();
                child.wait()?
            }
        };
        let read = |file: &mut fs::File| -> Result<Vec<u8>> {
            file.seek(SeekFrom::Start(0))?;
            let mut bytes = Vec::new();
            file.take(OUTPUT_LIMIT + 1).read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= OUTPUT_LIMIT,
                "ADB output exceeded the read limit"
            );
            Ok(bytes)
        };
        let output = Output {
            status,
            stdout: read(&mut stdout)?,
            stderr: read(&mut stderr)?,
        };
        if timed_out {
            return Err(TimedOut {
                what,
                timeout,
                output,
            }
            .into());
        }
        Ok(output)
    }

    /// Shell command with the password piped into stdin, a timeout, and full
    /// logging. The password is masked in the log, and a shell that never
    /// answered is written there as the failure it is: a `>` line never stands
    /// without its `<`, because the operator cannot tell a head unit that
    /// stayed quiet from a program that forgot to write down the answer.
    fn shell(
        &self,
        serial: &str,
        args: &[&str],
        password: &str,
        timeout: Duration,
        log: &mut impl FnMut(String),
    ) -> Result<Output> {
        self.shell_for(["-s", serial], args, password, timeout, log)
    }

    fn shell_for(
        &self,
        target: [&str; 2],
        args: &[&str],
        password: &str,
        timeout: Duration,
        log: &mut impl FnMut(String),
    ) -> Result<Output> {
        let command = if args.first() == Some(&"password") {
            "password *****".to_owned()
        } else {
            args.join(" ")
        };
        log(format!("> adb {} {} shell {command}", target[0], target[1]));
        let full: Vec<&str> = [target[0], target[1], "shell"]
            .into_iter()
            .chain(args.iter().copied())
            .collect();
        let result = self.execute(&full, Some(password), timeout, "adb shell", None);
        match &result {
            Ok(output) => log(format!(
                "< [exit {}] {}",
                output.status.code().unwrap_or(-1),
                redact_password(&text(output), password)
            )),
            Err(error) => log(format!(
                "< {}",
                redact_password(&format!("{error:#}"), password)
            )),
        }
        result
    }

    pub fn device(&self, log: &mut impl FnMut(String)) -> Result<Device> {
        Ok(self.device_scan(log)?.device)
    }

    pub fn device_scan(&self, log: &mut impl FnMut(String)) -> Result<DeviceScan> {
        let output = self.run_with_timeout(&["devices", "-l"], Duration::from_secs(10), log)?;
        ensure!(output.status.success(), "adb devices: {}", text(&output));
        let listing = String::from_utf8_lossy(&output.stdout);
        let skipped = network_serials(&listing);
        if !skipped.is_empty() {
            log(format!(
                "< Not on the cable, so not the head unit: {}",
                skipped.join(", ")
            ));
        }
        let device = select_device(&listing)?;
        let transport_id = match &device {
            Device::Ready(serial) => {
                ready_device_row(&listing, serial).and_then(listed_transport_id)
            }
            _ => None,
        };
        Ok(DeviceScan {
            device,
            transport_id,
        })
    }

    /// Validates the selected head unit before an operation touches its shell.
    pub fn require_head_unit(&self, serial: &str, log: &mut impl FnMut(String)) -> Result<()> {
        let attached = self.device(log)?;
        ensure!(
            matches!(&attached, Device::Ready(found) if found == serial),
            "The selected Mazda head unit is unavailable. ADB: {attached:?}"
        );
        Ok(())
    }

    /// Resolve the unique approved USB connection and return its current ADB transport ID.
    pub fn install_transport(&self, serial: &str, log: &mut impl FnMut(String)) -> Result<u64> {
        let output = self.run_with_timeout(&["devices", "-l"], Duration::from_secs(10), log)?;
        ensure!(
            output.status.success(),
            "ADB could not confirm the USB connection"
        );
        let listing = std::str::from_utf8(&output.stdout)?;
        ensure!(
            matches!(select_device(listing)?, Device::Ready(found) if found == serial),
            "The selected head unit is unavailable"
        );
        let line = ready_device_row(listing, serial)
            .context("ADB did not identify this USB connection")?;
        let fields: Vec<_> = line.split_whitespace().skip(2).collect();
        supported_identity(&fields)?;
        let id = listed_transport_id(line)
            .context("ADB did not identify an unambiguous USB transport")?;
        // Ask ADB to select the only USB transport, independent of how the
        // display serial is spelled in devices -l.
        let usb = self.run_with_timeout(&["-d", "get-serialno"], SHELL_TIMEOUT, log)?;
        ensure!(
            exact_stdout(&usb, serial.as_bytes()),
            "ADB did not confirm the selected Mazda as the only USB device"
        );
        self.confirm_transport_serial(serial, id, log)?;
        Ok(id)
    }

    pub fn confirm_transport_serial(
        &self,
        serial: &str,
        id: u64,
        log: &mut impl FnMut(String),
    ) -> Result<()> {
        let numbered =
            self.run_with_timeout(&["-t", &id.to_string(), "get-serialno"], SHELL_TIMEOUT, log)?;
        ensure!(
            exact_stdout(&numbered, serial.as_bytes()),
            "ADB transport no longer has the approved Mazda serial"
        );
        Ok(())
    }

    pub fn installed_versions(
        &self,
        serial: &str,
        log: &mut impl FnMut(String),
    ) -> Result<BTreeMap<String, u64>> {
        self.package_versions(serial, &[], None, log)
    }

    /// Include preloaded system packages even when hidden or uninstalled for user 0.
    pub fn system_packages(
        &self,
        serial: &str,
        log: &mut impl FnMut(String),
    ) -> Result<BTreeMap<String, u64>> {
        self.package_versions(serial, &["-s", "-u", "-a"], None, log)
    }

    pub fn installed_version(
        &self,
        serial: &str,
        package: &str,
        log: &mut impl FnMut(String),
    ) -> Result<Option<u64>> {
        let records = self.package_versions(serial, &[], Some(package), log)?;
        // Android's optional filter matches substrings, so use the exact key.
        Ok(records.get(package).copied())
    }

    /// A clean ordinary miss can still be an installed but hidden package
    /// or retained user data. Refuse an unnecessary reinstall in either case.
    pub fn require_owner_package_absent(
        &self,
        serial: &str,
        package: &str,
        log: &mut impl FnMut(String),
    ) -> Result<()> {
        let known = self.package_versions(serial, &["-u"], Some(package), log)?;
        ensure!(
            !known.contains_key(package),
            "{package} is absent from the normal inventory but known to Android user 0. No APK was sent for this package"
        );
        Ok(())
    }

    fn package_versions(
        &self,
        serial: &str,
        switches: &[&str],
        package: Option<&str>,
        log: &mut impl FnMut(String),
    ) -> Result<BTreeMap<String, u64>> {
        let mut args = vec![
            "pm",
            "list",
            "packages",
            "--show-versioncode",
            "--user",
            "0",
        ];
        if let Some(package) = package {
            ensure!(
                crate::apk::valid_package_name(package),
                "Invalid selected Android package name"
            );
        }
        args.extend_from_slice(switches);
        args.extend(package);
        let output = self.shell_for(["-s", serial], &args, "", SHELL_TIMEOUT, log)?;
        ensure!(
            output.status.success() && output.stderr.trim_ascii().is_empty(),
            "Read package inventory from the authorized ADB shell: {}",
            text(&output)
        );
        let versions = parse_installed_versions(std::str::from_utf8(&output.stdout)?)?;
        ensure!(
            package.is_some() || !versions.is_empty(),
            "ADB returned no installed package records"
        );
        Ok(versions)
    }

    pub fn install_sdk(&self, serial: &str, log: &mut impl FnMut(String)) -> Result<u32> {
        let output = self.shell_for(
            ["-s", serial],
            &["getprop", "ro.build.version.sdk"],
            "",
            SHELL_TIMEOUT,
            log,
        )?;
        let sdk = std::str::from_utf8(&output.stdout)
            .ok()
            .and_then(|value| value.trim().parse::<i32>().ok())
            .filter(|&value| value > 0)
            .context("Could not read the head unit Android SDK level")?;
        ensure!(
            exact_stdout(&output, sdk.to_string().as_bytes()),
            "Could not read an unambiguous Android SDK level"
        );
        Ok(sdk as u32)
    }

    /// The head unit's ABI preference order, most preferred first.
    pub fn device_abilist(
        &self,
        serial: &str,
        log: &mut impl FnMut(String),
    ) -> Result<Vec<String>> {
        let output = self.shell_for(
            ["-s", serial],
            &["getprop", "ro.product.cpu.abilist"],
            "",
            SHELL_TIMEOUT,
            log,
        )?;
        let mut abis: Vec<String> = text(&output)
            .split(',')
            .map(str::trim)
            .filter(|abi| !abi.is_empty())
            .map(str::to_owned)
            .collect();
        if abis.is_empty() {
            let output = self.shell_for(
                ["-s", serial],
                &["getprop", "ro.product.cpu.abi"],
                "",
                SHELL_TIMEOUT,
                log,
            )?;
            abis = text(&output)
                .split(',')
                .map(str::trim)
                .filter(|abi| !abi.is_empty())
                .map(str::to_owned)
                .collect();
        }
        ensure!(!abis.is_empty(), "Could not read the head unit ABI list");
        Ok(abis)
    }

    /// The effective display density in dpi, used to pick one density split.
    pub fn device_density(&self, serial: &str, log: &mut impl FnMut(String)) -> Result<u32> {
        let output = self.shell_for(["-s", serial], &["wm", "density"], "", SHELL_TIMEOUT, log)?;
        let message = text(&output);
        let density = message
            .lines()
            .find_map(|line| {
                let lower = line.to_ascii_lowercase();
                (lower.contains("override density"))
                    .then(|| last_number(line))
                    .flatten()
            })
            .or_else(|| {
                message.lines().find_map(|line| {
                    line.to_ascii_lowercase()
                        .contains("density")
                        .then(|| last_number(line))
                        .flatten()
                })
            })
            .or_else(|| {
                self.shell_for(
                    ["-s", serial],
                    &["getprop", "ro.sf.lcd_density"],
                    "",
                    SHELL_TIMEOUT,
                    log,
                )
                .ok()
                .and_then(|output| text(&output).trim().parse::<u32>().ok())
            })
            .filter(|density| *density > 0)
            .context("Could not read the head unit display density")?;
        Ok(density)
    }

    /// `pm path` entries for one installed package, including its splits.
    pub fn package_paths(
        &self,
        serial: &str,
        package: &str,
        log: &mut impl FnMut(String),
    ) -> Result<Vec<String>> {
        ensure!(
            crate::apk::valid_package_name(package),
            "Invalid selected Android package name"
        );
        let output = self.shell_for(
            ["-s", serial],
            &["pm", "path", package],
            "",
            SHELL_TIMEOUT,
            log,
        )?;
        ensure!(
            output.status.success() && output.stderr.trim_ascii().is_empty(),
            "Read package paths: {}",
            text(&output)
        );
        let paths: Vec<String> = text(&output)
            .lines()
            .filter_map(|line| line.trim().strip_prefix("package:"))
            .map(str::to_owned)
            .filter(|path| !path.is_empty())
            .collect();
        ensure!(!paths.is_empty(), "Android reported no paths for {package}");
        Ok(paths)
    }

    /// Reads `sys.config.app_install_disabled` on the approved transport.
    ///
    /// `Ok(None)` is an answer this program does not know how to read: a head
    /// unit that says something else is reported as such rather than taken for
    /// `true`, because a wrong guess here prepares nothing and explains
    /// nothing.
    fn install_property(
        &self,
        transport: u64,
        log: &mut impl FnMut(String),
    ) -> Result<Option<bool>> {
        let id = transport.to_string();
        let output = self.shell_for(
            ["-t", id.as_str()],
            &["getprop", unlock::PROPERTY],
            "",
            SHELL_TIMEOUT,
            log,
        )?;
        ensure!(
            output.status.success(),
            "Read {}: {}",
            unlock::PROPERTY,
            text(&output)
        );
        Ok(parse_property(&text(&output)))
    }

    /// Reads `hidden_api_blacklist_exemptions` — the setting the payload is
    /// planted in, and `null` when nothing is armed.
    pub fn setting_value(
        &self,
        transport: u64,
        log: &mut impl FnMut(String),
    ) -> Result<Option<String>> {
        let id = transport.to_string();
        let output = self.shell_for(
            ["-t", id.as_str()],
            &["settings", "get", "global", unlock::SETTING],
            "",
            SHELL_TIMEOUT,
            log,
        )?;
        ensure!(
            output.status.success(),
            "Read {}: {}",
            unlock::SETTING,
            text(&output)
        );
        let value = text(&output);
        Ok((!value.is_empty()).then(|| value.trim().to_owned()))
    }

    /// Plant the payload in the setting zygote reads. One argument of one
    /// command: the quoting belongs to the program, and the payload is one
    /// place — `unlock::payload`.
    fn plant_setting(&self, transport: u64, log: &mut impl FnMut(String)) -> Result<()> {
        let id = transport.to_string();
        let command = unlock::plant();
        let output = self.shell_for(
            ["-t", id.as_str()],
            &[command.as_str()],
            "",
            SHELL_TIMEOUT,
            log,
        )?;
        ensure!(
            output.status.success(),
            "Plant {}: {}",
            unlock::SETTING,
            text(&output)
        );
        Ok(())
    }

    /// Feed the raised shell: one `toybox nc` on the approved transport, with
    /// the commands on its stdin. A listener that is not there is refused at
    /// once and is an error, so the pass can start a process and ask again;
    /// `-w 10` bounds one that accepted and never answered, and the read-back
    /// is the verdict either way.
    fn ask_raised_shell(&self, transport: u64, log: &mut impl FnMut(String)) -> Result<String> {
        let id = transport.to_string();
        let command = unlock::connect();
        let args: Vec<&str> = command.iter().map(String::as_str).collect();
        match self.shell_for(
            ["-t", id.as_str()],
            &args,
            &unlock::session(),
            SHELL_TIMEOUT,
            log,
        ) {
            Ok(output) if output.status.success() => Ok(text(&output)),
            Ok(output) => Err(anyhow::anyhow!(
                "The raised shell did not connect: {}",
                text(&output)
            )),
            Err(error) => match error.downcast::<TimedOut>() {
                Ok(timed_out) => {
                    log("< The raised shell outlived its wait — the read-back decides".to_owned());
                    Ok(text(&timed_out.output))
                }
                Err(error) => Err(error).context("Ask the raised shell"),
            },
        }
    }

    /// Start a process so zygote reads the setting on a head unit whose idle
    /// shells did not start one on their own. The original recipe uses
    /// `monkey`; a head unit without it fails this attempt, and the retry still
    /// decides whether the listener came up.
    fn nudge_zygote(&self, transport: u64, log: &mut impl FnMut(String)) {
        let id = transport.to_string();
        let command = [
            "monkey",
            "-p",
            "com.android.settings",
            "-c",
            "android.intent.category.LAUNCHER",
            "1",
        ];
        match self.shell_for(["-t", id.as_str()], &command, "", SHELL_TIMEOUT, log) {
            Ok(output) if output.status.success() => {
                log("< A process was started so zygote reads the planted setting.".to_owned())
            }
            Ok(output) => log(format!(
                "< The process start was refused: {}",
                text(&output)
            )),
            Err(error) => log(format!("< The process start did not answer: {error:#}")),
        }
    }

    /// Remove the setting the payload was planted in, and read it back: a
    /// payload left armed is replayed by zygote at every start, so the second
    /// delete is what a first one that did not land gets. The value it returns
    /// is the read-back the verdict uses, which is why the settlement costs
    /// one delete and not a second pass over the head unit.
    fn settle_setting(
        &self,
        transport: u64,
        serial: &str,
        log: &mut impl FnMut(String),
    ) -> Result<Option<String>> {
        let mut value = self.delete_setting(transport, serial, log)?;
        if value.as_deref() != Some("null") {
            std::thread::sleep(CLEAN_SETTLE);
            value = self.delete_setting(transport, serial, log)?;
        }
        if value.as_deref() != Some("null") {
            log(format!(
                "< {} is still armed after the settlement: {}",
                unlock::SETTING,
                value.as_deref().unwrap_or("unknown")
            ));
        }
        Ok(value)
    }

    /// `settings delete global <setting>`, then the value read back. A
    /// transport that changed mid-pass must not leave the payload armed, so
    /// the approved USB is proved again and its current transport is used. The
    /// serial alone is never trusted: `-s` can reach another device.
    fn delete_setting(
        &self,
        transport: u64,
        serial: &str,
        log: &mut impl FnMut(String),
    ) -> Result<Option<String>> {
        let command = ["settings", "delete", "global", unlock::SETTING];
        let mut used = transport;
        let output = match self.shell_for(
            ["-t", transport.to_string().as_str()],
            &command,
            "",
            SHELL_TIMEOUT,
            log,
        ) {
            Ok(output) if output.status.success() => Ok(output),
            _ => {
                log(
                    "< The settlement did not answer on the approved transport; the approved USB gets it"
                        .to_owned(),
                );
                used = self.install_transport(serial, log)?;
                self.shell_for(
                    ["-t", used.to_string().as_str()],
                    &command,
                    "",
                    SHELL_TIMEOUT,
                    log,
                )
            }
        }?;
        ensure!(
            output.status.success(),
            "Remove {}: {}",
            unlock::SETTING,
            text(&output)
        );
        self.setting_value(used, log)
    }

    /// Remove the payload an earlier pass left behind. Only the payload this
    /// program plants is deleted; a value somebody else wrote is reported and
    /// left alone.
    fn clean_installer_residue(
        &self,
        transport: u64,
        serial: &str,
        log: &mut impl FnMut(String),
    ) -> Result<Unlock> {
        match self.setting_state(transport, log)? {
            unlock::SettingState::Clean => Ok(Unlock::Ready),
            unlock::SettingState::Foreign => Ok(Unlock::Foreign),
            unlock::SettingState::Ours => {
                log(format!(
                    "< {} still holds this program's payload; removing it before the installation",
                    unlock::SETTING
                ));
                let cleaned = match self.settle_setting(transport, serial, log) {
                    Ok(value) => value,
                    Err(error) => {
                        return Ok(Unlock::Blocked {
                            policy: true,
                            armed: true,
                            reason: format!("{error:#}"),
                        })
                    }
                };
                if cleaned.as_deref() == Some("null") {
                    return Ok(Unlock::Cleaned);
                }
                Ok(Unlock::Blocked {
                    policy: true,
                    armed: true,
                    reason: format!(
                        "the payload is still armed in {}: {}",
                        unlock::SETTING,
                        cleaned.as_deref().unwrap_or("unknown")
                    ),
                })
            }
        }
    }

    /// The preparation the **Prepare for installation** card confirms: plant
    /// the firmware setting, write the install policy through the shell it
    /// raises, then clean the setting up again and read both settings back.
    ///
    /// If the policy already reads `false`, nothing is planted, but a setting
    /// left armed by an earlier pass is removed and read back before the pass
    /// returns. Only this program's payload is removed: a foreign value is
    /// reported and left untouched. A `cleanup_only` confirmation never plants
    /// anything; if the flag changed after the read-only check, it returns
    /// [`Unlock::PolicyChanged`]. A `restart_only` confirmation requires the
    /// same clean policy and setting, then sends only the framework restart.
    ///
    /// The cleanup runs whatever happened above it, because a payload left
    /// armed is replayed by zygote at every start. The pass takes no outside
    /// hand: once it has started it runs to its verdict, and a stop is a
    /// request to stop after it rather than inside it.
    pub fn prepare_installer(
        &self,
        transport: u64,
        serial: &str,
        cleanup_only: bool,
        restart_only: bool,
        log: &mut impl FnMut(String),
    ) -> Result<Unlock> {
        let property = self.install_property(transport, log)?;
        if restart_only {
            if property != Some(false) {
                return Ok(Unlock::PolicyChanged);
            }
            if self.setting_state(transport, log)? != unlock::SettingState::Clean {
                match self.clean_installer_residue(transport, serial, log)? {
                    Unlock::Ready | Unlock::Cleaned => {}
                    other => return Ok(other),
                }
            }
            self.install_ready(transport, log)?;
            if !self.restart_zygote(transport, log) {
                return Ok(Unlock::RestartRefused);
            }
            return Ok(Unlock::Restarted);
        }
        if property == Some(false) {
            log(format!(
                "< {} already reads false — the preparation has nothing to plant",
                unlock::PROPERTY
            ));
            return self.clean_installer_residue(transport, serial, log);
        }
        if cleanup_only {
            // The operator confirmed a cleanup, not the pass that writes the
            // policy. If the flag changed since the read-only check, start
            // over instead of planting anything.
            return Ok(Unlock::PolicyChanged);
        }
        let result = (|| -> Result<Unlock> {
            // The block ends before the settlement, so the borrow of the log
            // ends with it and the pass answers through its own return.
            let (asked, settled) = {
                let mut pass = Pass {
                    adb: self,
                    transport,
                    serial,
                    log,
                    settled: false,
                };
                let asked = pass.plant_and_ask()?;
                let settled = pass.settle()?;
                (asked, Some(settled))
            };
            // The verdict is read on the transport the pass was approved on.
            // A head unit that came back on another one has not answered, and
            // that is a different thing from an answer that says no.
            self.confirm_transport_serial(serial, transport, log)
                .context("The approved USB connection changed during the pass")?;
            // Both values are read again by their own commands. The setting
            // the verdict uses is the one the settlement read back: reading it
            // a second time would only repeat the command.
            let property = self.install_property(transport, log)?;
            let setting = settled;
            log(format!(
                "< After the preparation: {}={:?}, {}={}",
                unlock::PROPERTY,
                property,
                unlock::SETTING,
                setting.as_deref().unwrap_or("unknown")
            ));
            let policy_off = property == Some(false);
            if policy_off {
                if setting.as_deref() != Some("null") {
                    return Ok(Unlock::Blocked {
                        policy: true,
                        armed: true,
                        reason: format!(
                            "the payload is still armed in {}: {}",
                            unlock::SETTING,
                            setting.as_deref().unwrap_or("unknown")
                        ),
                    });
                }
                // The transition to the installation is allowed only after the
                // permission is read again on the same transport.
                self.install_ready(transport, log)?;
                // The recipe ends with a framework restart, and so does the
                // pass: everything above has been read back by its own commands,
                // and what follows asks the head unit to apply it. A restart
                // that does not come back is logged and changes no verdict.
                if !self.restart_zygote(transport, log) {
                    return Ok(Unlock::RestartRefused);
                }
                return Ok(Unlock::Unlocked);
            }
            Ok(Unlock::Blocked {
                policy: policy_off,
                armed: setting.as_deref() != Some("null"),
                reason: describe_blocked(&asked, setting.as_deref()),
            })
        })();
        result
    }

    /// `setprop ctl.restart zygote` — the last command of a successful pass.
    /// It applies what the pass wrote and is sent through the raised uid 1000
    /// shell, because the ordinary ADB shell is refused `ctl.*` on some
    /// firmware. A normal-shell attempt is a fallback for units that allow it.
    /// A pass that failed never reaches this command.
    fn restart_zygote(&self, transport: u64, log: &mut impl FnMut(String)) -> bool {
        let id = transport.to_string();
        let command = unlock::connect();
        let args: Vec<&str> = command.iter().map(String::as_str).collect();
        match self.shell_for(
            ["-t", id.as_str()],
            &args,
            &unlock::restart_session(),
            SHELL_TIMEOUT,
            log,
        ) {
            Ok(output) if output.status.success() => {
                log("< The framework was asked to restart through the raised shell. The head unit takes a moment to come back."
                    .to_owned());
                return true;
            }
            Ok(output) => log(format!(
                "< The raised shell refused the framework restart: {}",
                text(&output)
            )),
            Err(error) => log(format!(
                "< The raised shell did not answer the framework restart: {error:#}"
            )),
        }
        let answer = self.shell_for(
            ["-t", id.as_str()],
            &unlock::RESTART_ZYGOTE,
            "",
            SHELL_TIMEOUT,
            log,
        );
        match answer {
            Ok(output) if output.status.success() => {
                log("< The framework was asked to restart through the normal shell. The head unit takes a moment to come back."
                    .to_owned());
                true
            }
            Ok(output) => {
                log(format!(
                    "< The framework restart was refused: {}",
                    text(&output)
                ));
                false
            }
            Err(error) => {
                log(format!("< The framework restart did not answer: {error:#}"));
                false
            }
        }
    }

    /// Read both parts of the install policy from the approved USB transport.
    pub fn install_ready(&self, transport: u64, log: &mut impl FnMut(String)) -> Result<()> {
        let transport = transport.to_string();
        let target = ["-t", transport.as_str()];
        self.require_install_user(target, log)?;
        match self.read_install_flag_retries(target, None, &mut |_| {}, log)? {
            Some(false) => Ok(()),
            Some(true) => Err(InstallBlock::FirmwareDenied.into()),
            None => Err(InstallBlock::PolicyUnknown.into()),
        }
    }

    /// The read-only preparation check: the flag, read again when the head unit
    /// does not answer it. The retry callback reports the attempt to the window,
    /// and a cancelled check stops between the reads rather than inside one.
    pub fn check_install_permission(
        &self,
        transport: u64,
        cancelled: &AtomicBool,
        mut retry: impl FnMut(u8),
        log: &mut impl FnMut(String),
    ) -> Result<InstallStageOutcome> {
        let transport = transport.to_string();
        let target = ["-t", transport.as_str()];
        if cancelled.load(Ordering::Acquire) {
            return Ok(InstallStageOutcome::Cancelled);
        }
        self.require_install_user(target, log)?;
        let answer = self.read_install_flag_retries(
            target,
            Some(cancelled),
            &mut |attempt| retry(attempt),
            log,
        )?;
        if cancelled.load(Ordering::Acquire) {
            // The stop is noticed between the reads: a read already on the wire
            // is answered, and the next one is not started.
            return Ok(InstallStageOutcome::Cancelled);
        }
        match answer {
            Some(false) => Ok(InstallStageOutcome::Complete),
            Some(true) => Err(InstallBlock::FirmwareDenied.into()),
            None => Err(InstallBlock::PolicyUnknown.into()),
        }
    }

    /// What `hidden_api_blacklist_exemptions` holds: nothing, this program's
    /// payload, or somebody else's value. The distinction matters because only
    /// our own payload may be deleted.
    pub fn setting_state(
        &self,
        transport: u64,
        log: &mut impl FnMut(String),
    ) -> Result<unlock::SettingState> {
        Ok(match self.setting_value(transport, log)? {
            Some(value) if value == "null" => unlock::SettingState::Clean,
            Some(value) if unlock::is_our_payload(&value) => unlock::SettingState::Ours,
            _ => unlock::SettingState::Foreign,
        })
    }

    /// Read the install flag, reading it again when the head unit does not
    /// answer. A command that fails, an empty answer and an answer this program
    /// cannot read are all "no answer yet", and over USB that is the expected
    /// one rather than an error: the car is asked up to
    /// `POLICY_ATTEMPTS` times, with `POLICY_RETRY_DELAY` between the reads.
    ///
    /// A denial is an answer whatever read produced it, so it ends the loop at
    /// once — the retry is about the flag not coming back, not about the answer
    /// being suspect.
    fn read_install_flag_retries(
        &self,
        target: [&str; 2],
        cancelled: Option<&AtomicBool>,
        mut retry: impl FnMut(u8),
        log: &mut impl FnMut(String),
    ) -> Result<Option<bool>> {
        for attempt in 1..=POLICY_ATTEMPTS {
            if attempt > 1 {
                retry(attempt);
                std::thread::sleep(POLICY_RETRY_DELAY);
                if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                    return Ok(None);
                }
            }
            if let Some(answer) = self.read_install_flag(target, POLICY_READ_TIMEOUT, log)? {
                return Ok(Some(answer));
            }
        }
        Ok(None)
    }

    fn require_install_user(&self, target: [&str; 2], log: &mut impl FnMut(String)) -> Result<()> {
        let user = self.shell_for(target, &["am", "get-current-user"], "", SHELL_TIMEOUT, log)?;
        ensure!(exact_stdout(&user, b"0"), InstallBlock::UserUnavailable);
        Ok(())
    }

    fn read_install_flag(
        &self,
        target: [&str; 2],
        timeout: Duration,
        log: &mut impl FnMut(String),
    ) -> Result<Option<bool>> {
        let policy = self.shell_for(target, &["getprop", INSTALL_POLICY], "", timeout, log)?;
        if exact_stdout(&policy, b"true") {
            return Ok(Some(true));
        }
        Ok(exact_stdout(&policy, unlock::PROPERTY_OFF.as_bytes()).then_some(false))
    }

    /// Stream directly through Android's installer. Keep the approved default
    /// permission grant (-g) covered by the live workflow test.
    pub fn install_apk(
        &self,
        serial: &str,
        package: &str,
        path: &Path,
        apk_size: u64,
        cancelled: &AtomicBool,
        log: &mut impl FnMut(String),
    ) -> Result<()> {
        let path = path.to_str().context("The APK path is not valid Unicode")?;
        // An ADB server can reuse a numeric transport ID after restarting.
        // Select the approved serial for the actual write so an unrelated
        // device with the reused numeric ID cannot inherit that write.
        let timeout = sized_timeout(INSTALL_TIMEOUT, apk_size, INSTALL_RATE);
        #[cfg(test)]
        let timeout = self.install_timeout.unwrap_or(timeout);
        let output = self
            .run_with_dispatch_check(
                &[
                    "-s",
                    serial,
                    "install",
                    "--streaming",
                    "-r",
                    "-g",
                    "--user",
                    "0",
                    "--pkg",
                    package,
                    path,
                ],
                timeout,
                Some(cancelled),
                log,
            )
            .map_err(|error| {
                if error.is::<InstallDispatchCancelled>() {
                    error
                } else {
                    error.context(
                        "Installation outcome is unknown. Recheck installed apps before retrying",
                    )
                }
            })?;
        let stdout = std::str::from_utf8(&output.stdout)
            .context("Unrecognized install response. Recheck installed apps before retrying")?;
        let mut success = 0;
        let known_response = stdout.lines().all(|line| match line.trim() {
            "Success" => {
                success += 1;
                true
            }
            "" | "Performing Streamed Install" => true,
            _ => false,
        });
        ensure!(
            output.status.success()
                && known_response
                && success == 1
                && String::from_utf8_lossy(&output.stderr).trim().is_empty(),
            "ADB did not confirm the installation. Recheck installed apps before retrying. {}",
            text(&output)
        );
        Ok(())
    }

    /// Install a base APK and its selected splits atomically. The original
    /// files are streamed as they are; no merge and no re-signing happens.
    pub fn install_apks(
        &self,
        serial: &str,
        package: &str,
        paths: &[&Path],
        total_size: u64,
        cancelled: &AtomicBool,
        log: &mut impl FnMut(String),
    ) -> Result<()> {
        ensure!(
            !paths.is_empty(),
            "No APK paths were selected for installation"
        );
        let mut command = vec![
            "-s",
            serial,
            "install-multiple",
            "--streaming",
            "-r",
            "-g",
            "--user",
            "0",
            "--pkg",
            package,
        ];
        let mut owned = Vec::with_capacity(paths.len());
        for path in paths {
            owned.push(
                path.to_str()
                    .context("An APK path is not valid Unicode")?
                    .to_owned(),
            );
        }
        command.extend(owned.iter().map(String::as_str));
        let timeout = sized_timeout(INSTALL_TIMEOUT, total_size, INSTALL_RATE);
        #[cfg(test)]
        let timeout = self.install_timeout.unwrap_or(timeout);
        let output = self
            .run_with_dispatch_check(&command, timeout, Some(cancelled), log)
            .map_err(|error| {
                if error.is::<InstallDispatchCancelled>() {
                    error
                } else {
                    error.context(
                        "Installation outcome is unknown. Recheck installed apps before retrying",
                    )
                }
            })?;
        let stdout = std::str::from_utf8(&output.stdout)
            .context("Unrecognized install response. Recheck installed apps before retrying")?;
        let mut success = 0;
        let known_response = stdout.lines().all(|line| match line.trim() {
            "Success" => {
                success += 1;
                true
            }
            "" | "Performing Streamed Install" => true,
            _ => false,
        });
        let message = text(&output);
        ensure!(
            output.status.success()
                && known_response
                && success == 1
                && output.stderr.trim_ascii().is_empty(),
            "{}{message}",
            install_failure_hint(&message)
        );
        Ok(())
    }

    pub fn open_settings(
        &self,
        serial: &str,
        password: &str,
        log: &mut impl FnMut(String),
    ) -> Result<()> {
        self.require_head_unit(serial, log)?;
        // After a head unit reboot the shell asks for the password before it
        // runs anything, and Settings is the first thing most operators open.
        self.authorize_shell(serial, password, log)?;
        let output = self.shell(
            serial,
            &["am", "start", "-W", "-a", "android.settings.SETTINGS"],
            password,
            SHELL_TIMEOUT,
            log,
        )?;
        let message = text(&output);
        ensure!(
            output.status.success() && message.lines().any(|line| line.trim() == "Status: ok"),
            "Android could not open Settings: {}",
            redact_password(&message, password)
        );
        Ok(())
    }

    /// Checks that the debug shell is authorized, entering the stored password
    /// after a head unit reboot. The final `id` output proves the access.
    pub fn authorize_shell(
        &self,
        serial: &str,
        password: &str,
        log: &mut impl FnMut(String),
    ) -> Result<()> {
        let output = self.shell(serial, &["id"], password, SHELL_TIMEOUT, log)?;
        let message = text(&output);
        if shell_authorized(&message) {
            return Ok(());
        }
        ensure!(
            message.contains("Please enter password"),
            "Shell is not authorized: {}",
            redact_password(&message, password)
        );
        ensure!(
            !password.is_empty(),
            "Set the head unit shell password in Settings"
        );
        log("< The shell asks for the password — sending the stored one".to_owned());
        let argument = password_argument(password);
        let output = self.shell(
            serial,
            &["password", &argument],
            password,
            SHELL_TIMEOUT,
            log,
        )?;
        let message = text(&output);
        ensure!(
            password_accepted(&message),
            "The head unit rejected the shell password: {}",
            redact_password(&message, password)
        );
        let output = self.shell(serial, &["id"], password, SHELL_TIMEOUT, log)?;
        let message = text(&output);
        ensure!(
            shell_authorized(&message),
            "Shell is still not authorized: {}",
            redact_password(&message, password)
        );
        Ok(())
    }
}

fn exact_stdout(output: &Output, value: &[u8]) -> bool {
    output.status.success()
        && output.stderr.trim_ascii().is_empty()
        && output.stdout.trim_ascii() == value
}

fn parse_installed_versions(output: &str) -> Result<BTreeMap<String, u64>> {
    let mut versions = BTreeMap::new();
    for line in output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let record = line
            .strip_prefix("package:")
            .context("Unexpected line in Android package inventory")?;
        let (name, code) = record
            .split_once(" versionCode:")
            .context("Installed package record has no version code")?;
        ensure!(
            crate::apk::valid_package_name(name),
            "Invalid installed package name"
        );
        let code = code
            .trim()
            .parse()
            .context("Invalid installed version code")?;
        let previous = versions.insert(name.to_owned(), code);
        ensure!(
            previous.is_none_or(|version| version == code),
            "Conflicting installed version codes"
        );
    }
    Ok(versions)
}

/// The shell is authorized when `id` reports the shell user.
fn shell_authorized(output: &str) -> bool {
    // A build whose adbd runs as root answers as root, which is no less
    // authorized than the shell user.
    output.contains("uid=2000(shell)") || output.contains("uid=0(root)")
}

/// The firmware answers `PASSWORD IS RIGHT` and exits with code 1 — the exit
/// code is normal, the line is the success marker.
fn password_accepted(output: &str) -> bool {
    output.contains("PASSWORD IS RIGHT")
}

fn password_argument(password: &str) -> String {
    // Keep the documented wire form for the firmware's built-in password.
    // Other values containing shell syntax need quoting on the Android side:
    // adb joins its arguments into a command before sending them.
    if password == DEFAULT_PASSWORD
        || password
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'@'))
    {
        return password.to_owned();
    }
    format!("'{}'", password.replace('\'', "'\\''"))
}

/// A password shorter than this is masked only where nothing alphanumeric
/// touches it: replacing every `1` of a one-character password would turn
/// exit codes, uids and version codes in the log into nonsense.
const SHORT_PASSWORD: usize = 4;

fn redact_password(output: &str, password: &str) -> String {
    if password.is_empty() {
        return output.to_owned();
    }
    let argument = password_argument(password);
    if password.chars().count() >= SHORT_PASSWORD {
        return output
            .replace(&argument, "*****")
            .replace(password, "*****");
    }
    mask_bounded(&mask_bounded(output, &argument), password)
}

/// Replaces each occurrence of `needle` that no letter or digit touches on
/// either side, so `password=12`, `(12)` and `sh: 12: not found` are masked
/// while the `12` inside `versionCode:123` is left alone.
fn mask_bounded(text: &str, needle: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(needle) {
        let before = rest[..at]
            .chars()
            .next_back()
            .or_else(|| masked.chars().next_back());
        let after = rest[at + needle.len()..].chars().next();
        masked.push_str(&rest[..at]);
        let touched =
            before.is_some_and(char::is_alphanumeric) || after.is_some_and(char::is_alphanumeric);
        masked.push_str(if touched { needle } else { "*****" });
        rest = &rest[at + needle.len()..];
    }
    masked.push_str(rest);
    masked
}

fn describe_timeout(timeout: Duration) -> String {
    if timeout.subsec_millis() == 0 {
        format!("{} seconds", timeout.as_secs())
    } else {
        format!("{} ms", timeout.as_millis())
    }
}

/// One confirmed pass of the preparation: the plant, the raised shell and the
/// cleanup, with the cleanup running on every way out.
///
/// The three are one operation, and the cleanup is the one that cannot be
/// skipped: a payload left armed in the setting is replayed by zygote at every
/// start of the head unit, which is how one once came up with a black screen
/// and no ADB. `Drop` is what makes that a fact of the code rather than a
/// promise in a comment — an error, an early return, or a panic all leave the
/// head unit through the same cleanup.
///
/// Nothing outside the pass steers it: there is no stop flag to read, so an
/// operator's cancel is a request to stop after the pass, and the head unit is
/// never left half-prepared.
struct Pass<'a, F>
where
    F: FnMut(String),
{
    adb: &'a Adb,
    transport: u64,
    serial: &'a str,
    log: &'a mut F,
    /// Set when the pass read the setting back as `null`, so `Drop` does not
    /// repeat a settlement that is already proven.
    settled: bool,
}

impl<F> Pass<'_, F>
where
    F: FnMut(String),
{
    /// Plant the payload, wait for zygote to raise the shell it names, and
    /// feed that shell. If the first connection is refused, start one process
    /// and ask again; a second refusal still settles the setting and leaves
    /// the verdict to the read-back.
    fn plant_and_ask(&mut self) -> Result<String> {
        self.adb.plant_setting(self.transport, self.log)?;
        std::thread::sleep(ZYGOTE_RAISES);
        match self.adb.ask_raised_shell(self.transport, self.log) {
            Ok(answer) => Ok(answer),
            Err(first) => {
                (self.log)(format!(
                    "< The raised shell did not answer ({first:#}); starting a process and asking again."
                ));
                self.adb.nudge_zygote(self.transport, self.log);
                std::thread::sleep(ZYGOTE_RAISES);
                match self.adb.ask_raised_shell(self.transport, self.log) {
                    Ok(answer) => Ok(answer),
                    Err(second) => {
                        // The exit code of `nc` is not the verdict: settle the
                        // setting and let the read-back decide, exactly as the
                        // recipe does after its own retry.
                        (self.log)(format!(
                            "< The raised shell still did not answer ({second:#}); the read-back decides."
                        ));
                        Ok(format!("{first:#}; {second:#}"))
                    }
                }
            }
        }
    }

    /// Remove the setting the payload was planted in and prove it is gone.
    /// This is the state the pass has to leave the head unit in, so it runs on
    /// every way out.
    fn settle(&mut self) -> Result<String> {
        let value = self
            .adb
            .settle_setting(self.transport, self.serial, self.log)?;
        // A confirmed residue already got its second delete. An error or an
        // unreadable answer leaves `Drop` a chance to settle it before the
        // pass reports.
        self.settled = value.is_some();
        Ok(value.unwrap_or_else(|| "unknown".to_owned()))
    }
}

impl<F> Drop for Pass<'_, F>
where
    F: FnMut(String),
{
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        if let Err(error) = self
            .adb
            .settle_setting(self.transport, self.serial, self.log)
        {
            (self.log)(format!(
                "< The preparation could not settle after itself: {error:#}"
            ));
        }
    }
}

/// `true` or `false` from `getprop`, and `None` for anything else: a head unit
/// that answers with neither has not said the property is on.
fn install_failure_hint(message: &str) -> &'static str {
    if message.contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE") {
        "The installed app is signed with a different certificate. Uninstall it only if replacing it is intended, then retry."
    } else if message.contains("INSTALL_FAILED_VERSION_DOWNGRADE") {
        "The head unit already has a newer version. Select an equal or newer bundle."
    } else if message.contains("INSTALL_FAILED_INVALID_APK") {
        "Android rejected one of the APK files. The bundle contains an invalid or mismatched split."
    } else if message.contains("INSTALL_FAILED_INTERNAL_ERROR") {
        "Android returned an internal error. Recheck the bundle and the installed versions before retrying."
    } else if message.contains("not support adb install") {
        "The firmware blocks installation over ADB. Prepare the head unit first."
    } else {
        "ADB did not confirm the installation. Recheck installed apps before retrying. "
    }
}

fn last_number(line: &str) -> Option<u32> {
    line.split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<u32>().ok())
        .next_back()
}

fn parse_property(output: &str) -> Option<bool> {
    match output.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Why the property refused to change: what the scripts printed, and whether
/// the payload was left armed. This exists because "it did not work" is the
/// sentence that sends an operator to look for a reason by hand.
fn describe_blocked(answer: &str, setting: Option<&str>) -> String {
    let mut reasons: Vec<String> = Vec::new();
    for line in answer.lines().map(str::trim) {
        let lower = line.to_ascii_lowercase();
        if lower.contains("error") || lower.contains("failed") || lower.contains("denied") {
            reasons.push(line.to_owned());
        }
    }
    if setting.is_some_and(|setting| setting != "null") {
        reasons.push(format!("{} still holds a payload", unlock::SETTING));
    }
    if reasons.is_empty() {
        format!(
            "{} did not read false, and the head unit said nothing about it",
            unlock::PROPERTY
        )
    } else {
        reasons.join("; ")
    }
}

fn temp_path(stem: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "mazda-{stem}-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn capture_file() -> Result<fs::File> {
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;

    Ok(fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(temp_path("adb-output"))?)
}

/// A device the adb server reaches over the network rather than the cable:
/// `adb connect` targets (`host:port`), wireless debugging found over mDNS
/// (`adb-…._adb-tls-connect._tcp`), and the Android emulators on this PC.
/// The head unit is only ever plugged in, and the adb server is shared with
/// every other tool on the PC, so a device it can reach any other way is
/// somebody else's — and would otherwise be handed the shell password and
/// the APKs, or make the one plugged in look ambiguous.
fn reached_over_network(serial: &str) -> bool {
    serial.contains(':') || serial.contains("._adb") || serial.starts_with("emulator-")
}

/// The listed devices the scan leaves alone because they are reached over the
/// network, so the log can say why a device in `adb devices` was not used.
fn network_serials(output: &str) -> Vec<&str> {
    output
        .lines()
        .skip_while(|line| line.trim() != "List of devices attached")
        .skip(1)
        .filter_map(|line| line.split_whitespace().next())
        .filter(|serial| !serial.ends_with(':') && reached_over_network(serial))
        .collect()
}

fn ready_device_row<'a>(listing: &'a str, serial: &str) -> Option<&'a str> {
    listing.lines().find(|line| {
        let mut fields = line.split_whitespace();
        fields.next() == Some(serial) && fields.next() == Some("device")
    })
}

fn listed_transport_id(line: &str) -> Option<u64> {
    let mut ids = line
        .split_whitespace()
        .skip(2)
        .filter_map(|field| field.strip_prefix("transport_id:"));
    let id = ids.next()?.parse().ok()?;
    (id > 0 && ids.next().is_none()).then_some(id)
}

fn select_device(output: &str) -> Result<Device> {
    let mut lines = output.lines();
    lines
        .find(|line| line.trim() == "List of devices attached")
        .context("Missing ADB device list")?;
    let mut status = Device::Disconnected;
    for line in lines {
        let line = line.trim();
        let Some((serial, rest)) = line
            .strip_prefix("(no serial number)")
            .map(|rest| ("", rest))
            .or_else(|| line.split_once(char::is_whitespace))
        else {
            continue;
        };
        if serial.ends_with(':') || serial == "*" || reached_over_network(serial) {
            continue;
        }
        let mut fields = rest.split_whitespace();
        let device = match fields.next() {
            Some("device") if !serial.is_empty() => {
                // Deliberately no product or model check. The EZ-6 answers as
                // `product:j90a model:MZ680`, and matching those values used to
                // be a condition for shell access; it was dropped on purpose,
                // because firmware of another market reports other values, and
                // refusing a head unit that sits authorized in front of the
                // operator is worse than letting the operation fail on its own.
                Device::Ready(serial.to_owned())
            }
            Some("unauthorized") => Device::Unauthorized,
            Some(
                "device" | "offline" | "bootloader" | "host" | "recovery" | "rescue" | "sideload"
                | "authorizing" | "connecting" | "detached" | "unknown",
            ) => Device::Offline,
            Some("no") if fields.next() == Some("permissions") => Device::Offline,
            _ => continue,
        };
        if status != Device::Disconnected {
            return Ok(Device::Multiple);
        }
        status = device;
    }
    Ok(status)
}

fn text(output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    [stdout.trim(), stderr.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "a test reports a problem by panicking, and unwrap is the shortest way to say which assertion failed"
    )]
    use super::*;

    #[test]
    fn shell_authorization_is_detected() {
        assert!(shell_authorized("uid=2000(shell) uid=2000 gid=2000"));
        assert!(shell_authorized("uid=0(root) gid=0(root)"));
        assert!(!shell_authorized(
            "Please enter password, use \"adb shell password\""
        ));
        assert!(password_accepted("PASSWORD IS RIGHT"));
        assert!(!password_accepted("WRONG PASSWORD"));
    }

    #[test]
    fn configured_passwords_are_quoted_and_removed_from_diagnostics() {
        assert_eq!(password_argument(DEFAULT_PASSWORD), DEFAULT_PASSWORD);
        let password = "value's two words";
        assert_eq!(password_argument(password), "'value'\\''s two words'");
        assert_eq!(
            redact_password(
                &format!("{password} {}", password_argument(password)),
                password
            ),
            "***** *****"
        );
    }

    #[test]
    fn bundled_adb_starts_and_repairs_incomplete_files() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let folder =
            std::env::temp_dir().join(format!("ez6-adb-test-{}-{stamp}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let result = (|| -> Result<()> {
            let mut messages = Vec::new();
            let adb = bundled_adb(&folder, &mut |entry| messages.push(entry))?;
            assert_eq!(adb.path, folder.join("adb.exe"));
            assert!(messages
                .iter()
                .any(|entry| entry.contains(BUNDLED_ADB_VERSION)));
            fs::write(folder.join("AdbWinApi.dll"), b"incomplete")?;
            bundled_adb(&folder, &mut |_| {})?;
            for &(name, bytes) in BUNDLED_FILES {
                assert!(matches_bundle(&folder.join(name), bytes)?);
            }
            Ok(())
        })();
        for &(name, _) in BUNDLED_FILES {
            let _ = fs::remove_file(folder.join(name));
        }
        let _ = fs::remove_dir(&folder);
        result.unwrap();
    }

    #[test]
    fn device_scan_handles_startup_output_and_ambiguous_targets() {
        let header = "* daemon started successfully\nList of devices attached\n";
        let scan = |lines| select_device(&format!("{header}{lines}")).unwrap();
        assert_eq!(
            scan("phone unauthorized\nez6 device product:j90a"),
            Device::Multiple
        );
        assert_eq!(scan("phone device\nez6 device"), Device::Multiple);
        assert_eq!(scan("ez6 offline"), Device::Offline);
        assert_eq!(
            scan(
                "ez6 device product:j90a model:MZ680\nadb: device connectivity warning\nadditional diagnostic"
            ),
            Device::Ready("ez6".to_owned())
        );
        assert_eq!(
            scan("ez6 device\n(no serial number) no permissions"),
            Device::Multiple
        );
        assert_eq!(scan("(no serial number) device"), Device::Offline);
        assert_eq!(scan(""), Device::Disconnected);
        // Only the cable counts: whatever else the shared adb server reaches
        // is neither the head unit nor a reason to call it ambiguous.
        assert_eq!(
            scan(
                "192.168.1.20:5555 device product:x model:Pixel\n\
                 adb-1A2B3C-xyz._adb-tls-connect._tcp device\n\
                 emulator-5554 device\n\
                 ez6 device product:j90a model:MZ680"
            ),
            Device::Ready("ez6".to_owned())
        );
        assert_eq!(scan("[::1]:5555 device"), Device::Disconnected);
        assert_eq!(
            network_serials(&format!(
                "{header}192.168.1.20:5555 device\nemulator-5554 device\nez6 device\nadb: warning"
            )),
            ["192.168.1.20:5555", "emulator-5554"]
        );
        assert!(select_device("error: could not start server").is_err());
    }

    /// An authorized device is a usable device: what it claims to be is left
    /// out of the decision, so the same line is accepted whatever product and
    /// model fields it carries.
    #[test]
    fn any_authorized_device_is_ready_whatever_it_reports() -> Result<()> {
        let scan = |details| {
            select_device(&format!(
                "List of devices attached\nserial device {details}"
            ))
        };
        for details in [
            "",
            "product:lynx model:Pixel_7a",
            "product:j90a model:MZ680",
            "product:j90a model:MZ680 model:Pixel_7a",
        ] {
            assert_eq!(
                scan(details)?,
                Device::Ready("serial".to_owned()),
                "{details:?}"
            );
        }
        Ok(())
    }

    /// The allowlist is explicit, and an unsupported device is named in the
    /// error with what it actually reports and what the program supports.
    #[test]
    fn install_transport_reports_an_unsupported_identity_verbatim() -> Result<()> {
        let head = emulator::Head::scripted(
            "echo List of devices attached\necho OTHER device product:phone model:Phone transport_id:1",
        )?;
        let error = head
            .adb()
            .install_transport("OTHER", &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(error.contains("product:phone"), "{error}");
        assert!(error.contains("model:Phone"), "{error}");
        assert!(error.contains("j90a / MZ680"), "{error}");
        assert!(error.contains("huron / SA8155_Digital_Cockpit"), "{error}");
        assert!(error.contains("Nothing was sent"), "{error}");
        assert_eq!(head.calls().trim(), "devices -l");
        Ok(())
    }

    /// The EZ-6 has been seen with two USB identities; both are accepted, and
    /// anything else is not.
    #[test]
    fn the_identity_allowlist_names_both_supported_units() -> Result<()> {
        for fields in [
            &["product:j90a", "model:MZ680"][..],
            &["product:huron", "model:SA8155_Digital_Cockpit"][..],
            &[
                "product:huron",
                "model:SA8155_Digital_Cockpit",
                "device:huron",
            ][..],
        ] {
            assert!(supported_identity(fields).is_ok(), "{fields:?}");
        }
        let error = supported_identity(&["product:phone", "model:Phone"]).unwrap_err();
        assert!(error.to_string().contains("product:phone"));
        assert!(error.to_string().contains("model:Phone"));
        Ok(())
    }

    #[test]
    fn install_transport_stops_on_conflicting_or_duplicate_mazda_identity_fields() -> Result<()> {
        for fields in [
            "product:j90a model:MZ680 model:Other",
            "product:j90a product:Other model:MZ680",
            "product:j90a model:MZ680 model:MZ680",
            "product:j90a",
        ] {
            let head = emulator::Head::scripted(&format!(
                "echo List of devices attached\necho SERIAL device {fields} transport_id:1"
            ))?;
            let result = head.adb().install_transport("SERIAL", &mut |_| {});
            assert!(result.is_err(), "{fields}");
            assert_eq!(head.calls().trim(), "devices -l");
        }
        Ok(())
    }

    #[test]
    fn a_large_apk_is_given_time_for_streaming_and_installation() {
        let mib = 1024 * 1024;
        assert_eq!(
            sized_timeout(INSTALL_TIMEOUT, 0, INSTALL_RATE),
            INSTALL_TIMEOUT
        );
        assert_eq!(
            sized_timeout(INSTALL_TIMEOUT, 150 * mib, INSTALL_RATE),
            INSTALL_TIMEOUT + Duration::from_secs(300)
        );
    }

    #[test]
    fn installed_versions_require_valid_records() {
        let versions = parse_installed_versions(
            "package:com.example.one versionCode:12\r\npackage:com.example.two versionCode:4294967297\r\n"
        ).unwrap();
        assert_eq!(versions.get("com.example.one"), Some(&12));
        assert_eq!(versions.get("com.example.two"), Some(&4294967297));
        assert!(parse_installed_versions("Error: a permission is required.").is_err());
        assert!(parse_installed_versions("package:com.example.one").is_err());
        assert!(parse_installed_versions(
            "package:com.example.one versionCode:12\nError: partial inventory"
        )
        .is_err());
    }

    // A bounded local delay. Unlike a loopback ping, it needs no network access.
    const LATE_ANSWER: &str = r#"cd /d "%SystemRoot%"
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "Start-Sleep -Seconds 2""#;

    /// Every timeout in this file exists for one situation: a head unit that
    /// has stopped answering. Measured against a head unit that answers late,
    /// because the real ones are minutes long.
    #[test]
    fn a_command_that_outlives_its_timeout_is_reported_as_a_timeout() -> Result<()> {
        let head = emulator::Head::scripted(LATE_ANSWER)?;
        let mut messages = Vec::new();
        let started = Instant::now();
        let error = head
            .adb()
            .run_with_timeout(&["shell", "id"], Duration::from_millis(200), &mut |entry| {
                messages.push(entry)
            })
            .unwrap_err(); // a head unit that is still thinking has not answered
        let elapsed = started.elapsed();
        assert!(
            Duration::from_millis(150) < elapsed && elapsed < Duration::from_secs(9),
            "{elapsed:?}"
        );
        let reason = format!("{error:#}");
        assert!(reason.contains("timed out after 200 ms"), "{reason}");
        assert!(
            messages
                .last()
                .is_some_and(|entry| entry.contains("timed out")),
            "the operator only reads the log: {messages:?}"
        );
        Ok(())
    }

    /// The shell is the one command that is handed a password on stdin, so it
    /// is waited for separately and has to give up on its own.
    #[test]
    fn a_shell_that_never_answers_is_reported_as_a_timeout() -> Result<()> {
        let head = emulator::Head::scripted(LATE_ANSWER)?;
        let mut messages = Vec::new();
        let error = head
            .adb()
            .shell(
                "SERIAL",
                &["id"],
                "secret",
                Duration::from_millis(200),
                &mut |entry| messages.push(entry),
            )
            .unwrap_err(); // a shell that never prints is not an authorized one
        assert!(
            format!("{error:#}").contains("adb shell timed out after 200 ms"),
            "{error:#}"
        );
        assert!(
            messages
                .last()
                .is_some_and(|entry| entry.contains("timed out")),
            "the operator only reads the log: {messages:?}"
        );
        assert!(
            !messages.iter().any(|entry| entry.contains("secret")),
            "{messages:?}"
        );
        Ok(())
    }

    #[test]
    fn whole_second_timeouts_are_described_in_seconds() {
        assert_eq!(describe_timeout(Duration::from_secs(15)), "15 seconds");
        assert_eq!(describe_timeout(Duration::from_millis(1_500)), "1500 ms");
    }

    #[test]
    fn short_passwords_are_masked_only_as_whole_words() {
        assert_eq!(
            redact_password("versionCode:12 uid=2000 password 1", "1"),
            "versionCode:12 uid=2000 password *****"
        );
        assert_eq!(redact_password("1\n2 1", "1"), "*****\n2 *****");
        assert_eq!(
            redact_password("sh: 12: not found (12) password=12 versionCode:123", "12"),
            "sh: *****: not found (*****) password=***** versionCode:123"
        );
        assert_eq!(redact_password("echo a b", "a b"), "echo *****");
        assert_eq!(
            redact_password("sh: x2@#Shell2: not found", "2@#Shell"),
            "sh: x*****2: not found"
        );
    }

    #[test]
    fn install_multiple_streams_the_original_base_and_splits() -> Result<()> {
        let head = emulator::Head::fresh()?;
        let base = head.write("base.apk", b"base")?;
        head.track_apk(&base, "com.example.sample", 123)?;
        let arm = head.write("split_config.arm64_v8a.apk", b"arm")?;
        let dpi = head.write("split_config.xxhdpi.apk", b"dpi")?;
        let cancelled = AtomicBool::new(false);
        head.adb().install_apks(
            "EMULATOR",
            "com.example.sample",
            &[&base, &arm, &dpi],
            10,
            &cancelled,
            &mut |_| {},
        )?;
        let calls = head.calls();
        assert!(
            calls.contains("install-multiple --streaming -r -g --user 0 --pkg com.example.sample "),
            "{calls}"
        );
        assert_eq!(head.read("installed/com.example.sample.apk").trim(), "123");
        let paths = head
            .adb()
            .package_paths("EMULATOR", "com.example.sample", &mut |_| {})?;
        assert!(paths[0].ends_with("/base.apk"), "{paths:?}");
        assert!(
            paths
                .iter()
                .any(|path| path.ends_with("split_config.arm64_v8a.apk")),
            "{paths:?}"
        );
        assert!(
            paths
                .iter()
                .any(|path| path.ends_with("split_config.xxhdpi.apk")),
            "{paths:?}"
        );
        Ok(())
    }

    #[test]
    fn the_emulator_reports_arm64_and_a_480_density() -> Result<()> {
        let head = emulator::Head::fresh()?;
        let abis = head.adb().device_abilist("EMULATOR", &mut |_| {})?;
        assert_eq!(abis.first().map(String::as_str), Some("arm64-v8a"));
        assert_eq!(head.adb().device_density("EMULATOR", &mut |_| {})?, 480);
        Ok(())
    }

    #[test]
    fn opening_settings_after_a_reboot_enters_the_password_first() -> Result<()> {
        let head = emulator::Head::fresh()?;
        head.require_password()?;
        head.adb()
            .open_settings("EMULATOR", "fixture", &mut |_| {})?;
        let calls = head.calls();
        let password = calls.find("shell password").context(calls.clone())?;
        let settings = calls.find("shell am start").context(calls.clone())?;
        assert!(password < settings, "{calls}");
        Ok(())
    }

    /// Settings open on the device that answers now, not on the one the
    /// operator picked earlier: a serial that has stopped being attached gets
    /// nothing sent to it.
    #[test]
    fn a_device_that_is_no_longer_attached_opens_no_settings() -> Result<()> {
        let head = emulator::Head::scripted(
            "echo List of devices attached\necho OTHER device product:j90a model:MZ680",
        )?;
        let error = head
            .adb()
            .open_settings("SERIAL", "fixture", &mut |_| {})
            .unwrap_err();
        assert!(error.to_string().contains("unavailable"), "{error}");
        assert_eq!(head.calls().trim(), "devices -l");
        Ok(())
    }

    #[test]
    fn an_answer_beyond_the_read_limit_is_refused() -> Result<()> {
        let head = emulator::Head::scripted("type flood.txt")?;
        head.write("flood.txt", &vec![b'x'; OUTPUT_LIMIT as usize + 1])?;
        let error = head
            .adb()
            .run_with_timeout(&["logcat", "-d"], Duration::from_secs(10), &mut |_| {})
            .unwrap_err(); // a flood of output is what the limit is for
        assert!(format!("{error:#}").contains("read limit"), "{error:#}");
        Ok(())
    }
}
