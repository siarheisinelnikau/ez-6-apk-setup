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

## Apps for the head unit

- [YouTube Web](https://github.com/siarheisinelnikau/youtube-web/releases/latest) — YouTube in WebView.
- [Voyah Radio](https://github.com/siarheisinelnikau/voyah-radio/releases/latest) — internet radio. For Mazda EZ‑6, choose `MazdaEZ6Radio-*.apk`.
- [Voyah Music](https://github.com/siarheisinelnikau/voyah-music/releases/latest) — music player. For Mazda EZ‑6, choose `MazdaEZ6Music-*.apk`.
