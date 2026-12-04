//! The `adb` client: unpacking the bundled binary and every command the
//! head unit answers. Each command is bounded by a timeout and a size limit,
//! because a head unit that has gone quiet has to be reported rather than
//! waited on. The shell password goes only to the bundled `adb.exe` (as the
//! argument of `adb shell password` and on the stdin of shell commands) and
//! never reaches a log line.

use crate::model::{data_dir, write_atomic, Device, DEFAULT_PASSWORD};
use crate::unlock::{self, Unlock as UnlockState};
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub mod emulator;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const OUTPUT_LIMIT: u64 = 1024 * 1024;
/// The GitHub token the updater may be given has no business in `adb.exe`,
/// let alone in the adb server daemon that outlives this process.
const RELEASE_TOKEN_VARIABLE: &str = "MAZDA_EZ6_RELEASE_TOKEN";
const BUNDLED_ADB_VERSION: &str = env!("BUNDLED_ADB_VERSION");

/// Shell commands time out faster than the connection checks: a lost head
/// unit should be reported instead of blocking the stage.
const SHELL_TIMEOUT: Duration = Duration::from_secs(15);
/// What an installation is given before its size is counted: the helper
/// copies the APK into the session, Android optimizes it, and the helper then
/// waits for the version to show up (`docs/InstallHelper.java`).
const INSTALL_TIMEOUT: Duration = Duration::from_secs(180);
/// The slowest the head unit is expected to copy and optimize an APK, in
/// bytes per second: two seconds per MiB on top of `INSTALL_TIMEOUT`, which
/// leaves room for the helper's own wait of one second per MiB.
const INSTALL_RATE: u64 = 512 * 1024;

pub const HELPER_DEX: &str = "/data/local/tmp/InstallHelper.dex";
const REMOTE_APK_DIR: &str = "/data/local/tmp";
/// What the unlock script is given: it sleeps twice, waits on a listener that
/// may take ten seconds to answer, and then reads its own setting back.
const UNLOCK_TIMEOUT: Duration = Duration::from_secs(90);
/// What a transfer is given before its size is counted.
const PUSH_TIMEOUT: Duration = Duration::from_secs(120);
/// The slowest a diagnostic cable is expected to carry a transfer, in bytes
/// per second. A fixed timeout cut a large APK off mid-transfer and reported
/// the same "timed out" as a head unit that had stopped answering.
const PUSH_RATE: u64 = 1024 * 1024;

/// `base`, plus the time `size` bytes take at `bytes_per_second`.
fn sized_timeout(base: Duration, size: u64, bytes_per_second: u64) -> Duration {
    base + Duration::from_secs(size.div_ceil(bytes_per_second))
}

/// A command that outlived its timeout, with what it had written by then:
/// an installer that printed its verdict and then failed to exit has still
/// answered, and that answer must not be thrown away with the process.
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
        )
    }
}

impl std::error::Error for TimedOut {}

/// The helper the app uploads to the head unit. A `static`, not a function
/// around `include_bytes!`: inlined into its call sites, the bytes came out
/// once per caller, and the executable carried two copies of them.
static HELPER_DEX_BYTES: &[u8] = include_bytes!("../Assets/helper/InstallHelper.dex");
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
    let adb = Adb {
        path: folder.join("adb.exe"),
    };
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
        log(format!("> adb {}", args.join(" ")));
        let result = self.execute(args, None, timeout, "ADB command");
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
    ) -> Result<Output> {
        let input = input.filter(|input| !input.is_empty());
        let mut stdout = capture_file()?;
        let mut stderr = capture_file()?;
        let mut child = Command::new(&self.path)
            .args(args)
            .env_remove(RELEASE_TOKEN_VARIABLE)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?)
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
        let command = if args.first() == Some(&"password") {
            "password *****".to_owned()
        } else {
            args.join(" ")
        };
        log(format!("> adb -s {serial} shell {command}"));
        let full: Vec<&str> = ["-s", serial, "shell"]
            .into_iter()
            .chain(args.iter().copied())
            .collect();
        let result = self.execute(&full, Some(password), timeout, "adb shell");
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
        select_device(&listing)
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

    pub fn installed_versions(
        &self,
        serial: &str,
        password: &str,
        log: &mut impl FnMut(String),
    ) -> Result<BTreeMap<String, u64>> {
        self.authorize_shell(serial, password, log)?;
        let output = self.shell(
            serial,
            &[
                "pm",
                "list",
                "packages",
                "--show-versioncode",
                "--user",
                "current",
            ],
            password,
            SHELL_TIMEOUT,
            log,
        )?;
        ensure!(
            output.status.success(),
            "Read installed versions: {}",
            redact_password(&text(&output), password)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        parse_installed_versions(&stdout)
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

    /// `true` when the file exists in `/data/local/tmp` (or the path given).
    pub fn file_present(
        &self,
        serial: &str,
        password: &str,
        path: &str,
        log: &mut impl FnMut(String),
    ) -> Result<bool> {
        let output = self.shell(serial, &["ls", "-l", path], password, SHELL_TIMEOUT, log)?;
        Ok(output.status.success())
    }

    /// Uploads one local file with `adb push` (the transfer does not need the
    /// shell password), allowing it time for its size.
    pub fn push_file(
        &self,
        serial: &str,
        local: &Path,
        remote: &str,
        log: &mut impl FnMut(String),
    ) -> Result<()> {
        let local_name = local.to_string_lossy().into_owned();
        let size = fs::metadata(local)
            .with_context(|| format!("Read {}", local.display()))?
            .len();
        let output = self.run_with_timeout(
            &["-s", serial, "push", &local_name, remote],
            sized_timeout(PUSH_TIMEOUT, size, PUSH_RATE),
            log,
        )?;
        ensure!(output.status.success(), "adb push: {}", text(&output));
        Ok(())
    }

    /// `true` when the head unit already holds the bundled installer dex,
    /// verified by its SHA-256 checksum.
    pub fn helper_ready(
        &self,
        serial: &str,
        password: &str,
        log: &mut impl FnMut(String),
    ) -> Result<bool> {
        if !self.file_present(serial, password, HELPER_DEX, log)? {
            return Ok(false);
        }
        let output = self.shell(
            serial,
            &["sha256sum", HELPER_DEX],
            password,
            SHELL_TIMEOUT,
            log,
        )?;
        ensure!(
            output.status.success(),
            "Read the helper checksum: {}",
            redact_password(&text(&output), password)
        );
        let expected = format!("{:x}", Sha256::digest(HELPER_DEX_BYTES));
        Ok(checksum_matches(
            &String::from_utf8_lossy(&output.stdout),
            HELPER_DEX,
            &expected,
        ))
    }

    /// Uploads the installer dex from the bundled assets unless the head unit
    /// already holds an identical copy.
    pub fn deploy_helper(
        &self,
        serial: &str,
        password: &str,
        log: &mut impl FnMut(String),
    ) -> Result<()> {
        if self.helper_ready(serial, password, log)? {
            log(format!(
                "< {HELPER_DEX} already matches the bundled build — skipping the upload"
            ));
            return Ok(());
        }
        log(format!(
            "> Deploying InstallHelper.dex ({} bytes) to {HELPER_DEX}",
            HELPER_DEX_BYTES.len()
        ));
        let local = temp_path("InstallHelper");
        let result = (|| -> Result<()> {
            {
                let mut staged = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&local)
                    .context("Create InstallHelper.dex in the temp folder")?;
                staged.write_all(HELPER_DEX_BYTES)?;
                staged.sync_all()?;
            }
            self.push_file(serial, &local, HELPER_DEX, log)?;
            let output = self.shell(
                serial,
                &["chmod", "644", HELPER_DEX],
                password,
                SHELL_TIMEOUT,
                log,
            )?;
            ensure!(
                output.status.success(),
                "chmod: {}",
                redact_password(&text(&output), password)
            );
            ensure!(
                self.helper_ready(serial, password, log)?,
                "InstallHelper.dex did not match the bundled build after the upload"
            );
            Ok(())
        })();
        // The upload result is already in hand; a leftover temporary file is
        // not worth failing an installation that worked.
        let _ = fs::remove_file(&local);
        result
    }

    /// Reads `sys.config.app_install_disabled`, the property that decides
    /// whether the firmware checks the installer at all.
    ///
    /// `Ok(None)` is an answer this program does not know how to read — a head
    /// unit that answers something else is reported as such rather than taken
    /// for `true`, because a wrong guess here unlocks nothing and explains
    /// nothing.
    pub fn install_property(
        &self,
        serial: &str,
        password: &str,
        log: &mut impl FnMut(String),
    ) -> Result<Option<bool>> {
        self.authorize_shell(serial, password, log)?;
        let output = self.shell(
            serial,
            &["getprop", unlock::PROPERTY],
            password,
            SHELL_TIMEOUT,
            log,
        )?;
        ensure!(
            output.status.success(),
            "Read {}: {}",
            unlock::PROPERTY,
            redact_password(&text(&output), password)
        );
        Ok(parse_property(&text(&output)))
    }

    /// Switches the firmware's installer checks off, and proves it did.
    ///
    /// A property already reading `false` changes nothing. Otherwise the
    /// payload is planted, the system shell it raises writes the property, and
    /// the answer is read back — twice, because the one thing that must not
    /// happen is a script that ran and was believed.
    ///
    /// The framework is **not** restarted here: `ctl.restart zygote` is what
    /// applies the property, and it also drops USB back to Host, so the call
    /// belongs to whoever knows the operator is ready for it.
    pub fn unlock_installs(
        &self,
        serial: &str,
        password: &str,
        log: &mut impl FnMut(String),
    ) -> Result<UnlockState> {
        self.authorize_shell(serial, password, log)?;
        match self.install_property(serial, password, log)? {
            Some(false) => {
                log(format!(
                    "< {} already reads false — the installer checks are off",
                    unlock::PROPERTY
                ));
                return Ok(UnlockState::Ready);
            }
            Some(true) => log(format!(
                "> {} reads true — unlocking the installer",
                unlock::PROPERTY
            )),
            None => log(format!(
                "> {} did not answer — trying the unlock anyway",
                unlock::PROPERTY
            )),
        }

        let script = unlock::script();
        log(format!(
            "> Uploading the unlock script ({} bytes) to {}",
            script.len(),
            unlock::SCRIPT
        ));
        let local = temp_path("unlock");
        let result = (|| -> Result<UnlockState> {
            {
                let mut staged = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&local)
                    .context("Create the unlock script in the temp folder")?;
                staged.write_all(script.as_bytes())?;
                staged.sync_all()?;
            }
            self.push_file(serial, &local, unlock::SCRIPT, log)?;
            let output = self.shell(
                serial,
                &["sh", unlock::SCRIPT],
                password,
                UNLOCK_TIMEOUT,
                log,
            )?;
            let answer = text(&output);
            // The property is read again by its own command, not taken from
            // what the script printed: a script that died halfway still prints
            // whatever it reached. The script's own answer is kept only as a
            // cross-check, and a disagreement is worth a line of its own.
            let property = self.install_property(serial, password, log)?;
            let setting = self.setting_value(serial, password, log)?;
            let reported_prop = unlock::reported(&answer, "prop");
            let reported_setting = unlock::reported(&answer, "setting");
            let read_prop = property.map(|value| value.to_string()).unwrap_or_default();
            if reported_prop != Some(read_prop.as_str()) {
                log(format!(
                    "< The script reported prop={}, while the head unit reads {read_prop}",
                    reported_prop.unwrap_or("nothing")
                ));
            }
            if let Some(value) = reported_setting {
                if setting.as_deref() != Some(value) {
                    log(format!(
                        "< The script reported setting={value}, while the head unit reads {}",
                        setting.as_deref().unwrap_or("nothing")
                    ));
                }
            }
            log(format!(
                "< After the unlock: {}={:?}, {}={}",
                unlock::PROPERTY,
                property,
                unlock::SETTING,
                setting.as_deref().unwrap_or("unknown")
            ));
            if property == Some(false) {
                ensure!(
                    setting.as_deref() == Some("null"),
                    "The payload is still armed in {}: {} — zygote would replay it at every start",
                    unlock::SETTING,
                    setting.as_deref().unwrap_or("unknown")
                );
                return Ok(UnlockState::Unlocked);
            }
            Ok(UnlockState::Blocked(describe_blocked(
                &answer,
                setting.as_deref(),
            )))
        })();
        let _ = fs::remove_file(&local);
        result
    }

    /// Reads `hidden_api_blacklist_exemptions` — the setting the payload is
    /// planted in, and `null` when nothing is armed.
    fn setting_value(
        &self,
        serial: &str,
        password: &str,
        log: &mut impl FnMut(String),
    ) -> Result<Option<String>> {
        let output = self.shell(
            serial,
            &["settings", "get", "global", unlock::SETTING],
            password,
            SHELL_TIMEOUT,
            log,
        )?;
        ensure!(
            output.status.success(),
            "Read {}: {}",
            unlock::SETTING,
            redact_password(&text(&output), password)
        );
        let value = text(&output);
        Ok(Some(
            value
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or_default()
                .to_owned(),
        ))
    }

    /// Restarts the framework so the package manager reads the property again.
    ///
    /// A head unit takes this for a full restart and USB returns to Host, which
    /// is why nothing calls it on the operator's behalf.
    pub fn restart_framework(
        &self,
        serial: &str,
        password: &str,
        log: &mut impl FnMut(String),
    ) -> Result<()> {
        self.authorize_shell(serial, password, log)?;
        log("> Asking the head unit to restart its framework".to_owned());
        let output = self.shell(
            serial,
            &["setprop", "ctl.restart", "zygote"],
            password,
            SHELL_TIMEOUT,
            log,
        )?;
        let message = text(&output);
        ensure!(
            output.status.success() && !message.to_lowercase().contains("error"),
            "The framework did not restart: {}",
            redact_password(&message, password)
        );
        Ok(())
    }

    /// Returns the session ID that accompanied the helper's version observation.
    /// The installed version can match even when this particular session failed.
    /// `apk_size` decides how long the installation is given.
    pub fn install_apk(
        &self,
        serial: &str,
        password: &str,
        package: &str,
        version_code: u64,
        apk_size: u64,
        log: &mut impl FnMut(String),
    ) -> Result<u64> {
        let user = self.shell(
            serial,
            &["am", "get-current-user"],
            password,
            SHELL_TIMEOUT,
            log,
        )?;
        let current = String::from_utf8_lossy(&user.stdout);
        ensure!(
            user.status.success() && current.trim().parse::<u32>().is_ok(),
            "Could not determine the current Android user: {}",
            redact_password(&text(&user), password)
        );
        ensure!(
            current.trim() == "0",
            "Install {package}: Android user {} is active; the installer runs as user 0",
            current.trim()
        );
        let remote = remote_apk(package);
        let version = version_code.to_string();
        let answer = self.shell(
            serial,
            &[
                &format!("CLASSPATH={HELPER_DEX}"),
                "app_process",
                "/system/bin",
                "InstallHelper",
                &remote,
                package,
                &version,
            ],
            password,
            sized_timeout(INSTALL_TIMEOUT, apk_size, INSTALL_RATE),
            log,
        );
        let output = installation_answer(answer, package, log)?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        // The helper reports a version observation. The shell's process exit
        // code also cannot supply a PackageInstaller session result.
        let result = parse_reported_version(&stdout);
        if result.is_err() {
            if let Some(complaint) = self.install_failure_reason(serial, password, package, log) {
                log(format!(
                    "< Recent head unit diagnostic for {package} (session not identified): {complaint}"
                ));
            }
        }
        result
            .map_err(|error| anyhow::anyhow!("{}", redact_password(&error.to_string(), password)))
            .with_context(|| {
                format!(
                    "Install {package} (ADB exit {})",
                    output.status.code().unwrap_or(-1)
                )
            })
    }

    /// The installer's own complaint about a rejected package, taken from the
    /// tail of the head unit log. Best effort: the log is shared, so the line
    /// may already have scrolled away.
    fn install_failure_reason(
        &self,
        serial: &str,
        password: &str,
        package: &str,
        log: &mut impl FnMut(String),
    ) -> Option<String> {
        // The 400 lines of logcat would bury the rest of the log, so only the
        // command is passed on and its answer is summed up below: a `>` line
        // still never stands without its `<`.
        let output = self.shell(
            serial,
            &["logcat", "-d", "-t", "400"],
            password,
            SHELL_TIMEOUT,
            &mut |line| {
                if line.starts_with("> ") {
                    log(line);
                }
            },
        );
        let output = match output {
            Ok(output) => output,
            Err(error) => {
                log(format!(
                    "< logcat: {}",
                    redact_password(&format!("{error:#}"), password)
                ));
                return None;
            }
        };
        let complaint = installer_complaint(&String::from_utf8_lossy(&output.stdout), package)
            .map(|line| redact_password(&line, password));
        if complaint.is_none() {
            log(format!(
                "< [exit {}] logcat: no installer complaint about {package}",
                output.status.code().unwrap_or(-1)
            ));
        }
        complaint
    }

    /// Uploads one APK to `/data/local/tmp/<package>.apk` — the only folder
    /// the system installer can read.
    pub fn push_apk(
        &self,
        serial: &str,
        local: &Path,
        package: &str,
        log: &mut impl FnMut(String),
    ) -> Result<()> {
        let remote = remote_apk(package);
        let size = fs::metadata(local)
            .with_context(|| format!("Read {}", local.display()))?
            .len();
        log(format!("> Transferring {package} — {size} bytes"));
        self.push_file(serial, local, &remote, log)
    }

    /// Deletes the staging copy after the helper reports a version, when the
    /// APK has already been copied into the install session.
    pub fn remove_remote_apk(
        &self,
        serial: &str,
        password: &str,
        package: &str,
        log: &mut impl FnMut(String),
    ) {
        let remote = remote_apk(package);
        let result = self
            .shell(serial, &["rm", "-f", &remote], password, SHELL_TIMEOUT, log)
            .and_then(|output| {
                ensure!(
                    output.status.success(),
                    "ADB reported exit {}",
                    output.status.code().unwrap_or(-1)
                );
                Ok(())
            });
        if let Err(error) = result {
            log(format!("< Could not remove {remote}: {error:#}"));
        }
    }
}

/// The only path the system installer accepts for a transferred APK.
fn remote_apk(package: &str) -> String {
    format!("{REMOTE_APK_DIR}/{package}.apk")
}

/// Matches one `sha256sum` line (`<64 hex digits>  <path>`) against the
/// expected digest of the file that line reports.
fn checksum_matches(output: &str, path: &str, expected: &str) -> bool {
    let mut lines = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let (Some(line), None) = (lines.next(), lines.next()) else {
        return false;
    };
    let Some((actual, reported)) = line.split_once(char::is_whitespace) else {
        return false;
    };
    actual.len() == 64
        && actual.bytes().all(|byte| byte.is_ascii_hexdigit())
        && actual.eq_ignore_ascii_case(expected)
        && reported.trim_start() == path
}

fn parse_installed_versions(output: &str) -> Result<BTreeMap<String, u64>> {
    let mut versions = BTreeMap::new();
    for line in output.lines().map(str::trim) {
        if let Some(line) = line.strip_prefix("package:") {
            let (name, code) = line
                .split_once(" versionCode:")
                .context("Installed package record has no version code")?;
            ensure!(
                !name.is_empty(),
                "Installed package record has no package name"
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
    }
    ensure!(
        !versions.is_empty(),
        "ADB returned no installed package records"
    );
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

/// The words the installer helper prints to say how a package ended up. They
/// are a protocol with one end in `docs/InstallHelper.java` and the other in
/// the parser below, and a rename on either side is silent until somebody
/// installs something, so a test reads the helper source against this list.
const HELPER_SESSION: &str = "session=";
const HELPER_COMMITTED: &str = "committed=";
const HELPER_FAILED: &str = "failed=";
const HELPER_UNCONFIRMED: &str = "unconfirmed=";

/// The helper prints `session=<id>` when it has created the installer session
/// and `committed=<id>` once the package manager reports the requested version.
/// A matching ID associates the observation with this invocation only.
fn parse_reported_version(output: &str) -> Result<u64> {
    if let Some(reason) = parse_failure(output) {
        bail!("{reason}");
    }
    for line in output.lines().map(str::trim) {
        if let Some(reason) = line.strip_prefix(HELPER_UNCONFIRMED) {
            bail!("The outcome is unconfirmed: {reason}");
        }
    }
    let mut session: Option<u64> = None;
    let mut reported: Option<u64> = None;
    let session_id = |id: &str| {
        id.parse::<u32>()
            .ok()
            .filter(|&id| id > 0 && id <= i32::MAX as u32)
            .map(u64::from)
            .context("InstallHelper printed an invalid session ID")
    };
    for line in output.lines().map(str::trim) {
        if let Some(id) = line.strip_prefix(HELPER_SESSION) {
            ensure!(
                session.is_none(),
                "InstallHelper printed multiple session IDs"
            );
            session = Some(session_id(id)?);
        } else if let Some(id) = line.strip_prefix(HELPER_COMMITTED) {
            let id = session_id(id)?;
            ensure!(
                session == Some(id) && reported.is_none(),
                "InstallHelper reported a version for an unexpected session"
            );
            reported = Some(id);
        }
    }
    match (session, reported) {
        (_, Some(id)) => Ok(id),
        (Some(id), None) => bail!("The outcome is unconfirmed: session {id} had no final verdict"),
        (None, _) => bail!("The outcome is unconfirmed: InstallHelper printed no verdict"),
    }
}

/// `true` or `false` from `getprop`, and `None` for anything else: a head unit
/// that answers with neither has not said the property is on.
fn parse_property(output: &str) -> Option<bool> {
    let value = output.lines().map(str::trim).find_map(|line| {
        let line = line.to_ascii_lowercase();
        (line == "true" || line == "false").then(|| line == "true")
    });
    value.or_else(|| {
        let lower = output.to_ascii_lowercase();
        if lower.contains("true") {
            Some(true)
        } else if lower.contains("false") {
            Some(false)
        } else {
            None
        }
    })
}

/// Why the property refused to change: what the script printed, and whether the
/// payload was left armed. `describe_blocked` exists because "it did not work"
/// is the sentence that sent an operator to look for a reason by hand.
fn describe_blocked(answer: &str, setting: Option<&str>) -> String {
    let mut reasons: Vec<String> = Vec::new();
    for line in answer.lines().map(str::trim) {
        let lower = line.to_ascii_lowercase();
        if lower.contains("error") || lower.contains("failed") || lower.contains("denied") {
            reasons.push(line.to_owned());
        }
    }
    if let Some(setting) = setting {
        if setting != "null" {
            reasons.push(format!("{} still holds a payload", unlock::SETTING));
        }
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

/// The helper's answer to one installation. A helper that printed its verdict
/// and then failed to exit has still answered: the verdict is the answer and
/// the timeout only its epilogue. Without a verdict the outcome is unknown.
fn installation_answer(
    answer: Result<Output>,
    package: &str,
    log: &mut impl FnMut(String),
) -> Result<Output> {
    let error = match answer {
        Ok(output) => return Ok(output),
        Err(error) => error,
    };
    match error.downcast::<TimedOut>() {
        Ok(timed_out) if helper_verdict(&timed_out.output.stdout) => {
            log(format!(
                "< {package}: the helper gave its verdict before the shell timed out"
            ));
            Ok(timed_out.output)
        }
        Ok(timed_out) => Err(anyhow::Error::new(timed_out)),
        Err(error) => Err(error),
    }
    .with_context(|| format!("Install {package}: the outcome is unconfirmed"))
}

/// Whether the helper's output already holds a verdict on the session.
fn helper_verdict(stdout: &[u8]) -> bool {
    String::from_utf8_lossy(stdout)
        .lines()
        .map(str::trim)
        .any(|line| {
            [HELPER_COMMITTED, HELPER_FAILED, HELPER_UNCONFIRMED]
                .iter()
                .any(|word| line.starts_with(word))
        })
}

/// The installer's reason for leaving a package uninstalled, reported as
/// `failed=<text>` instead of `committed=`.
fn parse_failure(output: &str) -> Option<String> {
    output
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix(HELPER_FAILED))
        .map(|reason| match reason.trim() {
            "" => "InstallHelper reported a failure without a reason".to_owned(),
            reason => reason.to_owned(),
        })
}

/// The last log line blaming the installer for this package.
fn installer_complaint(log: &str, package: &str) -> Option<String> {
    log.lines()
        .rev()
        .map(str::trim)
        .find(|line| {
            line.split(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '.' | '_'))
                .any(|token| token == package)
                && (line.contains("INSTALL_FAILED")
                    || line.contains("INSTALL_PARSE_FAILED")
                    || line.contains("not support"))
        })
        .map(str::to_owned)
}

/// A private, uniquely named path in the shared temporary folder.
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
/// somebody else's — and would otherwise be handed the shell password, the
/// helper and the APKs, or make the one plugged in look ambiguous.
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
    fn a_matching_session_reports_a_version_observation() {
        assert_eq!(
            parse_reported_version("session=893426359\ncommitted=893426359").unwrap(),
            893426359
        );
        assert!(parse_reported_version("session=1").is_err());
        assert!(parse_reported_version("").is_err());
        assert!(parse_reported_version("committed=42").is_err());
        assert!(parse_reported_version("session=41\ncommitted=42").is_err());
        assert!(parse_reported_version("session=42\ncommitted=42\nfailed=rejected").is_err());
        assert!(parse_reported_version("session=42\ncommitted=42\nunconfirmed=timeout").is_err());
    }

    /// The parser above understands words, and the head unit only says them
    /// because `InstallHelper.java` prints them. The helper is rebuilt from
    /// that source by a script, so the source is read here: a rename on the
    /// Java side fails a test instead of a car.
    #[test]
    fn the_helper_source_still_prints_what_the_parser_reads() {
        let java = include_str!("../../docs/InstallHelper.java");
        for printed in [
            HELPER_SESSION,
            HELPER_COMMITTED,
            HELPER_FAILED,
            HELPER_UNCONFIRMED,
        ] {
            assert!(
                java.contains(&format!("println(\"{printed}")),
                "InstallHelper.java no longer prints {printed}"
            );
        }
    }

    #[test]
    fn the_install_command_reaches_the_helper_on_the_head_unit() -> Result<()> {
        let head = emulator::Head::answering("session=17\ncommitted=17\n")?;
        let mut log = |_| {};
        let committed =
            head.adb()
                .install_apk("SERIAL", "", "com.example.sample", 7, 0, &mut log)?;
        assert_eq!(committed, 17);
        // `cmd.exe` re-quotes arguments holding an `=`, so compare unquoted.
        let calls = head.calls().replace('"', "");
        assert!(calls.contains(
            "shell CLASSPATH=/data/local/tmp/InstallHelper.dex app_process /system/bin InstallHelper /data/local/tmp/com.example.sample.apk com.example.sample 7"
        ), "{calls}");
        Ok(())
    }

    #[test]
    fn a_package_the_head_unit_rejects_is_reported_with_the_helpers_reason() -> Result<()> {
        let head = emulator::Head::answering(
            "session=17\nfailed=com.example.sample 7 is not installed (package absent)\n",
        )?;
        let mut log = |_| {};
        let error = head
            .adb()
            .install_apk("SERIAL", "", "com.example.sample", 7, 0, &mut log)
            .err()
            .context("a rejected package must not install cleanly")?;
        let message = format!("{error:#}");
        assert!(
            message.contains("com.example.sample 7 is not installed (package absent)"),
            "{message}"
        );
        Ok(())
    }

    #[test]
    fn a_helper_that_never_answers_is_not_reported_as_installed() -> Result<()> {
        let silent = emulator::Head::answering("")?;
        let mut log = |_| {};
        let message = format!(
            "{:#}",
            silent
                .adb()
                .install_apk("SERIAL", "", "com.example.sample", 7, 0, &mut log)
                .err()
                .context("a silent helper must not install cleanly")?
        );
        assert!(message.contains("no verdict"), "{message}");

        let session = emulator::Head::answering("session=17\n")?;
        let message = format!(
            "{:#}",
            session
                .adb()
                .install_apk("SERIAL", "", "com.example.sample", 7, 0, &mut log)
                .err()
                .context("an uncommitted session must not install cleanly")?
        );
        assert!(message.contains("no final verdict"), "{message}");
        Ok(())
    }

    #[test]
    fn installer_failures_are_reported_with_their_reason() {
        assert_eq!(
            parse_failure("session=17\nfailed=com.x 12 is not installed (package absent)")
                .as_deref(),
            Some("com.x 12 is not installed (package absent)")
        );
        assert_eq!(parse_failure("session=17\ncommitted=17"), None);
        assert_eq!(
            installer_complaint(
                "W/PackageManager: not support adb install com.x\nI/ActivityManager: idle\nE/PackageManager: INSTALL_FAILED_VERSION_DOWNGRADE for com.x",
                "com.x"
            )
            .as_deref(),
            Some("E/PackageManager: INSTALL_FAILED_VERSION_DOWNGRADE for com.x")
        );
        assert_eq!(
            installer_complaint("I/ActivityManager: idle", "com.x"),
            None
        );
    }

    /// A reason the helper caught is only a reason if it reaches the log. The
    /// Windows app prints what the shell wrote, so every caught throwable has
    /// to be written to stdout as a `note=` line: one that goes to stderr, or
    /// to a stack trace nobody parses, is a reason the operator never reads.
    #[test]
    fn every_caught_throwable_of_the_helper_reaches_the_log() {
        let java = include_str!("../../docs/InstallHelper.java");
        let catches = java.matches("} catch (").count();
        let reports = java.matches("report(").count().saturating_sub(1);
        let describes = java.matches("describe(").count().saturating_sub(1);
        assert!(
            catches >= 4 && reports >= 3 && describes >= 2,
            "InstallHelper.java catches {catches} throwables but reports {reports} of them"
        );
        // The reports go to stdout, which is the only stream the log shows.
        for line in java.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("System.err.println") {
                panic!("a reason printed to stderr is never read: {trimmed}");
            }
        }
    }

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
    fn installer_does_not_target_a_different_android_user() -> Result<()> {
        let head = emulator::Head::scripted("echo 10")?;
        let error = head
            .adb()
            .install_apk("SERIAL", "", "com.example.sample", 7, 0, &mut |_| {})
            .unwrap_err();
        assert!(error.to_string().contains("Android user 10 is active"));
        assert!(!head.calls().contains("app_process"));
        Ok(())
    }

    #[test]
    fn helper_checksum_output_is_verified_exactly() {
        let digest = "a".repeat(64);
        let line = format!("{digest}  {HELPER_DEX}");
        assert!(checksum_matches(&line, HELPER_DEX, &digest));
        assert!(!checksum_matches(&line, HELPER_DEX, &"b".repeat(64)));
        // A different file, a short digest, or extra output is not a match.
        assert!(!checksum_matches(
            &line,
            "/data/local/tmp/other.dex",
            &digest
        ));
        assert!(!checksum_matches(
            &format!("{:063}", 1),
            HELPER_DEX,
            &digest
        ));
        assert!(!checksum_matches(
            &format!("{line}\n{line}"),
            HELPER_DEX,
            &digest
        ));
        assert!(!checksum_matches("Permission denied", HELPER_DEX, &digest));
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

    #[test]
    fn a_large_apk_is_given_time_for_its_size() {
        let mib = 1024 * 1024;
        assert_eq!(
            sized_timeout(PUSH_TIMEOUT, 0, PUSH_RATE),
            Duration::from_secs(120)
        );
        assert_eq!(
            sized_timeout(PUSH_TIMEOUT, 150 * mib, PUSH_RATE),
            Duration::from_secs(270)
        );
        assert_eq!(
            sized_timeout(INSTALL_TIMEOUT, 150 * mib, INSTALL_RATE),
            Duration::from_secs(480)
        );
        // A part of a second still counts as a second.
        assert_eq!(
            sized_timeout(PUSH_TIMEOUT, 1, PUSH_RATE),
            Duration::from_secs(121)
        );
    }

    /// A command that times out still hands over what it printed, and an
    /// installation whose helper printed its verdict before hanging is decided
    /// by that verdict rather than reported as unconfirmed.
    #[test]
    fn a_verdict_printed_before_a_timeout_still_counts() -> Result<()> {
        // Long enough for `cmd.exe` to start and print while the other tests
        // run beside it; half a second was not, once in a dozen runs.
        const PATIENCE: Duration = Duration::from_secs(2);
        let head = emulator::Head::scripted(&format!(
            "echo session=17\necho committed=17\n{LATE_ANSWER}"
        ))?;
        let answer = head
            .adb()
            .shell("SERIAL", &["app_process"], "", PATIENCE, &mut |_| {});
        let mut lines = Vec::new();
        let output =
            installation_answer(answer, "com.example.sample", &mut |line| lines.push(line))?;
        assert_eq!(
            parse_reported_version(&String::from_utf8_lossy(&output.stdout))?,
            17
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("before the shell timed out")),
            "{lines:?}"
        );

        let silent = emulator::Head::scripted(&format!("echo session=17\n{LATE_ANSWER}"))?;
        let answer = silent
            .adb()
            .shell("SERIAL", &["app_process"], "", PATIENCE, &mut |_| {});
        let error = installation_answer(answer, "com.example.sample", &mut |_| {})
            .err()
            .context("a helper with no verdict must not count as installed")?;
        assert!(
            format!("{error:#}").contains("outcome is unconfirmed"),
            "{error:#}"
        );
        Ok(())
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
    }

    /// A head unit that answers ten seconds late. The `ping` it waits on is
    /// left behind when the timeout kills `cmd.exe`, so it runs outside the
    /// emulator folder, which it would otherwise keep from being deleted.
    const LATE_ANSWER: &str = "cd /d %SystemRoot%\nping -n 10 127.0.0.1 >nul";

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

    /// The helper deployed to the head unit is the committed dex, not the
    /// Java source the protocol test above reads. A source edit that was never
    /// rebuilt into the dex would pass that test and fail in the car.
    #[test]
    fn the_bundled_helper_dex_prints_what_the_parser_reads() {
        let dex = HELPER_DEX_BYTES;
        for printed in [
            HELPER_SESSION,
            HELPER_COMMITTED,
            HELPER_FAILED,
            HELPER_UNCONFIRMED,
        ] {
            assert!(
                dex.windows(printed.len())
                    .any(|window| window == printed.as_bytes()),
                "InstallHelper.dex does not contain {printed}; rebuild it with scripts/build-helper.ps1"
            );
        }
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
    fn a_failure_without_a_reason_still_explains_itself() {
        assert_eq!(
            parse_failure("session=17\nfailed=").as_deref(),
            Some("InstallHelper reported a failure without a reason")
        );
    }

    #[test]
    fn opening_settings_after_a_reboot_enters_the_password_first() -> Result<()> {
        let head = emulator::Head::fresh()?;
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

    /// A head unit whose property reads `true` refuses installs, and the
    /// unlock is what turns it off. The property is read before the script is
    /// sent — an already unlocked head unit is planted with nothing.
    #[test]
    fn an_unlocked_head_unit_is_planted_with_nothing() -> Result<()> {
        let head = emulator::Head::fresh()?;
        head.write("state/unlocked", b"")?;
        let mut log = Vec::new();
        let state = head
            .adb()
            .unlock_installs("EMULATOR", "fixture", &mut |entry| log.push(entry))?;
        assert_eq!(state, UnlockState::Ready, "{state}");
        assert!(
            !head.calls().contains(&format!("sh {}", unlock::SCRIPT)),
            "{}",
            head.calls()
        );
        Ok(())
    }

    /// The unlock runs one script and then reads the property back with its own
    /// command: a script that died halfway must not be believed.
    #[test]
    fn the_unlock_uploads_its_script_and_reads_the_property_back() -> Result<()> {
        let head = emulator::Head::fresh()?;
        let mut log = Vec::new();
        let state = head
            .adb()
            .unlock_installs("EMULATOR", "fixture", &mut |entry| log.push(entry))?;
        assert_eq!(state, UnlockState::Unlocked, "{state}");
        let calls = head.calls();
        let push = calls.find("push ").context(calls.clone())?;
        let run = calls
            .find(&format!("sh {}", unlock::SCRIPT))
            .context(calls.clone())?;
        let read = calls
            .rfind(&format!("getprop {}", unlock::PROPERTY))
            .context(calls.clone())?;
        assert!(push < run && run < read, "{calls}");
        // The answer of the script is a cross-check, not the evidence.
        assert!(
            log.iter().any(|line| line.contains("prop=false")),
            "{log:?}"
        );
        Ok(())
    }

    /// A property that will not change has to say so: `Blocked` carries what
    /// the head unit answered, because "it did not work" is the sentence that
    /// sends an operator looking for a reason by hand.
    #[test]
    fn a_property_that_refuses_is_reported_with_what_the_head_unit_said() -> Result<()> {
        // A head unit whose shell answers everything: the property never moves,
        // and the script says why.
        let head = emulator::Head::scripted(
            r#"if "%~4"=="id" (
  echo uid=2000^(shell^) gid=2000^(shell^)
  exit /b 0
)
if "%~4"=="getprop" (
  echo true
  exit /b 0
)
if "%~4"=="settings" (
  echo a-payload
  exit /b 0
)
echo setprop: Permission denied
exit /b 0
"#,
        )?;
        let mut log = Vec::new();
        let state = head
            .adb()
            .unlock_installs("EMULATOR", "fixture", &mut |entry| log.push(entry))?;
        let UnlockState::Blocked(reason) = state else {
            panic!("a refusal must be reported as one, got {state:?}");
        };
        assert!(reason.contains("Permission denied"), "{reason}");
        Ok(())
    }

    #[test]
    fn a_property_is_read_as_a_boolean_or_not_at_all() {
        assert_eq!(parse_property("true\n"), Some(true));
        assert_eq!(parse_property("false\n"), Some(false));
        assert_eq!(parse_property("  false  \n"), Some(false));
        // A head unit that answers with neither has not said the property is on.
        assert_eq!(parse_property(""), None);
        assert_eq!(parse_property("error: no property\n"), None);
    }

    /// `logcat` answers with whatever the head unit feels like saying. More
    /// than the limit is refused rather than appended to the log without end.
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
