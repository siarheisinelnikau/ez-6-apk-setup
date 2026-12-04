//! A head unit made of a batch file.
//!
//! `Head` is written into a folder of its own and answers the command lines
//! the installer sends, so the live workflow can be walked through without a
//! car: the same stand-in the tests put in place of `adb` is what
//! `--emulated-head-unit` starts. The folder is the head unit's memory —
//! whether the shell was authorized, whether the installer was unlocked,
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
    /// A head unit as it comes to the shop: the installer is locked and none
    /// of the applications the installer knows about are installed, but it is
    /// not empty — a real head unit always answers `pm list packages` with
    /// the software it was built with, and one that answers with nothing is
    /// treated as a shell that never authorized.
    pub fn fresh() -> Result<Self> {
        let script = SCRIPT
            .replace("@@SERIAL@@", SERIAL)
            .replace("@@PROPERTY@@", crate::unlock::PROPERTY)
            .replace("@@PROPERTY_ON@@", "true")
            .replace("@@PROPERTY_OFF@@", crate::unlock::PROPERTY_OFF)
            .replace("@@SETTING@@", crate::unlock::SETTING);
        let head = Self::create(&script)?;
        for folder in ["state", "pushed", "installed"] {
            fs::create_dir(head.dir.join(folder)).context("Prepare the emulated head unit")?;
        }
        for (package, version) in [("com.mazda.vehicle", "1"), ("com.mazda.settings", "31")] {
            fs::write(
                head.dir.join("installed").join(format!("{package}.apk")),
                format!("{version}\r\n"),
            )
            .context("Install the head unit's own software")?;
        }
        Ok(head)
    }

    /// The `adb` the installer should talk to.
    pub fn adb(&self) -> Adb {
        Adb {
            path: self.dir.join("adb.bat"),
        }
    }

    /// A head unit whose answers are the given batch script, for the tests
    /// that need one specific answer and nothing else.
    #[cfg(test)]
    pub(crate) fn scripted(script: &str) -> Result<Self> {
        Self::create(script)
    }

    /// A head unit that answers every shell command with the given text,
    /// for the tests that need one specific answer and nothing else.
    #[cfg(test)]
    pub(crate) fn answering(response: &str) -> Result<Self> {
        let head =
            Self::scripted("if \"%~4\"==\"am\" (\n  echo 0\n  exit /b 0\n)\ntype answer.txt")?;
        fs::write(head.dir.join("answer.txt"), response.replace('\n', "\r\n"))?;
        Ok(head)
    }

    /// Every command line the head unit was handed, one per call.
    #[cfg(test)]
    pub(crate) fn calls(&self) -> String {
        fs::read_to_string(self.dir.join("calls.txt")).unwrap_or_default()
    }

    /// Puts a file where a scripted answer can reach it, for answers too
    /// large to write inside a command line.
    #[cfg(test)]
    pub(crate) fn write(&self, name: &str, contents: &[u8]) -> Result<()> {
        fs::write(self.dir.join(name), contents).context("Write to the emulated head unit")
    }

    /// The files the emulated head unit holds in a folder, for the tests that
    /// read its memory rather than its command lines.
    #[cfg(test)]
    pub(crate) fn folder(&self, name: &str) -> Vec<String> {
        fs::read_dir(self.dir.join(name))
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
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

/// The head unit as a batch file. Arguments arrive in the order the installer
/// builds them: `-s <serial> shell <command…>`, or `-s <serial> push <local>
/// <remote>`. The `state`, `pushed` and `installed` folders are what the head
/// unit remembers between commands, which is the only way to tell a head unit
/// that was already authorized from one that was not.
const SCRIPT: &str = r#"
if "%~1"=="devices" goto :devices
if "%~1"=="-s" goto :targeted
echo unsupported: %*
exit /b 90

:devices
echo List of devices attached
echo @@SERIAL@@ device product:j90a model:MZ680 transport_id:1
exit /b 0

:targeted
if not "%~2"=="@@SERIAL@@" exit /b 91
if "%~3"=="push" goto :push
if not "%~3"=="shell" exit /b 92
if "%~4"=="id" goto :identity
if "%~4"=="password" goto :authorize
if "%~4"=="pm" goto :pm
if "%~4"=="am" goto :user
if "%~4"=="chmod" exit /b 0
if "%~4"=="rm" goto :cleanup
if "%~4"=="logcat" goto :logcat
if "%~4"=="getprop" goto :getprop
if "%~4"=="settings" goto :setting
if "%~4"=="setprop" exit /b 0
if "%~4"=="sh" goto :unlock
echo unsupported: %*
exit /b 93

:identity
if exist "state\authorized" (
  echo uid=2000^(shell^) gid=1000^(shell^) context=u:r:shell:s0
  exit /b 0
)
echo Please enter password
exit /b 1

:authorize
type nul >"state\authorized"
echo PASSWORD IS RIGHT
exit /b 1

:pm
if "%~5"=="list" (
  if not "%~8"=="--user" exit /b 94
  if not "%~9"=="current" exit /b 95
  setlocal EnableDelayedExpansion
  for %%f in ("installed\*.apk") do (
    set /p version=<"%%f"
    echo package:%%~nf versionCode:!version!
  )
  exit /b 0
)
if "%~5"=="install" goto :install
echo unsupported: pm %*
exit /b 94

:user
if "%~5"=="start" (
  echo Starting: Intent { act=android.settings.SETTINGS }
  echo Status: ok
  exit /b 0
)
echo 0
exit /b 0

:getprop
if not "%~5"=="@@PROPERTY@@" exit /b 99
if exist "state\unlocked" (
  echo @@PROPERTY_OFF@@
) else (
  echo @@PROPERTY_ON@@
)
exit /b 0

:setting
if not "%~7"=="@@SETTING@@" exit /b 98
if exist "state\armed" (
  echo a-payload
) else (
  echo null
)
exit /b 0

:unlock
rem A head unit that runs the unlock script answers with the property it then
rem reads, and leaves the setting disarmed: the script cleans up behind itself.
dir /b "pushed\*.sh" >nul 2>&1
if errorlevel 1 exit /b 97
type nul >"state\unlocked"
if exist "state\armed" del /q "state\armed"
echo prop=@@PROPERTY_OFF@@
echo setting=null
exit /b 0

:push
rem A pushed file whose name holds a space arrives quoted: the quoted `for`
rem keeps the file name whole, so the pushed copy lands under it.
if not exist "%~4" exit /b 96
for %%f in ("%~5") do type nul >"pushed\%%~nxf"
exit /b 0

:install
rem A `pm install -r -g <apk>`: the transferred copy must be on the head
rem unit, and the head unit then reports the package manager's own verdict.
rem The expected version rides in the file name (`<package>-<version>.apk`);
rem a package name carries no hyphen, so the last hyphen separates it, and
rem the installed record keeps the clean package name. The command carries no
rem expected version — `pm install` takes none — the file name is the only
rem carrier. The file name is read back through `for`, which strips the quotes
rem of the command line: a batch parameter with a space in it would split `if`.
setlocal EnableDelayedExpansion
for %%f in ("%~8") do set "fn=%%~nf"
set "pkg=!fn!"
set "ver=1"
for /f "tokens=1 delims=-" %%p in ("!fn!") do set "pkg=%%p"
for /f "tokens=2 delims=-" %%v in ("!fn!") do set "ver=%%v"
if not exist "pushed\!fn!.apk" (
  echo Failure [INSTALL_FAILED_INTERNAL_ERROR]
  exit /b 98
)
>"installed\!pkg!.apk" echo !ver!
echo Performing Streamed Install
echo Success
exit /b 0

:logcat
type nul >"state\logcat"
exit /b 0

:cleanup
rem The argument arrives quoted; `for` strips the quotes, so the copy the
rem workflow asked to delete is the one this deletes.
for %%f in ("%~6") do del /q "pushed\%%~nxf" 2>nul
exit /b 0
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A fixture path that carries spaces must not split the batch command:
    /// the pushed copy lands whole, and a head unit that holds it answers
    /// `pm install` the way the package manager does.
    #[test]
    fn a_pushed_file_with_a_space_in_its_name_installs_cleanly() -> Result<()> {
        let head = Head::fresh()?;
        let spaced = std::env::temp_dir().join(format!(
            "mazda-adb-{}-fixture name with spaces.apk",
            std::process::id()
        ));
        fs::write(&spaced, b"fixture")?;
        let mut log = Vec::new();
        head.adb().push_file("EMULATOR", &spaced, "/data/local/tmp/x.apk", &mut |line| log.push(line))?;
        assert!(
            head.folder("pushed").contains(&"x.apk".to_owned()),
            "pushed: {:?}\nlog: {log:?}",
            head.folder("pushed")
        );
        let answer = head.adb().shell(
            "EMULATOR",
            &["pm", "install", "-r", "-g", "/data/local/tmp/x.apk"],
            "",
            std::time::Duration::from_secs(10),
            &mut |line| log.push(line),
        )?;
        assert!(
            head.folder("pushed").contains(&"x.apk".to_owned()),
            "pushed before the install: {:?}\nlog: {log:?}",
            head.folder("pushed")
        );
        let stdout = String::from_utf8_lossy(&answer.stdout);
        assert!(
            stdout.contains("Success"),
            "stdout: {stdout}\ncalls:\n{}",
            head.calls()
        );
        let _ = fs::remove_file(&spaced);
        Ok(())
    }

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
