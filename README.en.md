# EZ‑6 APK Setup

[Русская версия](README.md)

This Windows app installs APKs on the Mazda EZ‑6 head unit and opens its language and time zone settings. APK installation was tested on firmware `V1.2.18.58`.

**Use at your own risk.**

## How to use

1. Run `EZ6APKSetup-vVERSION.exe` on a Windows x64 PC.
2. Enter the last four digits of your VIN. Connect the PC to the head unit with a USB‑A to USB‑A diagnostic data cable with the power line disconnected. Enable [USB Device mode](docs/DEVICE_MODE.md) and wait for the app to connect.
3. To install apps, select **Add APKs…**, choose the files, and open **Maintenance steps…**. Review the list and select **Install**.
4. To change the language or time zone, select **Language, time zone** and make your changes on the head unit screen.

![Main screen with connection status, APK list, and command log](docs/screenshots/main.png)

![Maintenance steps and command log](docs/screenshots/progress.png)

![Startup screen with a Mazda EZ‑6 and a laptop](docs/screenshots/startup.png)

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

## Apps for the head unit

- [YouTube Web](https://github.com/siarheisinelnikau/youtube-web/releases/latest) — YouTube in WebView.
- [Voyah Radio](https://github.com/siarheisinelnikau/voyah-radio/releases/latest) — internet radio. For Mazda EZ‑6, choose `MazdaEZ6Radio-*.apk`.
- [Voyah Music](https://github.com/siarheisinelnikau/voyah-music/releases/latest) — music player. For Mazda EZ‑6, choose `MazdaEZ6Music-*.apk`.
