## 0.2.0

- Live APK installation: the app deploys InstallHelper to `/data/local/tmp`, lifts the firmware install ban through the privileged shell (restarting the head unit and restoring the USB Device mode when needed), transfers the selected APKs, installs them through a `PackageInstaller` session, and verifies the installed versions.
- The ADB shell password is stored in preferences and supplied automatically; the installer helper source, the injection payload, and the script ship in `docs/` and `app/Assets/helper/`.

## Initial release

- Separate SHA-256 checksums for Windows release packages.
- Connection checks with cancellation, Android language and time-zone settings, and installed APK version comparison over authorized ADB.
- Local APK manifest inspection, a copyable command log, and an example-data demo.
- English and Russian, two themes, and an animated night startup.
- The standalone Windows x64 EXE includes ADB and both Windows USB DLLs. Live APK installation is unavailable.
