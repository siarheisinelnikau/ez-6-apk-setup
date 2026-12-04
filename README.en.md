# EZ‑6 APK Setup, Language & Time Zone

[Русская версия](README.md)

![Startup screen with a Mazda EZ‑6 and a laptop](docs/screenshots/startup.png)

![Home screen with connection checks, an APK list, and the command log](docs/screenshots/main.png)

Open **Preferences** and clear **Show splash screen on launch** to go straight to the workspace. Launching the application again brings the existing window forward.

*The screenshots use sample connection and file data.*

## What the app does

> **Disclaimer.** The utility touches the firmware as little as possible: APK files are installed into `/data` with the built-in `PackageInstaller`, and the system partitions, the bootloader, and the head unit settings stay untouched. Even so, the author accepts no responsibility for any consequences of using this software — including firmware faults, data loss, or unexpected head unit behaviour. Use it at your own risk.

The main use for this Windows utility is installing third-party APKs on the Mazda EZ‑6 head unit. The workflow was tested on firmware `V1.2.18.58`. The app checks the USB connection, reads the APK manifests and compares them with the installed packages, deploys the installer helper to the head unit, transfers the selected APKs, and installs them with the built-in `PackageInstaller`. It also opens Android Settings on the car's screen. The command log on the right shows the commands and the head unit's responses; the animated demo walks through the same stages with sample data.

**Language and time zone.** Select **Language, time zone** in the app, then choose the language and time zone in the head unit's built-in Android Settings. An authorized ADB connection is enough. Changing these settings requires no firmware flashing, APK transfer, or restart.

**APK files.** Choose the files on your PC. The app reads their manifests and shows which packages already match the requested version, which have a different version, and which are missing. The additional installation steps depend on the head unit firmware: the demo illustrates them with sample data, and the full manual workflow is described below in **Manual steps without EZ‑6 APK Setup**.

## Requirements

- A Windows x64 PC or laptop.
- A USB‑A to USB‑A diagnostic data cable.
- The service code issued for your head unit, which you enter in the head unit's service menu. From the last four VIN digits the app shows a calculated code for yesterday, today, and tomorrow on the head unit's clock (UTC+8); clicking a code copies it. Set the prefix and the code length of your firmware in **Preferences**: an empty prefix and 8 characters for the EZ-6 before OS 3.0, `C385` or `C385_MCA` and 12 characters for OS 3.1 and newer. The formula and worked examples are in the Russian setup guide. See [USB Device mode](docs/DEVICE_MODE.md).

Run the standalone EXE. It includes `adb.exe`, `AdbWinApi.dll`, and `AdbWinUsbApi.dll`. The app extracts them to its directory under `%LOCALAPPDATA%` when it first needs ADB.

## Using the app

1. Enter the last four VIN digits. A saved VIN completes this step. The calculated service codes for yesterday, today, and tomorrow on the head unit's clock appear beside them.
2. Connect the PC using the diagnostic cable and switch USB from **Host** to **Device** in the head unit's service menu, entering your issued service code if prompted. The app starts its bundled ADB and waits for one device with the `device` status. You can cancel the wait and retry. The ADB shell password is stored in preferences (the default is `*2@#Shell`) and is supplied by the app for head unit commands; if a command still answers `Please enter password` after a reboot, enter the password manually once — the authorization holds until the next reboot.
3. Select **Language, time zone** and make your changes on the head unit screen.
4. To compare versions, choose **Add APKs…** and open **Maintenance steps**. The app reads APK manifests on the PC, confirms the same head unit is connected, and compares package names and version codes. Matching versions are marked as already installed. When something needs to be installed or updated, press **Install**: the app checks the installer helper, transfers the APKs, installs them, and compares the versions again.

## Manual steps without EZ‑6 APK Setup

The steps below use the head unit screen and PowerShell with `adb` available. Replace `SERIAL` with the serial number in the first column of `adb devices -l`.

1. **Connect the PC to the head unit.** In the head unit's service menu, switch USB from **Host** to **Device**. Enter the issued service code if prompted. See [USB Device mode](docs/DEVICE_MODE.md).
2. **Check ADB on the PC.** The command should print the client version.

   ```powershell
   adb version
   ```

3. **Check that the head unit is available.** Find the head unit in the list and confirm its status is `device`. Check the connection for `offline` and wait for head unit authorization for `unauthorized`, then run the command again.

   ```powershell
   adb devices -l
   ```

4. **Check the shell authorization.** The command should answer `uid=2000(shell)`. Before a head unit reboot no password is needed, but after every reboot the shell asks for one — enter it and check the authorization again. A `PASSWORD IS RIGHT` response means success; exit code 1 from this command is normal.

   ```powershell
   adb shell id                      # expecting uid=2000(shell)
   adb shell password '*2@#Shell'    # after a head unit reboot
   ```

5. **Open the language and time zone settings.** The command opens the built-in Android Settings. After a `Status: ok` response, choose the language and time zone on the head unit screen.

   ```powershell
   adb -s SERIAL shell am start -W -a android.settings.SETTINGS
   ```

6. **Compare versions before installation.** Use an APK viewer on the PC to read the package name and `versionCode` in the APK manifest. List the packages for the current Android user and look up the package name. A matching `versionCode` means the requested version is already installed.

   ```powershell
   adb -s SERIAL shell pm list packages --show-versioncode --user current
   ```

### Why a plain installation fails

On the tested firmware, `adb install` and `pm install` are rejected by the custom PackageManagerService:

```
E/PackageManager: not support adb install <package name>
Failure [INSTALL_FAILED_INTERNAL_ERROR]
```

The install service reads three settings at every start:

- the whitelist of packages allowed to install over ADB — the `ro.config.adb_install_package` sysprop;
- the list of allowed installers — the `ro.config.default_app_installer` sysprop.

`adb install` and `pm install` always mark the session with the `INSTALL_FROM_ADB` flag, so the installation is rejected. The built-in installers are disabled in the head unit UI, and `ro.*` properties cannot be changed from the shell.

### Unlocking the installer

The third of those three values is `sys.config.app_install_disabled`. While it reads `true`, the install service checks both the whitelist and the allowed installer; while it reads `false`, it checks neither. So setting it to `false` is what stops `adb install` from being rejected.

The difficulty is that the property belongs to the system: an ordinary `adb shell` (`uid=2000`, `u:r:shell:s0`) is refused by SELinux. The way in is the setting the firmware itself carries, `hidden_api_blacklist_exemptions` — the system server hands its value to zygote, and zygote reads the argument list that follows it. Planting a payload there raises a **separate** process as `uid=1000` and `u:r:system_app:s0`, listening on local port 4321: a shell that may write the property.

The "Prepare the installer" stage does exactly this, and does three things an earlier version had to learn:

- the payload only starts a listener (`toybox nc … -L`) with `--runtime-flags=2049`, the values the firmware's own tool uses. Larger flags were tried first: zygote handed AMS a pid nobody asked for, and a restart left the screen black.
- the payload **runs nothing** in place of the application it triggered — no `exec`, no boot script — so there is nothing for it to break at every start.
- the cleanup happens inside the script and is verified: the setting is deleted, read back, and deleted again when the read-back disagrees. A payload left armed is replayed by zygote at every start, which is how the head unit once came up with a black screen and no ADB.

After the script, the property is read back by its **own** `getprop` command rather than believed from what the script printed: a script that died halfway still prints whatever it reached. A disagreement between the script's answer and the head unit's lands in the log as a line of its own.

**Nothing restarts on its own.** Applying the property takes a framework restart (`ctl.restart zygote`), which sends USB back to Host on this head unit. So it is asked for only once an installation has been refused while the property already reads `false` — which means the install service is still running on the value it read at its own startup. After the restart, restore USB Device and run the stage again.

### The InstallHelper utility: where to get it and where to upload it

The bundled `InstallHelper` uses Android's `PackageInstaller` API and polls the package manager for the requested version. The Windows app checks the active Android user before starting the helper and reads back the installed package versions separately. Installation depends on the head unit's firmware and policy.

The utility is already on the head unit. Check it:

```powershell
adb shell ls -l /data/local/tmp/InstallHelper.dex
```

To rebuild the bundled file, run `scripts/build-helper.ps1`: it compiles `docs/InstallHelper.java` and writes the result straight to `app/Assets/helper/InstallHelper.dex`. A JDK and an Android SDK with Build-Tools and at least one `platforms\android-NN` are required — compiling needs `android.jar`. The script finds the SDK itself; the versions can be named explicitly:

```powershell
./scripts/build-helper.ps1
./scripts/build-helper.ps1 -BuildTools 35.0.0 -Platform android-35
```

A manual build does the same thing by hand. `d8` lives in `build-tools\<version>` and is usually not on `PATH`, and `--output` takes a directory that already exists. Every class `javac` produces has to be passed — today that is a single `InstallHelper.class`, but anonymous classes such as `InstallHelper$1.class` must not be dropped, so the command below takes everything in `classes`:

```powershell
$sdk = 'C:\Android\Sdk'; $jar = "$sdk\platforms\android-35\android.jar"
javac --release 8 -Xlint:-options -cp $jar -d classes docs\InstallHelper.java
New-Item -ItemType Directory dex | Out-Null
& "$sdk\build-tools\35.0.0\d8.bat" --release --lib $jar --min-api 29 --output dex (Get-ChildItem classes -Filter *.class -Recurse).FullName
Copy-Item dex\classes.dex app\Assets\helper\InstallHelper.dex
```

The bundled dex was built with Build-Tools 35.0.0. A newer `d8` produces an equivalent file that is not byte-identical, so compare a rebuild against what the repository holds with `-BuildTools 35.0.0`.

Uploading the dex to the head unit by hand is only needed to test it on the firmware before it is built into the EXE:

```powershell
adb push app\Assets\helper\InstallHelper.dex /data/local/tmp/InstallHelper.dex
adb shell chmod 644 /data/local/tmp/InstallHelper.dex
```

Upload both the utility and the APKs to `/data/local/tmp` on the head unit only. The install service cannot read files from `/sdcard`: SELinux keeps `system_server` away from shared storage, and the installation fails with `System server has no access to read file context u:object_r:fuse:s0`.

### Preparing APKs

1. **Learn the package name and version.** Run `aapt dump badging app.apk` on the PC (the tool ships with the Android SDK Build-Tools) or open the APK in a viewer. The package name and `versionCode` are needed for comparison.
2. **Compare with the installed version.**

   ```powershell
   adb shell 'dumpsys package <package> | grep versionName'
   ```

   A matching or newer version needs no installation. Downgrades are not supported: uninstall the app first (`adb shell pm uninstall --user 0 <package>`) and only then install it again.
3. **Upload the APK to the head unit** and compare the size with the source file. Use a Latin file name without spaces; the workflow expects a single APK — split App Bundle files are not supported.

   ```powershell
   adb push app.apk /data/local/tmp/app.apk
   adb shell ls -l /data/local/tmp/app.apk
   ```

### Installation and verification

```powershell
adb shell 'CLASSPATH=/data/local/tmp/InstallHelper.dex app_process /system/bin InstallHelper /data/local/tmp/app.apk <package> <versionCode>'
```

The helper prints `session=…` when it starts a session and the legacy marker `committed=…` when it observes the requested version. These lines identify the session and report the observed version. Android's result for that specific session remains unconfirmed. To verify the installed package independently:

```powershell
adb shell 'pm list packages -3'
adb shell 'dumpsys package <package> | grep -E "versionName|User 0:"'
adb logcat -d -v time | Select-String -Pattern 'Integrity check passed|PACKAGE_ADDED|not support|INSTALL_FAILED'
```

The app must appear among third-party packages (`pm list packages -3`) with the expected version, and the log must show `PACKAGE_ADDED` without `INSTALL_FAILED`. Installing over an existing version updates the app and keeps its data.

### Firmware specifics

Before touching the shell, the app checks that the selected head unit is still attached, so a device that stopped being connected receives no command at all. Nothing requires particular `product:` or `model:` values in ADB — any authorized device is used.

The package whitelist and the allowed installers are baked into the firmware (the `ro.config.adb_install_package` and `ro.config.default_app_installer` sysprops) — we never populate or change them, and a reboot does not touch them either.

The helper can attempt first-time installs and updates during an authorized ADB session. The firmware makes the admission decision for each installation:

- **Updates** can be rejected for reasons such as a signature mismatch or a downgrade.
- **First-time installs** can be declined by the firmware policy (`not support adb install <package>`). The Windows log shows the helper's report and any available package diagnostics.

The shell password after a head unit reboot is entered by the app automatically (stored in preferences, **ADB shell password**); change it there if needed.

### Uninstalling apps

Installation is blocked by the custom service; uninstalling works the usual way — through `pm uninstall`.

1. **Find the exact package name.** The command below lists third-party apps; append `| grep <part of the name>` to search the list.

   ```powershell
   adb shell 'pm list packages -3'
   ```

2. **Uninstall the app.** Without `-k` the data is removed too; with `-k` only the APK is removed and the data is kept (useful when you plan to install the same app again).

   ```powershell
   adb shell pm uninstall --user 0 <package>      # remove with the data
   adb shell pm uninstall -k --user 0 <package>   # remove the APK, keep the data
   ```

3. **Verify the result.** The package must disappear from the list, and its icon from the head unit screen.

   ```powershell
   adb shell 'pm list packages -3 | grep <package>'   # empty output means removed
   ```

Notes:

- Downgrades are not supported: before installing an older APK, uninstall the app first (see **Preparing APKs**).
- `pm uninstall --user 0` only disables system apps — they come back after a reboot.
- If uninstall fails with `Cannot uninstall a package with a device owner` or `ATTR_BLOCK_UNINSTALL`, check the reason: `adb shell dumpsys package <package> | grep -i block`. There is no `cmd package set-block-uninstall` command in this firmware.
- Temporary APK copies in `/data/local/tmp` can be cleaned with `adb shell rm /data/local/tmp/app.apk`.

### Common errors

| Symptom | Cause | Solution |
|---|---|---|
| `adb devices` list is empty | The head unit is in USB Host mode or has rebooted | 7–10 taps on the clock → service PIN → USB Device |
| `Please enter password` | The shell is asking after a reboot | `adb shell password '*2@#Shell'` |
| `not support adb install <package>` | The firmware blocks this package or installation method | Use a package and installation method approved by the firmware |
| `System server has no access to read file … fuse` | The APK is in `/sdcard` | Move it to `/data/local/tmp` |
| `INSTALL_FAILED_VERSION_DOWNGRADE` | The APK is older than the installed version | Uninstall the app, then install again |
| `session=…` printed but no package | The package name or `versionCode` passed to the utility is wrong — that is what it waits for | Re-check the values from `aapt dump badging`, retry |
| `failed=…` | The helper could not stage the APK, or Android closed the session without the requested version | Read the helper response and the head unit log |
| `unconfirmed=…` | The requested version had not appeared by the end of the wait | Check installed versions before retrying |
| Service PIN rejected | The code is tied to the head unit's date | Enter the code for the current date |

The shell password is stored as plain text in `%LOCALAPPDATA%\MazdaEZ6Installer\settings.json`.

## Demo and command log

The demo animates preparation, restart, reconnection, APK transfer, installation, and verification. The restart and reconnection steps mirror the first installation of a new package: after the head unit reboots, USB returns to Host mode and the connection is restored. Each step can show a success, a failure, or a retry using sample data.

```powershell
.\EZ6APKSetup-vVERSION.exe --demo en graphite
```

To walk the real installation steps without a head unit, start the installer against an emulated one. It answers the commands of the installation workflow — shell authorization, checking and uploading the installer helper, transferring an APK, installing it, and reading the versions back — and reports the commands it was never taught, such as removing applications, in the command log.

```powershell
.\EZ6APKSetup-vVERSION.exe --emulated-head-unit
```

![Maintenance steps and command log](docs/screenshots/progress.png)

**Copy** sends the contents of the command log to the clipboard. Clearing the log requires confirmation.

## Program updates

The app checks the repository that built it. Before offering an update, it verifies the signature over the version, executable name, and SHA-256 checksum against the publisher key built into the EXE. The downloaded executable must match that verified checksum. The previous executable is kept until the new version confirms startup, so it can be restored if startup fails.

If the update check fails, see the `Update check: …` entry in the command log. A build without `MAZDA_EZ6_UPDATE_KEY` labels the update source as unconfigured. For manual updates, download the EXE from the release page and replace the current one. Settings and logs are stored in `%LOCALAPPDATA%\MazdaEZ6Installer\`.

## Build and release

Use Rust 1.88 or newer, PowerShell 7, and the Windows MSVC toolchain; `rust-toolchain.toml` pins the version CI builds and lints with, and rustup installs it with `rustup toolchain install`. The first step downloads a pinned ADB version, verifies the archive's SHA‑256 checksum, and prepares the files to embed in the EXE.

```powershell
./scripts/prepare-adb.ps1
cargo test --manifest-path app/Cargo.toml --locked
cargo build --manifest-path app/Cargo.toml --release --locked
```

Build with `--features dev-tools` to use `--screenshot <png> <screen>` and `--render-diagnostics <json> [--no-splash]`. Release builds omit both tools.

GitHub Actions runs the tests and builds `EZ6APKSetup-vVERSION.exe` with a SHA-256 checksum. The tests verify the recorded hashes of the helper source and bundled DEX before packaging. A tag matching the version in `Cargo.toml` creates a draft release. The updater uses the repository that built the executable. Set the Actions variable `MAZDA_EZ6_RELEASE_REPOSITORY` to override it, or set the same environment variable at build time for a local build. Use `owner/repository` format.

For private releases, launch the application with `MAZDA_EZ6_RELEASE_TOKEN` in its process environment. Use a fine-grained GitHub token restricted to the release repository with read-only **Contents** permission. The token is read at runtime. Public release repositories support anonymous checks and downloads.

The updater installs only a release signed with the publisher's key: the SHA-256 checksum next to the EXE only proves that the download is intact. Create the key pair once and keep the private key file offline:

```powershell
./scripts/new-update-key.ps1 -PrivateKeyPath D:\keys\ez6-update.key
```

Put the printed public key into the Actions variable `MAZDA_EZ6_UPDATE_KEY` (it is built into the EXE), and the contents of the key file into the Actions secret `MAZDA_EZ6_UPDATE_SIGNING_KEY`. A tag build then signs the EXE with `scripts/sign-update.ps1` and publishes `EZ6APKSetup-vVERSION.exe.sig` next to it; without the variable and the secret the tag build fails. A build without `MAZDA_EZ6_UPDATE_KEY` reports the update source as unconfigured and offers no updates.

## Apps for the head unit

- [YouTube Web](https://github.com/siarheisinelnikau/youtube-web/releases/latest) — YouTube in WebView.
- [Voyah Radio](https://github.com/siarheisinelnikau/voyah-radio/releases/latest) — internet radio. For Mazda EZ‑6, choose `MazdaEZ6Radio-*.apk`.
- [Voyah Music](https://github.com/siarheisinelnikau/voyah-music/releases/latest) — music player. For Mazda EZ‑6, choose `MazdaEZ6Music-*.apk`.
