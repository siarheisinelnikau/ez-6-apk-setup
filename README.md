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

## Ручные шаги без EZ‑6 APK Setup

Все действия ниже выполняются на экране ГУ и в PowerShell, где доступна команда `adb`. В примерах замените `SERIAL` на серийный номер из первой колонки вывода `adb devices -l`.

1. **Подключите ПК к ГУ.** В штатном сервисном меню ГУ переключите USB из **Host** в **Device**. Если ГУ запросит код, введите выданный сервисный код. См. [режим USB Device](docs/DEVICE_MODE.md).
2. **Проверьте ADB на ПК.** Команда должна вывести версию клиента.

   ```powershell
   adb version
   ```

3. **Проверьте, что ГУ доступно.** Найдите ГУ в списке и убедитесь, что его состояние — `device`. При `offline` проверьте соединение, а при `unauthorized` дождитесь авторизации на стороне ГУ. После этого повторите команду.

   ```powershell
   adb devices -l
   ```

4. **Проверьте авторизацию оболочки.** Команда должна ответить `uid=2000(shell)`. До перезагрузки ГУ пароль не требуется, но после каждой перезагрузки оболочка запрашивает пароль — введите его и проверьте авторизацию снова. Ответ `PASSWORD IS RIGHT` означает успех; код возврата 1 у этой команды — норма.

   ```powershell
   adb shell id                      # ждём uid=2000(shell)
   adb shell password '*2@#Shell'    # после перезагрузки ГУ
   ```

5. **Откройте настройки языка и часового пояса.** Команда запускает штатные настройки Android. После ответа `Status: ok` выберите нужный язык и часовой пояс на экране ГУ.

   ```powershell
   adb -s SERIAL shell am start -W -a android.settings.SETTINGS
   ```

6. **Сверьте версии перед установкой.** Откройте манифест APK на ПК в просмотрщике APK и выпишите имя пакета и `versionCode`. Запросите список пакетов текущего пользователя Android и найдите в нём это имя. Совпадение `versionCode` означает, что нужная версия уже установлена.

   ```powershell
   adb -s SERIAL shell pm list packages --show-versioncode --user current
   ```

### Почему обычная установка не работает

На проверенной прошивке `adb install` и `pm install` отклоняет кастомный PackageManagerService:

```
E/PackageManager: not support adb install <имя_пакета>
Failure [INSTALL_FAILED_INTERNAL_ERROR]
```

Служба установки при каждом старте читает три настройки:

- белый список пакетов, которым разрешена установка через ADB, — sysprop `ro.config.adb_install_package`;
- список разрешённых установщиков — sysprop `ro.config.default_app_installer`.

Команды `adb install` и `pm install` всегда помечают сессию флагом `INSTALL_FROM_ADB`, поэтому установка отклоняется. Штатные установщики в интерфейсе ГУ отключены, а свойства `ro.*` из оболочки изменить нельзя.

### Утилита InstallHelper: где взять и куда загрузить

Встроенный `InstallHelper` использует Android PackageInstaller и опрашивает менеджер пакетов в ожидании нужной версии. Windows-утилита проверяет активного пользователя Android перед запуском помощника и отдельно сверяет установленные версии. Возможность установки зависит от прошивки и её политики.

Утилита уже лежит на ГУ. Проверьте:

```powershell
adb shell ls -l /data/local/tmp/InstallHelper.dex
```

Чтобы пересобрать встроенный файл, запустите `scripts/build-helper.ps1`: он соберёт `docs/InstallHelper.java` и сам запишет результат в `app/Assets/helper/InstallHelper.dex`. Нужны JDK и Android SDK с Build-Tools и хотя бы одним `platforms\android-NN` — для компиляции требуется `android.jar`. SDK скрипт находит сам, версии можно указать явно:

```powershell
./scripts/build-helper.ps1
./scripts/build-helper.ps1 -BuildTools 35.0.0 -Platform android-35
```

Ручная сборка делает то же самое. `d8` лежит в `build-tools\<версия>` и в PATH его обычно нет, а параметр `--output` принимает уже созданный каталог. Передавать нужно все классы, которые соберёт `javac` — сейчас это один `InstallHelper.class`, но анонимные вида `InstallHelper$1.class` терять нельзя, поэтому ниже берётся всё из `classes`:

```powershell
$sdk = 'C:\Android\Sdk'; $jar = "$sdk\platforms\android-35\android.jar"
javac --release 8 -Xlint:-options -cp $jar -d classes docs\InstallHelper.java
New-Item -ItemType Directory dex | Out-Null
& "$sdk\build-tools\35.0.0\d8.bat" --release --lib $jar --min-api 29 --output dex (Get-ChildItem classes -Filter *.class -Recurse).FullName
Copy-Item dex\classes.dex app\Assets\helper\InstallHelper.dex
```

Встроенный dex собран Build-Tools 35.0.0. Более новый `d8` даёт эквивалентный, но не побайтово одинаковый файл — сверять пересборку с тем, что лежит в репозитории, стоит с `-BuildTools 35.0.0`.

Загружать dex на ГУ руками нужно только чтобы проверить его на прошивке до сборки в EXE:

```powershell
adb push app\Assets\helper\InstallHelper.dex /data/local/tmp/InstallHelper.dex
adb shell chmod 644 /data/local/tmp/InstallHelper.dex
```

И утилиту, и сами APK загружайте только в `/data/local/tmp` на ГУ. Из `/sdcard` служба установки файлы прочитать не может: SELinux не пускает `system_server` к общему хранилищу, и установка заканчивается ошибкой `System server has no access to read file context u:object_r:fuse:s0`.

### Подготовка APK

1. **Узнайте имя пакета и версию.** На ПК выполните `aapt dump badging app.apk` (утилита из Android SDK Build-Tools) или откройте APK в просмотрщике. Имя пакета и `versionCode` понадобятся для сверки.
2. **Сравните с установленной версией.**

   ```powershell
   adb shell 'dumpsys package <пакет> | grep versionName'
   ```

   Совпадающую или более новую версию ставить не нужно. Понижение версии не поддерживается: сначала удалите приложение (`adb shell pm uninstall --user 0 <пакет>`) и только затем ставьте заново.
3. **Загрузите APK на ГУ** и сверьте размер с исходным файлом. Имя файла — латиницей и без пробелов; способ рассчитан на одиночный APK, split-версии из App Bundle не ставятся.

   ```powershell
   adb push app.apk /data/local/tmp/app.apk
   adb shell ls -l /data/local/tmp/app.apk
   ```

### Установка и проверка

```powershell
adb shell 'CLASSPATH=/data/local/tmp/InstallHelper.dex app_process /system/bin InstallHelper /data/local/tmp/app.apk <пакет> <versionCode>'
```

Помощник выводит `session=…` при создании сессии, а `committed=…` — когда видит нужную версию в менеджере пакетов. Результат конкретной сессии Android остаётся неподтверждённым. Установленный пакет можно сверить отдельно:

```powershell
adb shell 'pm list packages -3'
adb shell 'dumpsys package <пакет> | grep -E "versionName|User 0:"'
adb logcat -d -v time | Select-String -Pattern 'Integrity check passed|PACKAGE_ADDED|not support|INSTALL_FAILED'
```

Приложение должно появиться среди сторонних пакетов (`pm list packages -3`) с ожидаемой версией, а в журнале должна быть строка `PACKAGE_ADDED` без `INSTALL_FAILED`. Повторная установка поверх существующей версии обновляет приложение, данные сохраняются.

### Особенности прошивки

Перед обращением к оболочке приложение проверяет, что выбранное ГУ всё ещё подключено: исчезнувшее устройство не получает ни одной команды. Требований к `product:` и `model:` в ADB нет — используется любое авторизованное устройство.

Белый список пакетов и разрешённых установщиков зашит в прошивку (sysprop'ы `ro.config.adb_install_package` и `ro.config.default_app_installer`) — мы его не заполняем и не меняем; ребут его тоже не трогает.

Помощник запускает установку новых приложений и обновлений в авторизованной ADB-сессии. Решение о допуске принимает прошивка:

- **Обновление** может быть отклонено, например, при несовпадении подписи или понижении версии.
- **Первая установка** может быть отклонена политикой прошивки (`not support adb install <пакет>`). Журнал Windows показывает ответ помощника и доступную диагностику пакета.

Пароль оболочки после перезагрузки ГУ приложение вводит само (хранится в параметрах, «Пароль ADB shell»); при необходимости измените его там же.

### Удаление приложений

Установка заблокирована кастомной службой, а удаление работает обычным способом — через `pm uninstall`.

1. **Найдите точное имя пакета.** Сторонние приложения перечисляет команда ниже; допишите `| grep <часть имени>` для поиска по списку.

   ```powershell
   adb shell 'pm list packages -3'
   ```

2. **Удалите приложение.** Без `-k` удаляются и данные, с `-k` — только APK, данные остаются (пригодится, если планируете ставить то же приложение заново).

   ```powershell
   adb shell pm uninstall --user 0 <пакет>      # удалить вместе с данными
   adb shell pm uninstall -k --user 0 <пакет>   # удалить APK, данные сохранить
   ```

3. **Проверьте результат.** Пакет должен исчезнуть из списка, а его иконка — с экрана ГУ.

   ```powershell
   adb shell 'pm list packages -3 | grep <пакет>'   # пустой вывод — приложение удалено
   ```

Нюансы:

- Понижение версии не поддерживается: перед повторной установкой более старого APK приложение сначала удаляют (см. «Подготовка APK»).
- Системные приложения `pm uninstall --user 0` только отключает — после перезагрузки они вернутся.
- Если удаление не проходит с `Cannot uninstall a package with a device owner` или `ATTR_BLOCK_UNINSTALL`, посмотрите причину: `adb shell dumpsys package <пакет> | grep -i block`. Команды `cmd package set-block-uninstall` в этой прошивке нет.
- Временные копии APK в `/data/local/tmp` можно почистить: `adb shell rm /data/local/tmp/app.apk`.

### Типичные ошибки

| Симптом | Причина | Решение |
|---|---|---|
| Список `adb devices` пуст | ГУ в режиме USB Host или перезагрузилось | 7–10 тапов по часам → сервисный код → USB Device |
| `Please enter password` | Оболочка после ребута | `adb shell password '*2@#Shell'` |
| `not support adb install <пакет>` | Прошивка отклоняет пакет или способ установки | Использовать пакет и способ установки, разрешённые прошивкой |
| `System server has no access to read file … fuse` | APK лежит в `/sdcard` | Перенести в `/data/local/tmp` |
| `INSTALL_FAILED_VERSION_DOWNGRADE` | APK старее установленной версии | Удалить приложение, поставить заново |
| `session=…` есть, пакета нет | Неверно указаны имя пакета или `versionCode` — утилита ждёт именно их | Сверить данные из `aapt dump badging`, повторить установку |
| `failed=…` | Помощник не смог подготовить APK, либо Android закрыл сессию, не установив запрошенную версию | Посмотрите ответ помощника и журнал ГУ |
| `unconfirmed=…` | Запрошенная версия так и не появилась за отведённое время | Сверьте установленные версии перед повтором |
| Сервисный код не принят | Код привязан к дате на экране ГУ | Ввести код для текущей даты |

Пароль оболочки хранится в открытом виде в `%LOCALAPPDATA%\MazdaEZ6Installer\settings.json`.

## Приложения для головного устройства

- [YouTube Web](https://github.com/siarheisinelnikau/youtube-web/releases/latest) — YouTube в WebView.
- [Voyah Radio](https://github.com/siarheisinelnikau/voyah-radio/releases/latest) — интернет-радио. Для Mazda EZ‑6 выбирайте `MazdaEZ6Radio-*.apk`.
- [Voyah Music](https://github.com/siarheisinelnikau/voyah-music/releases/latest) — музыкальный плеер. Для Mazda EZ‑6 выбирайте `MazdaEZ6Music-*.apk`.
