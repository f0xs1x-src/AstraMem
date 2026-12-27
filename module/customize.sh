#!/system/bin/sh
ABI="$(getprop ro.product.cpu.abi)"
case "$ABI" in
  arm64-v8a) SELECT="arm64-v8a" ;;
  armeabi-v7a|armeabi) SELECT="armeabi-v7a" ;;
  *) abort "! Unsupported primary ABI: $ABI" ;;
esac
BIN="$MODPATH/system/bin"
mkdir -p "$BIN"
[ -f "$MODPATH/unitrd" ] || abort "! unitrd archive missing from zip"
unzip -oq "$MODPATH/unitrd" "$SELECT" -d "$BIN" || abort "! failed to extract $SELECT"
mv -f "$BIN/$SELECT" "$BIN/unitrd" || abort "! binary $SELECT not found"
rm -f "$MODPATH/unitrd"
set_perm "$BIN/unitrd" 0 2000 0755

OLD=/data/adb/modules/astramem/config.conf
if [ -f "$OLD" ]; then
  cp -f "$OLD" "$MODPATH/config.conf.old"
  ui_print "- Old config saved as config.conf.old; copy PROTECT over if needed"
fi
ui_print "- daemon=$SELECT installed"
