# EZ‑6 APK Setup, Language & Time Zone

[Русская версия](README.md)

![Startup screen with a Mazda EZ‑6 and a laptop](docs/screenshots/startup.png)

![Home screen with connection checks, an APK list, and the command log](docs/screenshots/main.png)

Open **Preferences** and clear **Show splash screen on launch** to go straight to the workspace. Launching the application again brings the existing window forward.

*The screenshots use sample connection and file data.*

## What the app does

> **Disclaimer.** Installation changes applications on the connected head unit. Verify the device and the selected APKs before you confirm.

EZ‑6 APK Setup installs and updates individual APKs on the Mazda EZ‑6 head unit through an authorized USB ADB connection. It compares package names and version codes, checks firmware permission, and asks for confirmation before streaming APKs through Android’s package manager. It also opens Android Settings for language and time zone changes.

**Language, time zone, and date.** The **Language, time zone** button in the app opens the built-in settings on the head unit's screen. The head unit's menu is in Chinese, so edit it from the phone with Google Translate open: the translator reads the Chinese items for you, and you find the language menu and set Russian. The same goes for the time zone, the locale, and the date and time — find each menu and edit it. An authorized ADB connection is enough; changing these settings requires no firmware flashing, APK transfer, or restart.

**APK and bundles.** Select individual APKs or XAPK/APKM/APKS archives, then open **Maintenance steps** to compare versions. For a bundle the app reads the base and split manifests, picks one ABI and one density for the head unit, and installs the original files through `install-multiple`. Matching versions are skipped. The app checks installed versions again after the install command finishes.

## Requirements

- A Windows x64 PC or laptop.
- A USB‑A to USB‑A diagnostic data cable.
- The service code issued for your head unit, which you enter in the head unit's service menu. From the last four VIN digits the app shows a calculated code for yesterday, today, and tomorrow on the head unit's clock (UTC+8); clicking a code copies it. Set the prefix and the code length of your firmware in **Preferences**: an empty prefix and 8 characters for the EZ-6 before OS 3.0, `C385` or `C385_MCA` and 12 characters for OS 3.1 and newer. The formula and worked examples are in the Russian setup guide. The yesterday/today/tomorrow codes are calculated opaquely, and the day boundary on the HU can easily shift, so if one code is not accepted, try the codes of the neighbouring days. After 3–5 wrong attempts the car temporarily blocks the code input — wait for it to unblock and try again. See [USB Device mode](docs/DEVICE_MODE.md).

Run the standalone EXE. It includes `adb.exe`, `AdbWinApi.dll`, and `AdbWinUsbApi.dll`. The app extracts them to its directory under `%LOCALAPPDATA%` when it first needs ADB.

## Using the app

1. Enter the last four VIN digits. A saved VIN completes this step. The calculated service codes for yesterday, today, and tomorrow on the head unit's clock appear beside them.
2. Connect the diagnostic cable and use the head unit’s approved USB Device mode. Complete the head unit’s normal ADB authorization before installing. The app waits for a single authorized USB device.
3. Select **Language, time zone** and make your changes on the head unit screen.
4. Select **Add files…** and open **Maintenance steps**. Review the selected versions and connected device. Confirm **Install APKs** in its step details. **Review installation** returns you to the permission notice and the USB serial.

## Apps for the head unit

- [YouTube Web](https://github.com/siarheisinelnikau/youtube-web/releases/latest) — YouTube in WebView.
- [Voyah Radio](https://github.com/siarheisinelnikau/voyah-radio/releases/latest) — internet radio. For Mazda EZ‑6, choose `MazdaEZ6Radio-*.apk`.
- [Voyah Music](https://github.com/siarheisinelnikau/voyah-music/releases/latest) — music player. For Mazda EZ‑6, choose `MazdaEZ6Music-*.apk`.

**Yandex Navigator** (`ru.yandex.yandexnavi`) — [version 31.7.1 (code 739745010) from APKMirror](https://www.apkmirror.com/apk/direct-cursus-computer-systems-trading-llc/yandex-navigator/yandex-navigator-31-7-1-release/); this is the one verified on our HU.

## How it works and installing by hand

### The approach

Stock `adb install` does not work on this firmware: the custom PackageManager reads the system property `sys.config.app_install_disabled` at startup (`true` after every boot) and rejects installs carrying the `INSTALL_FROM_ADB` flag with `not support adb install <package>`. The system installers (`com.android.packageinstaller`, `com.mega.appstore`) are disabled, so installing from the UI does not work either.

That makes the main task: **set `sys.config.app_install_disabled=false` before `system_server` starts, then restart the framework**. The property cannot be changed from the shell and resets after every full reboot, so this requires a privileged `uid=1000(system)` shell: zygote raises it when `hidden_api_blacklist_exemptions` holds a payload with `--invoke-with toybox nc -s 127.0.0.1 -p 4321 -L /system/bin/sh -l`. While `system_server` starts with `false`, any APK installs on the first try with the stock streaming install; after a reboot the preparation has to be repeated.

### Manual steps

1. **Connect to the head unit.** USB-A ↔ USB-A cable into the main media port; on the HU switch USB to Device mode (7–10 taps on the clock → service code for the date shown on the HU → switch Host → Device). Check: `adb devices -l` shows the device.
2. **Authorize the shell after a reboot.** The shell asks for a password: `adb shell password '*2@#Shell'`. Check: `adb shell id` answers `uid=2000(shell)`.
3. **Check whether preparation is needed.** `adb shell getprop sys.config.app_install_disabled` — if `false`, go straight to installing; after a reboot it is `true` again.
4. **Raise the privileged shell.** Write the payload with `settings put global hidden_api_blacklist_exemptions "$(printf '<payload>')"` — zygote then raises the listener process on port 4321. The payload is multiline, so its lines travel as escape sequences and `printf` on the HU assembles the value back; quote the substitution, or the HU shell splits it on spaces.
5. **Clear the block through the shell.** After a pause for the listener to come up — `toybox nc -w 10 127.0.0.1 4321`, writing into its stdin in order: `id` (confirm `uid=1000`), `setprop sys.config.app_install_disabled false`, `sleep 1` (let the property settle), `getprop sys.config.app_install_disabled`, `exit`. The `exit` closes the connection instead of letting it hang until the timeout. If the listener is not there (`Connection refused`), start a process (`monkey -p com.android.settings -c android.intent.category.LAUNCHER 1`), wait and retry.
6. **Clean the setting up.** `settings delete global hidden_api_blacklist_exemptions` — otherwise zygote repeats the armed payload on every HU start (that once left an HU with a black screen and no ADB), so the cleanup cannot be skipped. Then `settings get global hidden_api_blacklist_exemptions` — an empty answer confirms the cleanup; the verdict comes from this read, not from the `nc` exit code.
7. **Restart the framework.** `setprop ctl.restart zygote` — sent through the `uid=1000` shell (some firmwares forbid the plain ADB shell from changing `ctl.*`) and only after `getprop` confirmed the value: the restart merely applies what was written. The new `system_server` starts with `sys.config.app_install_disabled=false`, and both PackageManager checks are off entirely. The restart drops USB back to Host — turn USB Device on again afterwards.
8. **Verify the permission.** `adb shell getprop sys.config.app_install_disabled` → `false`.
9. **Install the APK.** A single file — `adb install --streaming -r -g --user 0 --pkg <package> <path>`; for a bundle (base + splits) — `adb install-multiple --streaming -r -g --user 0 --pkg <package> <all files>`. `-r` updates in place, `-g` grants runtime permissions right away, `--user 0` installs for the active user. The files are never copied to the HU or re-signed: the streaming install feeds ADB straight from the PC.
10. **Check the result.** `adb shell 'dumpsys package <package> | grep versionName'` — the version matches the APK and the icon appears on the HU.

In the app, steps 4–7 are collected in the **Preparation** card (the **Prepare the HU** button performs them in one confirmed pass) and step 9 in the **APK installation**.

### The payload, ready to copy

`hidden_api_blacklist_exemptions` is a stock Android setting: the system server hands its value to zygote, and zygote reads an argument list for a "hidden" process launch after the first field. The firmware never writes to it, so it serves as an entry point: a planted payload makes zygote raise a separate `uid=1000(system)` process with a listener on a local port — a shell allowed to write system properties. The payload replaces nothing in the app that triggered it, and nothing it raises outlives the head unit's next start.

The payload itself is multiline: the first line is a method marker, the second is the number of options below it, then the launch options (uid/gid, runtime flags, seinfo and the `toybox nc` command that raises the listener). A command line cannot carry newlines, so the lines travel as escape sequences and `printf` on the HU assembles them back. The substitution is quoted: unquoted, the HU shell splits the value on spaces and `settings put` receives a broken argument list. Copy this one block into `adb shell` and it works:

```powershell
adb shell "settings put global hidden_api_blacklist_exemptions \"$(printf 'LClass1;->method1(
10
--runtime-args
--setuid=1000
--setgid=1000
--runtime-flags=2049
--mount-external-full
--setgroups=3003
--nice-name=runnetcat
--seinfo=platform:targetSdkVersion=30:complete
--invoke-with
toybox nc -s 127.0.0.1 -p 4321 -L /system/bin/sh -l;')\""
```

Once written, zygote raises the listener — not instantly, so the app pauses (2 seconds) before connecting. If the first `toybox nc` gets `Connection refused`, it starts one process (`monkey -p com.android.settings -c android.intent.category.LAUNCHER 1`) to make zygote re-read the setting, waits and retries; if the second attempt also fails, the verdict still comes from the read-back, not from the `nc` exit code.

Next is a single command: connect to port 4321 and feed its stdin the lines in order. The `sleep 1` after `setprop` lets the property settle so the `getprop` in the same session reads the new value. `id` is there so the log shows `uid=1000`; `exit` closes the connection instead of holding the call until the timeout:

```powershell
adb shell "sleep 2; toybox nc -w 10 127.0.0.1 4321 <<EOF
id
setprop sys.config.app_install_disabled false
sleep 1
getprop sys.config.app_install_disabled
exit
EOF"
```

If the listener is not there, start a process and retry the connection:

```powershell
adb shell "monkey -p com.android.settings -c android.intent.category.LAUNCHER 1"
adb shell "sleep 2; toybox nc -w 10 127.0.0.1 4321 <<EOF
id
getprop sys.config.app_install_disabled
exit
EOF"
```

Cleanup and verification run through the tool's own commands; the verdict comes from the read, not from the `nc` exit code:

```powershell
adb shell settings delete global hidden_api_blacklist_exemptions
adb shell settings get global hidden_api_blacklist_exemptions   # empty answer — cleanup done
```

The restart is the last command and goes **through the raised shell** `uid=1000` (some firmwares forbid the plain ADB shell from changing `ctl.*`), and only after `getprop` succeeded: the restart merely applies what was written:

```powershell
adb shell "toybox nc -w 10 127.0.0.1 4321 <<EOF
setprop ctl.restart zygote
exit
EOF"
```

Final permission check:

```powershell
adb shell getprop sys.config.app_install_disabled   # false
```

### The riskiest step

The riskiest part is **writing the payload into `hidden_api_blacklist_exemptions`**: zygote re-reads this setting on every start, and while it is armed the service process comes up on every HU boot. Left untouched, there is a chance of ending up with an HU with a black screen and no ADB.

That is why it is implemented as safely as possible:

- **Cleanup on any exit.** The setting is removed by a separate command kept in a guard type: a truncated pass, a dropped shell, an early stop — the cleanup still runs. If someone else's value sits in the setting, it is left alone: the step reports it and keeps it as is.
- **Verdict by reading, not by exit code.** After the cleanup the setting is re-read with the tool's own commands — the `nc` exit code decides nothing.
- **Restart only after the verdict.** `setprop ctl.restart zygote` is the last command and goes only once `getprop` confirmed `false`: everything is written and read, and the restart merely applies it. If anything failed, the framework is not restarted.
- **The window waits for the HU.** While a confirmed pass runs, the window is locked; error handling, rollback and success all happen where the request ends.
- **One session — one stream.** Five commands on the HU and not a single file on the PC; the session is fed line by line from the host, and `exit` in stdin closes the connection instead of holding it until the timeout.
- **A failure stays visible and repeatable.** An unreadable answer is not a refusal but "not answered yet": the read repeats up to three times, and the card always keeps the **Retry check** button.

### Uninstalling apps

1. Find the exact package name: `adb shell 'pm list packages -3'` (add `| grep <part of the name>` to search).
2. Uninstall: `adb shell pm uninstall --user 0 <package>` (data included) or `adb shell pm uninstall -k --user 0 <package>` (APK removed, data kept — handy for reinstalling).
3. Verify: `adb shell 'pm list packages -3 | grep <package>'` — empty output means the app is gone.

For system apps `pm uninstall --user 0` only disables them — they return after a reboot.

### Common errors

| Symptom | Cause | Fix |
|---|---|---|
| `adb devices` list is empty | The HU is in USB Host mode or rebooted | 7–10 taps on the clock → service code → USB Device |
| `Please enter password` | Shell after a reboot | `adb shell password '*2@#Shell'` |
| `not support adb install <package>` | Firmware rejects the package or install method | Confirm **Prepare the HU** on the preparation card |
| Streaming install unavailable | The ADB transport does not support streaming | Check streaming support on your firmware |
| `INSTALL_FAILED_VERSION_DOWNGRADE` | The APK is older than the installed version | Choose an APK of the same or newer version |
| Service code not accepted | The code is tied to the date on the HU | Enter the code for the current date |

