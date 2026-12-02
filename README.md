# EZ‑6 APK Setup

[English version](README.en.md)

Утилита для Windows устанавливает APK на головное устройство Mazda EZ‑6 и открывает настройки языка и часового пояса. Установка проверялась на прошивке `V1.2.18.58`.

**Используйте на свой страх и риск.**

## Как пользоваться

1. Запустите `EZ6APKSetup-vVERSION.exe` на компьютере с Windows x64.
2. Введите последние четыре цифры VIN. Подключите компьютер к головному устройству диагностическим кабелем USB‑A ↔ USB‑A с разомкнутой линией питания. Включите [режим USB Device](docs/DEVICE_MODE.md) и дождитесь подключения в утилите.
3. Для установки приложений нажмите **Добавить APK…**, выберите файлы и откройте **Этапы обслуживания…**. Проверьте список и нажмите **Установить**.
4. Чтобы поменять язык или часовой пояс, нажмите **Язык, часовой пояс** и выберите нужные значения на экране автомобиля.

![Main screen with connection status, APK list, and command log](docs/screenshots/main-ru.png)

![Maintenance steps and command log](docs/screenshots/progress.png)

![Startup screen with a Mazda EZ‑6 and a laptop](docs/screenshots/startup.png)

## Приложения для головного устройства

- [YouTube Web](https://github.com/siarheisinelnikau/youtube-web/releases/latest) — YouTube в WebView.
- [Voyah Radio](https://github.com/siarheisinelnikau/voyah-radio/releases/latest) — интернет-радио. Для Mazda EZ‑6 выбирайте `MazdaEZ6Radio-*.apk`.
- [Voyah Music](https://github.com/siarheisinelnikau/voyah-music/releases/latest) — музыкальный плеер. Для Mazda EZ‑6 выбирайте `MazdaEZ6Music-*.apk`.
