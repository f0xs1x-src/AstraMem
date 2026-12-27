#!/system/bin/sh
MODDIR=${0%/*}
BIN="$MODDIR/system/bin/unitrd"

until [ "$(getprop sys.boot_completed)" = "1" ]; do sleep 5; done
sleep 20

[ -x "$BIN" ] || exit 0
pkill -x unitrd 2>/dev/null
sleep 2

if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then exit 0; fi
nohup "$BIN" "$MODDIR" >/dev/null 2>&1 &
