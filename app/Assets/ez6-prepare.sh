#!/system/bin/sh
# The preparation the "Prepare for installation" card confirms.
#
# One file, two calls, and the order between them is the whole design:
#
#   sh ez6-prepare.sh plant    arm the firmware setting, write the policy, report
#   sh ez6-prepare.sh clean    remove the setting again and report
#
# The cleanup is its own call so that the program can run it whatever happened
# to the first one: a payload left armed in the setting is replayed by zygote
# at every start of the head unit, which is how one once came up with a black
# screen and no ADB. Every line is idempotent, so a rerun is safe whatever
# happened on the run before it.
#
# Written by EZ-6 APK Setup. @SETTING@, @PROPERTY@, @OFF@, @PORT@ and
# @PAYLOAD@ are substituted by the program before the file is pushed. The file
# itself is a delivery vehicle: every pass pushes it again, and the verdict is
# read back by the program's own commands, never taken from this script.
SETTINGS=@SETTING@
PROPERTY=@PROPERTY@
OFF=@OFF@
PORT=@PORT@

case "$1" in
plant)
  # A pass that was cut short may have left the setting armed. Clear it first,
  # so a rerun starts from the state zygote would replay anyway.
  settings delete global "$SETTINGS" 2>/dev/null

  # The setting zygote reads. One plant, one payload.
  settings put global "$SETTINGS" '@PAYLOAD@'

  # The commands for the raised shell: `id` first so the log shows uid=1000,
  # the property read back in the same session, and `exit` so the connection
  # closes instead of holding the call.
  ASK=$(printf 'id\nsetprop %s %s\ngetprop %s\nexit\n' "$PROPERTY" "$OFF" "$PROPERTY")

  # `-w 10`: a listener that never answers holds the call for ten seconds at
  # most instead of forever, and the read-back reports it as the preparation
  # that did not go through.
  ask() { printf '%s\n' "$ASK" | toybox nc -w 10 127.0.0.1 "$PORT"; }

  # Zygote reads the setting when it starts a process. MazdaUnlock starts none
  # and works on the car, so the listener is asked for first: launching the
  # settings activity is visible on the head unit screen, and it is spent only
  # when the first connection finds nobody listening. A head unit with nothing
  # to launch answers an error here, which is not a failure either.
  ask || {
    monkey -p com.android.settings -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1
    sleep 2
    ask
  }
  sleep 1

  # The setting is settled inside the call that armed it, so a pass that is
  # cut short before the cleanup call still leaves nothing behind: the write
  # and its undo are one command apart by the sleeps above and nothing else.
  settings delete global "$SETTINGS"
  if [ "$(settings get global "$SETTINGS")" != "null" ]; then
    settings delete global "$SETTINGS"
    sleep 1
  fi

  # A plant that did not switch the property names itself: "failed" is what
  # the reader of this answer scans for.
  if [ "$(getprop $PROPERTY)" != "$OFF" ]; then
    echo "note=the system shell on port $PORT failed to switch $PROPERTY to $OFF"
  fi
  if [ "$(settings get global "$SETTINGS")" != "null" ]; then
    echo "note=the setting $SETTINGS is still armed after the plant"
  fi
  echo "prop=$(getprop $PROPERTY)"
  echo "setting=$(settings get global "$SETTINGS")"
  ;;
clean)
  # The same settlement, run again: this is the call the program makes on
  # every way out of the pass, including one where the plant never reached
  # its own cleanup. Deleting a setting that is already gone costs nothing.
  settings delete global "$SETTINGS"
  if [ "$(settings get global "$SETTINGS")" != "null" ]; then
    settings delete global "$SETTINGS"
    sleep 1
  fi
  if [ "$(settings get global "$SETTINGS")" != "null" ]; then
    echo "note=the setting $SETTINGS is still armed after the cleanup"
  fi
  echo "setting=$(settings get global "$SETTINGS")"
  ;;
*)
  echo "note=expected plant or clean, got $1"
  exit 2
  ;;
esac