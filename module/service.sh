#!/system/bin/sh
MODDIR=${0%/*}
BIN="$MODDIR/system/bin/unitrd"

n=0
until [ "$(getprop sys.boot_completed)" = "1" ]; do sleep 5; done
until [ -d "/sdcard/Android" ] || [ -d "/storage/emulated/0/Android" ] || [ "$n" -ge 60 ]; do
  sleep 1
  n=$((n + 1))
done; sleep 20

[ -x "$BIN" ] || exit 0
pkill -x unitrd 2>/dev/null
sleep 6

if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then exit 0; fi
nohup "$BIN" "$MODDIR" >/dev/null 2>&1 &
