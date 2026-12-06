# EZ‑6 APK Setup, Language & Time Zone

[Русская версия](README.md)

![Startup screen with a Mazda EZ‑6 and a laptop](docs/screenshots/startup.png)

![Home screen with connection checks, an APK list, and the command log](docs/screenshots/main.png)

Open **Preferences** and clear **Show splash screen on launch** to go straight to the workspace. Launching the application again brings the existing window forward.

*The screenshots use sample connection and file data.*

## What the app does

> **Disclaimer.** Installation changes applications on the connected head unit. Verify the device and the selected APKs before you confirm.

EZ‑6 APK Setup installs and updates individual APKs on the Mazda EZ‑6 head unit through an authorized USB ADB connection. It compares package names and version codes, checks firmware permission, and asks for confirmation before streaming APKs through Android’s package manager. It also opens Android Settings for language and time zone changes.

**Language and time zone.** Select **Language, time zone** in the app, then choose the language and time zone in the head unit's built-in Android Settings. An authorized ADB connection is enough. Changing these settings requires no firmware flashing, APK transfer, or restart.

**APK and bundles.** Select individual APKs or XAPK/APKM/APKS archives, then open **Maintenance steps** to compare versions. For a bundle the app reads the base and split manifests, picks one ABI and one density for the head unit, and installs the original files through `install-multiple`. Matching versions are skipped. The app checks installed versions again after the install command finishes.

## Requirements

- A Windows x64 PC or laptop.
- A USB‑A to USB‑A diagnostic data cable.
- The service code issued for your head unit, which you enter in the head unit's service menu. From the last four VIN digits the app shows a calculated code for yesterday, today, and tomorrow on the head unit's clock (UTC+8); clicking a code copies it. Set the prefix and the code length of your firmware in **Preferences**: an empty prefix and 8 characters for the EZ-6 before OS 3.0, `C385` or `C385_MCA` and 12 characters for OS 3.1 and newer. The formula and worked examples are in the Russian setup guide. See [USB Device mode](docs/DEVICE_MODE.md).

Run the standalone EXE. It includes `adb.exe`, `AdbWinApi.dll`, and `AdbWinUsbApi.dll`. The app extracts them to its directory under `%LOCALAPPDATA%` when it first needs ADB.

## Using the app

1. Enter the last four VIN digits. A saved VIN completes this step. The calculated service codes for yesterday, today, and tomorrow on the head unit's clock appear beside them.
2. Connect the diagnostic cable and use the head unit’s approved USB Device mode. Complete the head unit’s normal ADB authorization before installing. The app waits for a single authorized USB device.
3. Select **Language, time zone** and make your changes on the head unit screen.
4. Select **Add files…** and open **Maintenance steps**. Review the selected versions and connected device. Confirm **Install APKs** in its step details. **Review installation** returns you to the permission notice and the USB serial.

## Installation requirements and results

- The installation workflow accepts the USB identities `j90a / MZ680` and `huron / SA8155_Digital_Cockpit`. ADB confirms that the approved serial belongs to the single attached USB device and matches the numbered transport. The app reads the install policy on that transport and sends the APK to the approved serial. A different identity is refused with the actual `product`/`model` and the supported list.
- Firmware must permit installation through ADB, and Android user 0 must be active. A denied or unreadable policy stops the next APK before it is sent. If policy changes mid-batch, earlier installs may remain.
- Each selected file must be a complete APK or one of the XAPK/APKM/APKS bundles from a trusted source. For a bundle the app reads the base and split manifests, compares package and versionCode, checks zip-slip and size limits, reads `isSplitRequired`, `requiredSplitTypes` and `splitTypes`, then selects the base, one compatible ABI split and one density split from `ro.product.cpu.abilist` and the head unit's density. Language and unknown split types are added; unused ABI/density files are not sent. The set is **neither merged nor re-signed**: the original base+split files go through `adb install-multiple`. APKs that declare a shared Android UID are rejected. The compiled manifest must contain a numeric version code. If it declares a minimum Android SDK, that value must be numeric. Before sending the batch, the app checks each APK scheduled for installation against the head unit’s SDK version; for a bundle it uses the highest minSdk across the base and every split, exactly the way PackageManager does.
- Installation uses standard streamed ADB (`install` for a single APK and `install-multiple` for a bundle) with replacement and explicit Android user 0. **Keep `-g` enabled by default for confirmed installs.** This project intentionally requests all eligible runtime permissions at install time. Android decides which permissions can be granted. A version match confirms the package version.
- System packages and hidden preloads are excluded. The install command carries the expected package name. If a package is absent from the normal user 0 inventory but reported by Android’s expanded inventory, the batch stops before writing. Android can share installed app code across profiles. For selected APKs that need installing, the app checks other profiles and stops if a profile reports the package or an incomplete result. This check includes hidden packages and can include retained records. On firmware that returns global records for managed profiles, it can also stop an owner-only update.
- Cancellation stops subsequent APKs and lets an already started install finish. Completed installs and permissions already granted by Android remain on the head unit after cancellation or failure. A timeout or unreadable result can leave an installation unconfirmed. Recheck installed apps before retrying. Matching versions are skipped without reinstalling or refreshing permissions. The comparison stops downgrades.
- The approach was compared against the local MazdaUnlock binary and exercised with a scripted head unit. Streaming support and actual permission grants on physical Mazda firmware still require verification.

### Uninstalling apps

The **Installed apps** page manages applications already present on the head unit.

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

- For installation, choose an APK of the same or a newer version.
- `pm uninstall --user 0` only disables system apps — they come back after a reboot.
- If uninstall fails with `Cannot uninstall a package with a device owner` or `ATTR_BLOCK_UNINSTALL`, check the reason: `adb shell dumpsys package <package> | grep -i block`. There is no `cmd package set-block-uninstall` command in this firmware.
- Temporary APK copies in `/data/local/tmp` can be cleaned with `adb shell rm /data/local/tmp/app.apk`.

### Common errors

| Symptom | Cause | Solution |
|---|---|---|
| `adb devices` list is empty | The head unit is in USB Host mode or has rebooted | 7–10 taps on the clock → service PIN → USB Device |
| `Please enter password` | The shell is asking after a reboot | `adb shell password '*2@#Shell'` |
| `not support adb install <package>` | The firmware blocks this package or installation method | Confirm **Prepare the head unit** on the preparation card |
| Streamed install is unavailable | The ADB transport cannot stream APKs | Check support for streamed ADB installs on your firmware |
| `INSTALL_FAILED_VERSION_DOWNGRADE` | The APK is older than the installed version | Choose an APK of the same or a newer version |
| Service PIN rejected | The code is tied to the head unit's date | Enter the code for the current date |

The shell password is stored as plain text in `%LOCALAPPDATA%\MazdaEZ6Installer\settings.json`.

## Demo and command log

The demo uses sample data and simulates system changes.

In the live workflow, **Prepare for installation** shows three iterations:
**ADB install block** — reading the firmware policy and the active user, and
**Android settings** and **Install policy** — the two writes the operator
confirms.

The first iteration runs on its own and only reads the head unit: the policy, the
active user, and the setting an earlier pass may have left armed. If every APK
version already matches, the step is skipped without reading the flag.

- **The block is off.** The flag is green, both writes are marked **Skipped**,
  nothing is written to the head unit, and the step gives way to the installation
  confirmation.
- **An armed setting remains.** The flag is off, but the setting left by an
  earlier pass is still armed: the step is marked with a warning, the button
  reads **Clean up the head unit**, and the pass only removes **its own**
  setting and writes nothing. A value this program did not write is left
  untouched and reported.
- **The block is on.** The card turns red, both writes wait for a confirmation,
  and one button appears: **Prepare the head unit**. The sub-items have no
  buttons of their own.
- **The flag cannot be read.** A failed command, an empty answer, an answer this
  program cannot read: none of them is an answer, they are "not answered yet".
  The read is repeated up to three times, the attempt shows on the card and in
  the log, and only when the flag never becomes readable does the card turn
  amber — **Unconfirmed**, both sub-items **Not required**, the button **Recheck
  permission**. A refusal found on the second read is still a refusal: **Prepare
  the head unit** appears either way.

The window is held while the head unit takes the confirmed pass: the close
button, **Back to home**, the step list and **Cancel** are drawn greyed and take
no clicks. What releases it is not a timer but the verdict — an error, a rollback
and a success are all handled where the request ends, so the window is released
there too. Closing the window during the pass becomes a request to close once the
head unit answers. A read-only check does not hold the window: it can be cancelled
and the operator can look at another step.

One confirmation, one worker and **five commands on the head unit, and no file
on the car at all**: no `push`, no `sh`, no `/data/local/tmp`. The session is fed
line by line from the host, and the stdin of each command is what reaches the
shell:

```
settings put global hidden_api_blacklist_exemptions "$(printf '<payload>')"
toybox nc -w 10 127.0.0.1 4321          ← stdin: id, setprop, getprop, exit
settings delete global hidden_api_blacklist_exemptions
settings get global hidden_api_blacklist_exemptions
setprop ctl.restart zygote              ← after the verdict
```

The payload is multi-line and a command line cannot carry it, so its lines go as
escape sequences and `printf` on the head unit turns them back into the value.
The `$(printf …)` substitution is wrapped in double quotes: without them the
head unit's shell word-splits the value on spaces and newlines, and `settings
put` receives a broken argument list.

If the first `toybox nc` gets `Connection refused`, the pass starts one process
(`monkey -p com.android.settings … 1`), waits and retries the connection. If the
second attempt fails too, the settlement still removes the setting, and the
verdict comes from the repeated flag read — the `nc` exit code decides nothing.
The raised shell is one `toybox nc`, and the program writes that shell's commands
to the stdin of the call: `id` so the log shows `uid=1000`, the property, the
read-back, and `exit` so the connection closes instead of holding the call to its
timeout.

The verdict is always the read-back, never the exit code: the program reads both
values with its own commands, and the read-back the settlement needs anyway is
the proof, so the settlement costs no extra round trip.

The settlement is a command of its own because it cannot be skipped — a cut-short
pass, a shell that failed, a worker that stopped early would all leave the
setting armed, and an armed setting is what zygote replays at every start of the
head unit, which is how one came up with a black screen and no ADB. In the code
that is structure rather than a promise: the settlement lives in a guard type and
runs on every way out of the pass. And the wait between planting and asking the
shell belongs to the program. The pass itself takes no outside hand: a stop is a
request to stop after it, and the head unit is never left half-prepared.

A successful pass ends with `setprop ctl.restart zygote`, as the last command,
exactly where the recipe puts it. It is sent **through the raised uid 1000
shell**: some firmware refuses `ctl.*` changes from an ordinary ADB shell. It
comes **after** a successful verdict: everything written has already been read
back by its own commands, and the restart only applies it. If anything failed,
the framework is not restarted. If the restart is refused anyway, the policy is
already off and the setting is clean, and the card offers a **Restart zygote**
button for another try — the app does not go on to install with the policy not
applied.

There is no **Restart the head unit** step any more: the restart is a command of
the pass rather than a stage waiting for a click. Restoring USB, when it is
needed, is still its own step — **Restore USB Device**.

The transition to the installation is allowed only after the permission is read
again. A block or an unconfirmed answer stops APK transfer. The retry button
repeats the check. The command log records the start and the finish of both the
check and the pass, with the result.

```powershell
.\EZ6APKSetup-vVERSION.exe --demo en graphite
```

To exercise the working flow without a vehicle, start the installer with the scripted head unit. It checks firmware permission and simulates standard streamed installation and version verification.

```powershell
.\EZ6APKSetup-vVERSION.exe --emulated-head-unit
```

![Prepare for installation: the block is on and both writes wait for a confirmation](docs/screenshots/progress-blocked-ru.png)

![Prepare for installation: the window is held while the head unit takes the pass](docs/screenshots/progress-locked-ru.png)

![Prepare for installation: the flag never became readable and neither write ran](docs/screenshots/progress-unconfirmed-ru.png)

![Prepare for installation: both writes are done](docs/screenshots/progress-prepared-ru.png)

![APK installation confirmation with permission notice](docs/screenshots/progress.png)

![Application settings](docs/screenshots/settings.png)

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

GitHub Actions runs the tests and builds `EZ6APKSetup-vVERSION.exe` with a SHA-256 checksum. A tag matching the version in `Cargo.toml` creates a draft release. The updater uses the repository that built the executable. Set the Actions variable `MAZDA_EZ6_RELEASE_REPOSITORY` to override it, or set the same environment variable at build time for a local build. Use `owner/repository` format.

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
