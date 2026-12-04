//! The `adb` client: unpacking the bundled binary and every command the
//! head unit answers. Each command is bounded by a timeout and a size limit,
//! because a head unit that has gone quiet has to be reported rather than
//! waited on. The shell password goes only to the bundled `adb.exe` (as the
//! argument of `adb shell password` and on the stdin of shell commands) and
//! never reaches a log line.

use crate::model::{data_dir, write_atomic, Device, DEFAULT_PASSWORD};
use crate::unlock::{self, Unlock as UnlockState};
use anyhow::{ensure, Context, Result};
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
/// What an installation is given before its size is counted: the head unit
/// copies the APK into the session, optimizes it, and publishes the package.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(180);
/// The slowest the head unit is expected to copy and optimize an APK, in
/// bytes per second: two seconds per MiB on top of `INSTALL_TIMEOUT`.
const INSTALL_RATE: u64 = 512 * 1024;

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
/// a `pm install` the head unit started but never reported on has still
/// said something, and that something must not be thrown away with the
/// process.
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
                // A script left behind by an earlier blocked run is cleaned
                // here too: the file is a delivery vehicle, not an artifact.
                self.remove_unlock_script(serial, password, log);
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
            // A script that outlives its wait is not automatically a failure:
            // it may have switched the property before the shell went quiet,
            // and the read-back below — not the script's exit — is the
            // verdict. Everything the script printed before the timeout is
            // kept as the cross-check it was always meant to be.
            let output = match self.shell(
                serial,
                &["sh", unlock::SCRIPT],
                password,
                UNLOCK_TIMEOUT,
                log,
            ) {
                Ok(output) => output,
                Err(error) => match error.downcast::<TimedOut>() {
                    Ok(timed_out) => {
                        log(
                            "< The unlock script outlived its wait — the read-back decides"
                                .to_owned(),
                        );
                        timed_out.output
                    }
                    Err(error) => {
                        return Err(error).context("Run the unlock script on the head unit");
                    }
                },
            };
            // The script is a delivery vehicle: every run re-pushes it, so
            // once the verdict is in the car keeps nothing of this stage.
            self.remove_unlock_script(serial, password, log);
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

    /// Installs one transferred APK with `pm install -r -g`: the command the
    /// firmware allows, re-installing over the old version while keeping its
    /// data, and `-g` granting the manifest's runtime permissions up front —
    /// a head unit never shows a permission dialog, so an app that needs one
    /// would otherwise sit without it. `apk_size` decides how long the
    /// installation is given.
    pub fn install_apk(
        &self,
        serial: &str,
        password: &str,
        package: &str,
        version_code: u64,
        apk_size: u64,
        log: &mut impl FnMut(String),
    ) -> Result<()> {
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
        let remote = remote_apk(package, Some(version_code));
        // The expected version never reaches the head unit — `pm install`
        // takes no such argument — but the log names what this installation
        // is asked to produce, so the version check can be read against it.
        log(format!("< Installing {package} version {version_code}"));
        let answer = self.shell(
            serial,
            &["pm", "install", "-r", "-g", &remote],
            password,
            sized_timeout(INSTALL_TIMEOUT, apk_size, INSTALL_RATE),
            log,
        );
        let output = match answer {
            Ok(output) => output,
            Err(error) => {
                // A shell that died without an answer still has what the head
                // unit wrote before it went quiet — the verdict, or the
                // package manager's complaint — and that is worth more than
                // the timeout that cut the wait.
                let detail = format!("{error:#}");
                let (partial, timed_out) = match error.downcast::<TimedOut>() {
                    Ok(timed_out) => (timed_out.output, true),
                    Err(_) => (
                        Output {
                            status: std::process::ExitStatus::default(),
                            stdout: Vec::new(),
                            stderr: Vec::new(),
                        },
                        false,
                    ),
                };
                let stdout = String::from_utf8_lossy(&partial.stdout).into_owned();
                if timed_out && install_succeeded(&stdout) {
                    // The head unit printed Success before the shell died:
                    // the verdict stands, and only the wait ended with it.
                    log(format!(
                        "< {package}: the head unit reported Success before the shell timed out"
                    ));
                    self.remove_remote_apk(serial, password, package, Some(version_code), log);
                    return Ok(());
                }
                let cause = redact_password(&detail, password);
                let reason = if stdout.trim().is_empty() {
                    cause
                } else {
                    let complaint = self
                        .install_failure_reason(serial, password, package, log)
                        .map(|complaint| format!("{cause} — {complaint}"))
                        .unwrap_or_else(|| format!("{cause} — {}", parse_failure(&stdout).unwrap_or_default()));
                    complaint
                };
                return Err(anyhow::anyhow!("{reason}")
                    .context(format!("Install {package}")));
            }
        };
        let answer_stdout = String::from_utf8_lossy(&output.stdout);
        ensure!(
            output.status.success() && install_succeeded(&answer_stdout),
            "{}",
            redact_password(
                &parse_failure(&answer_stdout).unwrap_or_else(|| format!(
                    "the head unit reported no Success ({})",
                    installer_answer(&answer_stdout).unwrap_or_else(|| "no answer".to_owned())
                )),
                password
            )
        );
        Ok(())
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

    /// Uploads one APK to `/data/local/tmp/<package>[-<version>].apk` — the
    /// only folder the system installer can read.
    pub fn push_apk(
        &self,
        serial: &str,
        local: &Path,
        package: &str,
        version: Option<u64>,
        log: &mut impl FnMut(String),
    ) -> Result<()> {
        let remote = remote_apk(package, version);
        let size = fs::metadata(local)
            .with_context(|| format!("Read {}", local.display()))?
            .len();
        log(format!("> Transferring {package} — {size} bytes"));
        self.push_file(serial, local, &remote, log)
    }

    /// Deletes the staging copy after the package manager reported Success:
    /// the APK has been installed, and the transfer copy has nothing to do.
    pub fn remove_remote_apk(
        &self,
        serial: &str,
        password: &str,
        package: &str,
        version: Option<u64>,
        log: &mut impl FnMut(String),
    ) {
        let remote = remote_apk(package, version);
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

    /// Deletes the unlock script from the head unit once the stage is done
    /// with it. The file is a delivery vehicle — every run re-pushes it — so
    /// leaving it behind would be the one artifact this stage leaves on the
    /// car, and a stale copy is one an operator can mistake for the source of
    /// truth. Best effort: a script that lingers costs the car nothing.
    fn remove_unlock_script(&self, serial: &str, password: &str, log: &mut impl FnMut(String)) {
        let result = self
            .shell(
                serial,
                &["rm", "-f", unlock::SCRIPT],
                password,
                SHELL_TIMEOUT,
                log,
            )
            .and_then(|output| {
                ensure!(
                    output.status.success(),
                    "ADB reported exit {}",
                    output.status.code().unwrap_or(-1)
                );
                Ok(())
            });
        if let Err(error) = result {
            log(format!("< Could not remove {}: {error:#}", unlock::SCRIPT));
        }
    }
}

/// The only path the system installer accepts for a transferred APK. The
/// expected version rides in the file name — a package name carries no
/// hyphen, so `<package>-<version>.apk` is unambiguous — which is how the
/// emulated head unit remembers the version it is asked to install; the real
/// package manager reads it from the APK's manifest and never sees it.
fn remote_apk(package: &str, version: Option<u64>) -> String {
    match version {
        Some(version) => format!("{REMOTE_APK_DIR}/{package}-{version}.apk"),
        None => format!("{REMOTE_APK_DIR}/{package}.apk"),
    }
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

/// The answer `pm install` prints when the package manager accepted the
/// package: the word `Success` on a line of its own, which is exactly what
/// MazdaUnlock's own installer waits for before calling an install done.
fn install_succeeded(stdout: &str) -> bool {
    stdout
        .lines()
        .map(str::trim)
        .any(|line| line.eq_ignore_ascii_case("Success"))
}

/// A line of the head unit's answer that is neither a verdict nor empty,
/// reported when the answer holds no verdict at all.
fn installer_answer(stdout: &str) -> Option<String> {
    let line = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?
        .to_owned();
    (!install_succeeded(stdout)).then_some(line)
}

/// The installer's reason for leaving a package uninstalled: the `Error:`
/// line the package manager prints, or an `INSTALL_*` reason on its own.
/// An `Error:` line with nothing after it still counts as a rejection — the
/// answer is then explained by the tokens of the head unit's own output.
fn parse_failure(output: &str) -> Option<String> {
    let mut reported: Option<String> = None;
    for line in output.lines().map(str::trim) {
        if let Some(error) = line.strip_prefix("Error:") {
            if !error.trim().is_empty() {
                reported = Some(error.trim().to_owned());
            } else {
                reported.get_or_insert_with(String::new);
            }
        } else if line == "Failure" {
            reported.get_or_insert_with(String::new);
        } else {
            // `Failure [INSTALL_FAILED_INTERNAL_ERROR]`: the token sits
            // inside brackets, so the line is searched as a whole.
            if let Some((_, rest)) = line.split_once('[') {
                let token = rest
                    .trim_end_matches(']')
                    .split_whitespace()
                    .next()
                    .unwrap_or_default();
                if token.starts_with("INSTALL_") {
                    reported.get_or_insert_with(|| token.to_owned());
                }
            }
            if let Some(token) = line
                .split_whitespace()
                .find(|token| token.starts_with("INSTALL_"))
            {
                reported.get_or_insert_with(|| token.to_owned());
            }
        }
    }
    reported.map(|reason| {
        if reason.is_empty() {
            "the head unit reported a failure".to_owned()
        } else {
            reason
        }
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

    /// The verdict `pm install` prints, exactly the way the package manager
    /// does it and the way MazdaUnlock's own installer reads it.
    #[test]
    fn the_success_verdict_is_the_package_managers_own_word() {
        assert!(install_succeeded("Success\n"));
        assert!(install_succeeded("Performing Streamed Install\r\nSuccess\r\n"));
        assert!(install_succeeded("  success  \n"));
        assert!(!install_succeeded("Failure [INSTALL_FAILED_INTERNAL_ERROR]\n"));
        assert!(!install_succeeded(""));
        // A word inside another word is not a verdict.
        assert!(!install_succeeded("Unsuccessful\n"));
    }

    #[test]
    fn the_install_command_is_the_plain_pm_install_of_the_transferred_apk() -> Result<()> {
        let head = emulator::Head::answering("Success\n")?;
        let mut log = Vec::new();
        head.adb().install_apk(
            "SERIAL",
            "",
            "com.example.sample",
            7,
            0,
            &mut |line| log.push(line),
        )?;
        let calls = head.calls();
        // The expected version rides in the transferred file name, so the
        // emulated head unit can remember it; `pm install` itself stays plain.
        assert!(
            calls.contains("shell pm install -r -g /data/local/tmp/com.example.sample-7.apk"),
            "{calls}"
        );
        assert!(
            log.iter()
                .any(|line| line == "< Installing com.example.sample version 7"),
            "{log:?}"
        );
        Ok(())
    }

    #[test]
    fn a_package_the_head_unit_rejects_is_reported_with_the_error_line() -> Result<()> {
        let head = emulator::Head::answering(
            "Failure [INSTALL_FAILED_INTERNAL_ERROR]\n",
        )?;
        let mut log = |_| {};
        let error = head
            .adb()
            .install_apk("SERIAL", "", "com.example.sample", 7, 0, &mut log)
            .err()
            .context("a rejected package must not install cleanly")?;
        let message = format!("{error:#}");
        assert!(message.contains("INSTALL_FAILED_INTERNAL_ERROR"), "{message}");
        Ok(())
    }

    /// A head unit that says nothing has not said Success: an empty answer
    /// and an answer without a verdict are both a failure, never an install.
    #[test]
    fn an_answer_without_a_success_line_is_not_reported_as_installed() -> Result<()> {
        let silent = emulator::Head::answering("")?;
        let mut log = |_| {};
        let message = format!(
            "{:#}",
            silent
                .adb()
                .install_apk("SERIAL", "", "com.example.sample", 7, 0, &mut log)
                .err()
                .context("a silent head unit must not install cleanly")?
        );
        assert!(message.contains("no Success"), "{message}");
        assert!(message.contains("no answer"), "{message}");

        let chatter = emulator::Head::answering("Performing Streamed Install\n")?;
        let message = format!(
            "{:#}",
            chatter
                .adb()
                .install_apk("SERIAL", "", "com.example.sample", 7, 0, &mut |_| {})
                .err()
                .context("an answer without a verdict must not install cleanly")?
        );
        assert!(message.contains("Performing Streamed Install"), "{message}");
        Ok(())
    }

    #[test]
    fn installer_failures_are_reported_with_their_reason() {
        // A later line wins: the head unit's own `Error:` text is the last
        // word of the answer.
        assert_eq!(
            parse_failure("Failure [INSTALL_FAILED_VERSION_DOWNGRADE]\nError: older apk")
                .as_deref(),
            Some("older apk")
        );
        // With nothing after `Error:`, the token of the answer is reported.
        assert_eq!(
            parse_failure("Failure [INSTALL_FAILED_VERSION_DOWNGRADE]\nError:").as_deref(),
            Some("INSTALL_FAILED_VERSION_DOWNGRADE")
        );
        assert_eq!(
            parse_failure("Performing Streamed Install\nError: INSTALL_FAILED_MISSING_SPLIT")
                .as_deref(),
            Some("INSTALL_FAILED_MISSING_SPLIT")
        );
        // A bare reason line the head unit prints without an `Error:` prefix.
        assert_eq!(
            parse_failure("INSTALL_FAILED_OLDER_SDK com.example.sample")
                .as_deref(),
            Some("INSTALL_FAILED_OLDER_SDK")
        );
        // A successful answer carries no reason.
        assert_eq!(parse_failure("Success\n"), None);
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

    /// A command that times out still hands over what it printed, so a
    /// `pm install` the head unit started but never finished its report of
    /// is decided by its own printed answer: a `Success` line is a verdict,
    /// and anything else is not.
    #[test]
    fn a_verdict_printed_before_a_timeout_still_counts() -> Result<()> {
        // Long enough for `cmd.exe` to start and print while the other tests
        // run beside it; half a second was not, once in a dozen runs.
        const PATIENCE: Duration = Duration::from_secs(2);
        let head = emulator::Head::scripted(&format!("echo Success\n{LATE_ANSWER}"))?;
        let answer = head
            .adb()
            .shell("SERIAL", &["pm"], "", PATIENCE, &mut |_| {});
        let output = match answer {
            Ok(output) => output,
            Err(error) => {
                let detail = format!("{error:#}");
                error
                    .downcast::<TimedOut>()
                    .with_context(|| format!("a late answer must still time out: {detail}"))?
                    .output
            }
        };
        assert!(
            install_succeeded(&String::from_utf8_lossy(&output.stdout)),
            "the printed Success line is the verdict"
        );

        let silent = emulator::Head::scripted(LATE_ANSWER)?;
        let answer = silent
            .adb()
            .shell("SERIAL", &["pm"], "", PATIENCE, &mut |_| {});
        let error = match answer {
            Ok(_) => panic!("a head unit that never answers must time out"),
            Err(error) => error,
        };
        let _ = error.downcast::<TimedOut>().context("the silent head unit must time out")?;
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
    fn an_error_line_without_a_reason_still_explains_itself() {
        // `Error:` with nothing after it still names the answer as a
        // rejection; the empty reason is replaced, not reported as text.
        assert_eq!(
            parse_failure("Failure\nError:  ").as_deref(),
            Some("the head unit reported a failure")
        );
        // The failure token of the answer is the reason when there is one.
        assert_eq!(
            parse_failure("Failure [INSTALL_FAILED_INTERNAL_ERROR]\nError:").as_deref(),
            Some("INSTALL_FAILED_INTERNAL_ERROR")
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
        // The script is a delivery vehicle: once the verdict is in it is
        // removed from the head unit, after the read-back that proves it.
        let removed = calls
            .find(&format!("rm -f {}", unlock::SCRIPT))
            .context(calls.clone())?;
        assert!(run < removed, "the script outlives its run: {calls}");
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

    /// When the script itself reports that the system shell never answered,
    /// the blocked unlock names it: the reason in the log is the script's own
    /// note, not a bare "it did not work".
    #[test]
    fn a_blocked_unlock_carries_the_scripts_own_reason() -> Result<()> {
        let head = emulator::Head::scripted(
            r#"if "%~4"=="id" (
  echo uid=2000^(shell^)
  exit /b 0
)
if "%~4"=="getprop" (
  echo true
  exit /b 0
)
if "%~4"=="settings" (
  echo null
  exit /b 0
)
if "%~4"=="sh" (
  echo note=the system shell on port 4321 failed to switch the property
  echo prop=true
  echo setting=null
  exit /b 0
)
exit /b 0
"#, 
        )?;
        let mut log = Vec::new();
        let state = head
            .adb()
            .unlock_installs("EMULATOR", "fixture", &mut |entry| log.push(entry))?;
        let UnlockState::Blocked(reason) = state else {
            panic!("a silent listener must be reported as one, got {state:?}");
        };
        assert!(
            reason.contains("failed to switch the property"),
            "{reason}"
        );
        Ok(())
    }

    /// A script that outlives its wait is decided by the read-back, not by
    /// the timeout: the head unit switched the property before the shell went
    /// quiet, so the unlock counts even though the script never exited.
    #[test]
    fn an_unlock_script_that_outlives_its_wait_is_decided_by_the_read_back() -> Result<()> {
        // The property reads on until the script raises the flag, then off; the
        // script prints its verdict and hangs past the unlock wait.
        let head = emulator::Head::scripted(
            r#"if "%~1"=="devices" goto :devices
if "%~3"=="push" exit /b 0
if "%~4"=="id" goto :id
if "%~4"=="getprop" goto :getprop
if "%~4"=="settings" goto :settings
if "%~4"=="sh" goto :sh
exit /b 0

:devices
echo List of devices attached
echo EMULATOR device
exit /b 0

:id
echo uid=2000^(shell^)
exit /b 0

:getprop
if exist "unlocked.flag" (
  echo false
) else (
  echo true
)
exit /b 0

:settings
echo null
exit /b 0

:sh
echo prop=false
echo setting=null
type nul >"unlocked.flag"
ping -n 92 127.0.0.1 >nul
exit /b 0
"#, 
        )?;
        let mut log = Vec::new();
        let state = head
            .adb()
            .unlock_installs("EMULATOR", "fixture", &mut |entry| log.push(entry))?;
        assert_eq!(state, UnlockState::Unlocked, "{state:?}");
        assert!(
            log.iter()
                .any(|line| line.contains("outlived its wait")),
            "the timeout is reported, not swallowed: {log:?}"
        );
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
