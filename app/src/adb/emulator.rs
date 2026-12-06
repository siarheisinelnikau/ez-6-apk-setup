//! A head unit made of a batch file.
//!
//! `Head` is written into a folder of its own and answers the command lines
//! the installer sends, so the live workflow can be walked through without a
//! car: the same stand-in the tests put in place of `adb` is what
//! `--emulated-head-unit` starts. The folder is the head unit's memory —
//! whether the shell is authorized, whether firmware permits installation,
//! which packages are installed and at which version — and it goes away with
//! the emulator.
//!
//! Every command the head unit does not know ends in a failure code rather
//! than a plausible answer, because a stand-in that guesses is worse than one
//! that admits it was never taught the command.

use super::Adb;
use anyhow::{Context, Result};

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// The serial the emulated head unit answers to, and the only one `adb
/// devices` reports: a command sent to another head unit fails loudly instead
/// of being answered by the wrong one.
const SERIAL: &str = "EMULATOR";

/// A running emulated head unit. Dropping it forgets everything it held.
pub struct Head {
    dir: PathBuf,
}

impl Head {
    /// One authorized USB device with firmware that permits the standard installer.
    pub fn fresh() -> Result<Self> {
        let script = SCRIPT
            .replace("@@SERIAL@@", SERIAL)
            .replace("@@PROPERTY@@", super::INSTALL_POLICY)
            .replace("@@SETTING@@", super::unlock::SETTING);
        let head = Self::create(&script)?;
        for folder in [
            "state",
            "fixtures",
            "installed",
            "system",
            "owner-known",
            "pushed",
        ] {
            fs::create_dir(head.dir.join(folder)).context("Prepare the emulated head unit")?;
        }
        fs::write(head.dir.join("state/authorized"), [])?;
        fs::write(head.dir.join("state/policy"), b"false\r\n")?;
        for (package, version) in [("com.mazda.vehicle", "1"), ("com.mazda.settings", "31")] {
            fs::write(
                head.dir.join("installed").join(format!("{package}.apk")),
                format!("{version}\r\n"),
            )
            .context("Install the head unit's own software")?;
            fs::write(
                head.dir.join("system").join(format!("{package}.apk")),
                format!("{version}\r\n"),
            )?;
        }
        Ok(head)
    }

    /// The `adb` the installer should talk to.
    pub fn adb(&self) -> Adb {
        Adb::new(self.dir.join("adb.bat"))
    }

    /// Teach the emulator which exact APK bytes map to a package and version.
    pub fn track_apk(&self, path: &std::path::Path, package: &str, version: u64) -> Result<()> {
        let folder = self.dir.join("fixtures").join(package);
        fs::create_dir_all(&folder)?;
        fs::copy(path, folder.join(format!("{version}.apk")))?;
        Ok(())
    }

    /// A head unit whose answers are the given batch script, for the tests
    /// that need one specific answer and nothing else.
    #[cfg(test)]
    pub(crate) fn scripted(script: &str) -> Result<Self> {
        Self::create(script)
    }

    #[cfg(test)]
    pub(crate) fn require_password(&self) -> Result<()> {
        fs::remove_file(self.dir.join("state/authorized"))?;
        Ok(())
    }

    /// Every command line the head unit was handed, one per call.
    #[cfg(test)]
    pub(crate) fn calls(&self) -> String {
        fs::read_to_string(self.dir.join("calls.txt")).unwrap_or_default()
    }

    /// Puts a file where a scripted answer can reach it, for answers too
    /// large to write inside a command line.
    #[cfg(test)]
    pub(crate) fn write(&self, name: &str, contents: &[u8]) -> Result<PathBuf> {
        let path = self.dir.join(name);
        fs::write(&path, contents).context("Write to the emulated head unit")?;
        Ok(path)
    }

    /// The content of a file the emulated head unit holds, for the tests that
    /// read its memory rather than its command lines.
    #[cfg(test)]
    pub(crate) fn read(&self, name: &str) -> String {
        fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }

    fn create(script: &str) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir();
        fs::create_dir_all(&root).context("Prepare the emulator temporary directory")?;
        let dir = root.join(format!(
            "mazda-adb-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        Self::create_at(dir, script)
    }

    fn create_at(dir: PathBuf, script: &str) -> Result<Self> {
        fs::create_dir(&dir).context("Create the emulated head unit folder")?;
        let head = Self { dir };
        // Keep literal exclamation marks in the script path and command arguments.
        // Without the fixture directory, its relative reads and writes are unsafe.
        let body = format!(
            "@echo off\r\nsetlocal DisableDelayedExpansion\r\ncd /d \"%~dp0\" || exit /b 89\r\n\
             >>calls.txt echo %*\r\n{}\r\n",
            script.replace('\n', "\r\n")
        );
        fs::write(head.dir.join("adb.bat"), body).context("Write the emulated head unit")?;
        Ok(head)
    }
}

impl Drop for Head {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Keep policy checks and installed packages in separate fixture state.
const SCRIPT: &str = r#"
if "%~1"=="devices" goto :devices
if "%~1"=="-d" goto :onlyUsb
if "%~1"=="-t" goto :transport
if "%~1"=="-s" goto :serial
exit /b 90

:devices
echo List of devices attached
if exist "state\transport" (
  set /p transport=<"state\transport"
) else (
  set "transport=1"
)
echo @@SERIAL@@ device product:j90a model:MZ680 transport_id:%transport%
exit /b 0

:transport
if exist "state\transport" (
  set /p transport=<"state\transport"
) else (
  set "transport=1"
)
if not "%~2"=="%transport%" exit /b 91
if "%~3"=="shell" goto :shell
if not "%~3"=="get-serialno" exit /b 91
if exist "state\transport-serial" (
  type "state\transport-serial"
) else (
  echo @@SERIAL@@
)
exit /b 0

:onlyUsb
if not "%~2"=="get-serialno" exit /b 91
if exist "state\usb-serial" (
  type "state\usb-serial"
) else (
  echo @@SERIAL@@
)
exit /b 0

:serial
if not "%~2"=="@@SERIAL@@" exit /b 91
if "%~3"=="install" goto :install
if "%~3"=="install-multiple" goto :installMultiple
goto :shell

:shell
if not "%~3"=="shell" exit /b 92
rem The plant arrives as one command carrying the payload, so it is matched
rem by its first words: cmd compares strings, it does not match patterns.
set "COMMAND=%~4"
if "%COMMAND:~0,19%"=="settings put global" goto :armed
if "%~4"=="id" goto :identity
if "%~4"=="password" goto :authorize
if not exist "state\authorized" goto :identity
if "%~4"=="pm" goto :pm
if "%~4"=="am" goto :user
if "%~4"=="getprop" goto :getprop
if "%~4"=="setprop" goto :setprop
if "%~4"=="toybox" goto :raised
if "%~4"=="settings" goto :setting
if "%~4"=="monkey" goto :monkey
if "%~4"=="wm" goto :wm
exit /b 93

:armed
rem The plant: one command carrying the payload. The stand-in only needs to
rem know that the setting is armed; the payload itself belongs to the program.
>"state\armed" echo 1
exit /b 0

:identity
if exist "state\authorized" (
  echo uid=2000^(shell^) gid=2000^(shell^) context=u:r:shell:s0
  exit /b 0
)
echo Please enter password
exit /b 1

:authorize
type nul >"state\authorized"
echo PASSWORD IS RIGHT
exit /b 1

:pm
if "%~5"=="path" (
  if not exist "installed\%~6.apk" exit /b 97
  echo package:/data/app/%~6/base.apk
  if exist "installed\%~6.splits" type "installed\%~6.splits"
  exit /b 0
)
if not "%~5"=="list" exit /b 94
if "%~6"=="users" goto :profiles
if not "%~6"=="packages" exit /b 94
if "%~7"=="--user" exit /b 0
if "%~7"=="-u" goto :profilePackages
if not "%~7"=="--show-versioncode" exit /b 94
if not "%~8"=="--user" exit /b 94
if not "%~9"=="0" exit /b 95
set "packages=installed"
shift
if "%~9"=="-s" goto :systemPackages
if "%~9"=="-u" goto :ownerKnownPackages
set "filter=%~9"
goto :readPackages

:systemPackages
shift
if not "%~9"=="-u" exit /b 94
shift
if not "%~9"=="-a" exit /b 94
set "packages=system"
set "filter="
goto :readPackages

:ownerKnownPackages
shift
set "filter=%~9"
set "packages=owner-known"

:readPackages
setlocal EnableDelayedExpansion
for %%f in ("!packages!\*.apk") do (
  set /p version=<"%%f"
  set "name=%%~nf"
  if not defined filter (
    echo package:!name! versionCode:!version!
  ) else if not "!name:%filter%=!"=="!name!" (
    echo package:!name! versionCode:!version!
  )
)
if exist "state\transport-after-inventory" (
  type "state\transport-after-inventory" >"state\transport"
  del "state\transport-after-inventory"
)
exit /b 0

:profiles
if exist "state\profiles" (
  type "state\profiles"
) else (
  echo Users:
  echo UserInfo{0:Owner:c13} running
)
exit /b 0

:profilePackages
if not "%~8"=="--user" exit /b 94
set "profile=%~9"
shift
if not exist "state\profile-%profile%-%~9" exit /b 94
type "state\profile-%profile%-%~9"
exit /b 0

:user
if "%~5"=="start" (
  echo Starting: Intent { act=android.settings.SETTINGS }
  echo Status: ok
  exit /b 0
)
if exist "state\user" (
  type "state\user"
) else (
  echo 0
)
exit /b 0

:monkey
rem The trigger that makes zygote read the planted setting.
>"state\monkey-started" echo 1
exit /b 0

:wm
if not "%~5"=="density" exit /b 94
echo Physical density: 480
exit /b 0

:setprop
rem The recipe ends with a framework restart. The stand-in has no
rem framework to restart: it records that it was asked and answers as
rem `setprop` does, which is silence and exit code zero.
if not "%~5"=="ctl.restart" exit /b 97
if not "%~6"=="zygote" exit /b 97
>"state\zygote-restarted" echo 1
exit /b 0

:getprop
if "%~5"=="ro.build.version.sdk" goto :sdk
if "%~5"=="ro.product.cpu.abilist" (
  echo arm64-v8a,armeabi-v7a,armeabi
  exit /b 0
)
if "%~5"=="ro.product.cpu.abi" (
  echo arm64-v8a
  exit /b 0
)
if "%~5"=="ro.sf.lcd_density" (
  echo 480
  exit /b 0
)
if not "%~5"=="@@PROPERTY@@" exit /b 99
if exist "state\policy-error-once" (
  del "state\policy-error-once"
  echo Policy read failed 1>&2
  exit /b 1
)
if exist "state\policy-once" (
  type "state\policy-once"
  del "state\policy-once"
  exit /b 0
)
if exist "state\policy" type "state\policy"
if exist "state\transport-after-policy" (
  type "state\transport-after-policy" >"state\transport"
  del "state\transport-after-policy"
)
exit /b 0

:sdk
if exist "state\sdk" (
  type "state\sdk"
) else (
  echo 30
)
exit /b 0

:setting
if not "%~7"=="@@SETTING@@" exit /b 98
if "%~5"=="put" (
  >"state\armed" echo 1
  exit /b 0
)
if "%~5"=="delete" (
  rem `state\prepare-armed` makes the deletion a no-op, which is
  rem the residue the card has to report.
  if not exist "state\prepare-armed" del /q "state\armed" 2>nul
  exit /b 0
)
if "%~5"=="get" (
  if exist "state\armed" (
    if exist "state\armed-value" (
      type "state\armed-value"
    ) else (
      echo a-payload
    )
  ) else (
    echo null
  )
  exit /b 0
)
exit /b 98

:raised
rem The transport can change under the pass: the fixture is consumed
rem here, so the proof after the pass is the one that notices.
if exist "state\transport-after-script" (
  type "state\transport-after-script" >"state\transport"
  del "state\transport-after-script"
)
rem The raised shell: one connection, and the program feeds its stdin with
rem `id`, the property, the read-back and `exit`. `state\prepare-blocked` is a
rem listener that never answers, `state\prepare-failed` a shell that refused.
if not "%~5"=="nc" exit /b 96
if exist "state\prepare-refused-once" (
  del "state\prepare-refused-once"
  echo nc: connect: Connection refused 1>&2
  exit /b 1
)
if exist "state\prepare-blocked" (
  echo note=the system shell on port 4321 did not answer
  exit /b 0
)
if exist "state\prepare-failed" (
  echo note=the system shell on port 4321 failed to switch the policy
  exit /b 1
)
>"state\policy" echo false
echo uid=1000^(system^)
exit /b 0

:installMultiple
if not exist "state\authorized" exit /b 96
>>"state\multiple-debug.txt" echo %*
set "policy="
set "extra="
<"state\policy" (
  set /p "policy="
  set /p "extra="
)
if not "%policy%"=="false" exit /b 96
if defined extra exit /b 96
if exist "state\user" (
  set /p activeUser=<"state\user"
  if errorlevel 1 exit /b 96
)
if defined activeUser if not "%activeUser%"=="0" exit /b 96
if not "%~4"=="--streaming" exit /b 97
if not "%~5"=="-r" exit /b 97
if not "%~6"=="-g" exit /b 97
if not "%~7"=="--user" exit /b 97
if not "%~8"=="0" exit /b 97
if not "%~9"=="--pkg" exit /b 97
shift
set "expectedPackage=%~9"
if not defined expectedPackage exit /b 97
shift
set "apk=%~9"
if not exist "%apk%" exit /b 97
>>"state\multiple-debug.txt" echo package=%expectedPackage% base=%apk%
shift
>"installed\%expectedPackage%.splits" break
:multipleSplits
if "%~9"=="" goto multipleSplitsDone
for %%f in ("%~9") do >>"installed\%expectedPackage%.splits" echo package:/data/app/%expectedPackage%/%%~nxf
shift
goto multipleSplits
:multipleSplitsDone
if exist "state\install-answer" (
  type "state\install-answer"
  if exist "state\install-stderr" type "state\install-stderr" >&2
  if exist "state\install-zero-exit" exit /b 0
  exit /b 98
)
for /d %%p in ("fixtures\*") do if "%%~nxp"=="%expectedPackage%" (
  for %%f in ("%%p\*.apk") do (
    fc /b "%apk%" "%%f" >nul && (
      >"installed\%%~nxp.apk" echo %%~nf
      echo Performing Streamed Install
      echo Success
      exit /b 0
    )
  )
)
del "installed\%expectedPackage%.splits" 2>nul
echo Failure [INSTALL_FAILED_INVALID_APK]
exit /b 98

:install
if not exist "state\authorized" exit /b 96
set "policy="
set "extra="
<"state\policy" (
  set /p "policy="
  set /p "extra="
)
if not "%policy%"=="false" exit /b 96
if defined extra exit /b 96
if exist "state\user" (
  set /p activeUser=<"state\user"
  if errorlevel 1 exit /b 96
)
if defined activeUser if not "%activeUser%"=="0" exit /b 96
if not "%~4"=="--streaming" exit /b 97
if not "%~5"=="-r" exit /b 97
if not "%~6"=="-g" exit /b 97
if not "%~7"=="--user" exit /b 97
if not "%~8"=="0" exit /b 97
if not "%~9"=="--pkg" exit /b 97
shift
set "expectedPackage=%~9"
if not defined expectedPackage exit /b 97
shift
set "apk=%~9"
if not exist "%apk%" exit /b 97
shift
if not "%~9"=="" exit /b 97
if exist "state\install-answer" (
  type "state\install-answer"
  if exist "state\install-stderr" type "state\install-stderr" >&2
  if exist "state\install-zero-exit" exit /b 0
  exit /b 98
)
for /d %%p in ("fixtures\*") do if "%%~nxp"=="%expectedPackage%" (
  for %%f in ("%%p\*.apk") do (
    fc /b "%apk%" "%%f" >nul && (
      >"installed\%%~nxp.apk" echo %%~nf
      if exist "state\policy-after-install" (
        type "state\policy-after-install" >"state\policy"
        del "state\policy-after-install"
      )
      if exist "state\transport-after-install" (
        type "state\transport-after-install" >"state\transport"
        del "state\transport-after-install"
      )
      if exist "state\change-transport-on-verification" (
        type "state\change-transport-on-verification" >"state\transport-after-inventory"
        del "state\change-transport-on-verification"
      )
      if exist "state\install-lose-ack" (
        del "state\install-lose-ack"
        echo error: connection closed >&2
        exit /b 99
      )
      echo Performing Streamed Install
      echo Success
      if exist "state\install-timeout" (
        del "state\install-timeout"
        cd /d "%SystemRoot%"
        "%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "Start-Sleep -Seconds 2"
      )
      exit /b 0
    )
  )
)
echo Failure [INSTALL_FAILED_INVALID_APK]
exit /b 98
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A fixture path that carries spaces must not split the batch command:
    /// the pushed copy lands whole, and a head unit that holds it answers
    /// `pm install` the way the package manager does.
    #[test]
    fn exclamation_marks_in_fixture_paths_and_arguments_are_preserved() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("mazda-adb-{}-!fixture", std::process::id()));
        let head = Head::create_at(dir, "type answer.txt")?;
        head.write("answer.txt", b"fixture answer\r\n")?;

        let output = head.adb().checked_command(
            &["sample!argument"],
            Duration::from_secs(4),
            &mut |_| {},
        )?;

        assert_eq!(output.trim(), "fixture answer");
        assert!(head.calls().contains("sample!argument"));
        Ok(())
    }
}
