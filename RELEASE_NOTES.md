## 0.2.0

- Live APK installation: the app deploys InstallHelper to `/data/local/tmp`, transfers the selected APKs, installs them through a `PackageInstaller` session, and verifies the installed versions.
- The live workflow runs every installation stage itself — the installer check, the helper deployment, the transfer, and the installation. The head unit restart, the reconnection, and the firmware approval check are reported as unavailable instead of stopping the run.
- A helper already present on the head unit is compared with the bundled build by SHA-256 and re-uploaded when it differs; the transferred APK is removed from `/data/local/tmp` once the session commits.
- InstallHelper waits for the package manager to report the installed version, so a package the firmware rejects is reported as a failure instead of a success, with the reason taken from the head unit log; `scripts/build-helper.ps1` rebuilds the bundled dex from `docs/InstallHelper.java`.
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
