## 0.3.0

- APK installation uses standard streamed ADB on supported firmware. A denied or unreadable policy stops APK transfer. **Prepare for installation** is the only step marked as risky. It shows the read-only firmware check alongside the disabled **Android settings** and **Install policy** entries. The command log records the start and result of the check. Installing or updating apps requires separate confirmation.
- Live installation requires a single confirmed Mazda USB connection. The app checks the transport before sending each APK and addresses the install command by verified serial number, user 0, and package name. It excludes hidden system preloads and packages reported by the expanded inventory of another Android profile. It verifies package metadata, the declared minimum SDK of the whole batch, the exact APK bytes, and expanded user 0 inventory before streaming. The confirmation explains that `-g` asks Android to grant eligible requested runtime permissions at install time.
- Cancellation also stops local APK preparation. After an interrupted or unconfirmed install, retry starts with a fresh inventory. Already-matching versions are skipped. The scripted head unit exercises the install and verification workflow without a vehicle.
- Streamed installation on physical Mazda firmware still requires verification.

- The developer harnesses `--screenshot` and `--render-diagnostics` are no longer part of the release EXE; they are built with `--features dev-tools`.

- The **Enter code** dialog is gone: the code typed or pasted into it was only drawn back and cleared when the dialog closed. The calculated codes on the home card, which a click copies, are what the engineering menu needs; the code length stays in Preferences.
- An APK older than the version already on the head unit is recognised at the version check: the check fails, the APK list shows "Newer on head unit", and the log names the file and both versions and says what to do. Before, the APK was transferred and installed only for Android to refuse the downgrade with a generic failure.
- A worker thread that fails unexpectedly still ends the operation it was running and says so in the log, instead of leaving a scan, an installation stage or a removal marked busy — which also kept the window from closing. A cancelled version check keeps the head unit to itself until it has let go, so a new check, a stage or a removal can no longer race it.
- Large APKs get an install timeout scaled to their size. An interrupted or timed-out command requires an independent version check before retrying.
- Only a head unit on the cable is used. Devices the shared adb server reaches over the network — `adb connect` targets, wireless debugging, Android emulators on the PC — are left alone instead of being sent the shell password and the APKs, and no longer make the connected head unit look like one of several.
- Updates are signed: a release is offered only when it carries an ECDSA P-256 signature over its version, file name and SHA-256 that verifies against the public key built into the EXE (`MAZDA_EZ6_UPDATE_KEY`). Before, anyone able to publish a release could publish a matching checksum with it. `scripts/new-update-key.ps1` creates the key pair and the release workflow signs tag builds with `scripts/sign-update.ps1`.
- **Language, time zone** and the installed apps page enter the stored shell password themselves after a head unit reboot; before, they failed with `Please enter password` until a version check had run.
- Reopening the progress dialog, or clicking a step to look at it, no longer resumes an installation the operator stopped by closing the dialog; the stage waits for its own button.
- An update is not downloaded while the head unit is installing, reading or removing applications, because the finished download ends the process, and an installation stage does not start while an update is downloading.
- Network errors of the update check read as words ("The server name could not be resolved…") and name the host, instead of `FormatMessageW() returned error 317`.
- A failure that ends the program — a window that cannot open, an update that cannot be applied, an unknown command-line argument — is shown in a message box; the release build has no console to print it to.
- A shell password or code prefix edited by hand in `settings.json` is held to the limits of the Preferences fields; a password with a line break would have been sent to the shell as two lines.
- **Any** code length offers the twelve-character code when a model prefix is set, and the eight-character one without it.
- A short custom password is masked in the log only where it stands as a word, so a password of `1` no longer turns every `1` in the log into `*****`.
- `build.rs` rebuilds the executable when `MAZDA_EZ6_RELEASE_REPOSITORY` changes, as it already did for `MAZDA_EZ6_UPDATE_KEY`; changing it had been keeping the repository baked into the old EXE. Dependabot proposes crate upgrades next to the pinned actions, and the README says in plain terms what an update needs to be offered at all.

- Launching the application twice opened a second window, and both could take the same head unit in parallel. The first window holds a lease on its settings profile now, and a second launch brings that window forward and steps aside; a development build keeps its own profile and its own lease.
- The startup splash could not be avoided. **Preferences** has a **Show splash screen on launch** switch, and clearing it opens the workspace directly.
- The selected USB device is checked again before opening Android Settings for language or time zone changes.
- An update no longer replaces the installed executable blind: the running application is waited for, the previous executable is kept until the new workspace has been seen, and a new version that fails to start brings the old one back. Closing the window during a download cancels it.
- The startup splash, the window icon and both themes were redrawn; the icon carries its ten sizes in a third of the bytes it used to.

## 0.2.0

- Live APK installation: the app deploys InstallHelper to `/data/local/tmp`, transfers the selected APKs, installs them through a `PackageInstaller` session, and verifies the installed versions.
- The live workflow runs every installation stage itself — the installer check, the helper deployment, the transfer, and the installation. The head unit restart, the reconnection, and the firmware approval check are reported as unavailable instead of stopping the run.
- A helper already present on the head unit is compared with the bundled build by SHA-256 and re-uploaded when it differs; the transferred APK is removed from `/data/local/tmp` once the session commits.
- The helper names the session it finished: it checks the transferred APK against the package and version it was given and waits for Android to confirm that session, so a verdict that never arrived reads as `unconfirmed=` instead of as a refusal the firmware never issued. The app declines to install while another Android user is in the foreground, and the shell password is quoted on the way to `adb shell` and removed from every log line and error the shell produces.
- Closing the window while the head unit is still working — installing a package or removing applications — closes it once that operation reports back, instead of swallowing the click and waiting for a second one.
- `--emulated-head-unit` starts the installer against a scripted head unit, so the live installation stages can be walked through without a car: shell authorization, checking and uploading the helper, transferring an APK, installing it, and reading the versions back. It is the same stand-in the tests drive the workflow through, and a command it was never taught is reported instead of guessed.
- A shell command that timed out or failed to start writes that to the command log; before, the request stood there with no reply, which read the same as a head unit that had gone quiet.
- Every installation stage reports what it actually did: a stage the version comparison left with no APK to transfer or install says so instead of passing, and a stage that failed no longer logs that it finished.
- Stages the live workflow steps over because it does not need them count towards the progress, so a finished run reads as fully completed.
- The last four VIN digits show the calculated engineering menu code for yesterday, today, and tomorrow on the head unit's clock (UTC+8), next to the code you were issued: a slice of `SHA-256({prefix}{VIN4}{MM}{DD})` taken from an offset that moves with the day, with the prefix and the length of your firmware set in preferences; clicking a code copies it, and a twelve character code is shrunk to fit instead of being cut off.
- The ADB shell password is stored in preferences and supplied automatically; the installer helper source ships in `docs/` and the compiled dex is bundled in `app/Assets/helper/`.

## Initial release

- Separate SHA-256 checksums for Windows release packages.
- Connection checks with cancellation, Android language and time-zone settings, and installed APK version comparison over authorized ADB.
- Local APK manifest inspection, a copyable command log, and an example-data demo.
- English and Russian, two themes, and an animated night startup.
- The standalone Windows x64 EXE includes ADB and both Windows USB DLLs. Live APK installation is unavailable.
