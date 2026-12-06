#!/system/bin/sh
# Подготовка, которую подтверждает карточка «Подготовка к установке».
#
#   sh ez6-prepare.sh plant    взвести настройку, записать политику, доложить
#   sh ez6-prepare.sh clean    убрать настройку и доложить
#
# @SETTING@, @PROPERTY@, @OFF@, @PORT@ и @PAYLOAD@ подставляет программа.
# Вердикт она берёт своим чтением, а не выводом этого файла.

# Настройка, значение которой zygote читает как список аргументов.
SETTINGS=@SETTING@
# Свойство, которое служба установки читает при своём старте.
PROPERTY=@PROPERTY@
# Значение свойства, отключающее проверку установщика.
OFF=@OFF@
# Порт и адрес поднятой оболочки: оболочка ADB не может писать это свойство,
# поэтому zygote запускает оболочку от uid 1000, и она слушает здесь.
PORT=@PORT@

# Выбор команды по аргументу.
case "$1" in

# Вызов Pass::plant: посадить настройку, записать свойство, убрать настройку.
plant)
  # Снять настройку, оставшуюся от предыдущего прогона. Ошибка на чистом ГУ
  # уходит в никуда, чтобы не портить ответ.
  settings delete global "$SETTINGS" 2>/dev/null

  # Записать payload. Одинарные кавычки: внутри ( ; -> и переносы строк.
  settings put global "$SETTINGS" '@PAYLOAD@'

  # Команды для поднятой оболочки: id — проверить, что она действительно
  # uid=1000; setprop — записать свойство; getprop — прочитать его обратно;
  # exit — закрыть соединение.
  ASK=$(printf 'id\nsetprop %s %s\ngetprop %s\nexit\n' "$PROPERTY" "$OFF" "$PROPERTY")

  # Подключиться к слушателю и отправить эти команды. -w 10 ограничивает
  # ожидание десятью секундами вместо бесконечности.
  ask() { printf '%s\n' "$ASK" | toybox nc -w 10 127.0.0.1 "$PORT"; }

  # Спросить слушателя. Если слушателя нет, запустить процесс — zygote читает
  # настройку при запуске — и попробовать ещё раз. Экран настроек виден на ГУ,
  # поэтому запуск только когда первая попытка никого не застала.
  ask || {
    monkey -p com.android.settings -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1
    sleep 2
    ask
  }
  # Дать свойству устаканиться перед чтением.
  sleep 1

  # Убрать настройку в том же вызове, который её посадил: прерванный plant не
  # оставляет зачистку долженой следующему вызову.
  settings delete global "$SETTINGS"
  # Проверить по самой настройке; null значит, что ключа нет.
  if [ "$(settings get global "$SETTINGS")" != "null" ]; then
    # Удалить ещё раз и дать удалению примениться.
    settings delete global "$SETTINGS"
    sleep 1
  fi

  # Если свойство не переключилось — назвать причину в журнале.
  if [ "$(getprop $PROPERTY)" != "$OFF" ]; then
    echo "note=the system shell on port $PORT failed to switch $PROPERTY to $OFF"
  fi
  # Если настройка всё ещё взведена — назвать и это.
  if [ "$(settings get global "$SETTINGS")" != "null" ]; then
    echo "note=the setting $SETTINGS is still armed after the plant"
  fi
  # Ответ для сверки: программа перечитает оба значения своими командами.
  echo "prop=$(getprop $PROPERTY)"
  echo "setting=$(settings get global "$SETTINGS")"
  ;;

# Вызов Pass::clean: та же зачистка, но её программа делает на любом выходе из
# прохода — ошибка, ранний возврат, panic, отмена.
clean)
  # Убрать настройку. Повторное удаление уже удалённой стоит ничего.
  settings delete global "$SETTINGS"
  # Проверить по состоянию, а не по факту команды.
  if [ "$(settings get global "$SETTINGS")" != "null" ]; then
    settings delete global "$SETTINGS"
    sleep 1
  fi
  # Остаток, выживший и здесь, назвать.
  if [ "$(settings get global "$SETTINGS")" != "null" ]; then
    echo "note=the setting $SETTINGS is still armed after the cleanup"
  fi
  # Свойство пишет часть 1, поэтому здесь только настройка.
  echo "setting=$(settings get global "$SETTINGS")"
  ;;

# Другого аргумента программа не зовёт: сказать об этом, а не молчать.
*)
  echo "note=expected plant or clean, got $1"
  exit 2
  ;;
esac