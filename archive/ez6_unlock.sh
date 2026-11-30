#!/system/bin/sh
# Reproduce mazda-ez-unlock payload directly from adb shell (SDK<=30 branch).
P=/data/local/tmp
S=hidden_api_blacklist_exemptions

cleanup() {
  settings delete global "$S" >/dev/null 2>&1
}
trap cleanup EXIT INT TERM

settings put global "$S" "$(cat $P/ez6_payload.txt)"
echo "[+] payload written, waiting for zygote to pick it up"
sleep 1

# Start a fresh app process so zygote parses the injected arguments.
monkey -p com.android.settings -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1
sleep 3

cleanup
trap - EXIT INT TERM
echo "[+] hidden_api_blacklist_exemptions cleared"
echo "[*] current prop: $(getprop sys.config.app_install_disabled)"
