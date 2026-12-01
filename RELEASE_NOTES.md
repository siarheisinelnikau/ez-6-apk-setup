## 0.2.0

- Live APK installation: the app deploys InstallHelper to `/data/local/tmp`, transfers the selected APKs, installs them through a `PackageInstaller` session, and verifies the installed versions.
- The live workflow runs every installation stage itself — the installer check, the helper deployment, the transfer, and the installation. The head unit restart, the reconnection, and the firmware approval check are reported as unavailable instead of stopping the run.
- A helper already present on the head unit is compared with the bundled build by SHA-256 and re-uploaded when it differs; the transferred APK is removed from `/data/local/tmp` once the session commits.
- InstallHelper waits for the package manager to report the installed version, so a package the firmware rejects is reported as a failure instead of a success, with the reason taken from the head unit log; `scripts/build-helper.ps1` rebuilds the bundled dex from `docs/InstallHelper.java`.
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
