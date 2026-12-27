#!/system/bin/sh
MODDIR=${0%/*}
STATE=/data/adb/astramem
pkill -x unitrd 2>/dev/null

TUNE="$(cat "$MODDIR/.astramem-tune.orig" 2>/dev/null)"
LMK="$(cat "$MODDIR/.astramem-lmkd.orig" 2>/dev/null)"

printf '%s\n' "$TUNE" | while IFS='=' read -r path value; do
  [ -n "$path" ] && printf '%s' "$value" > "$path" 2>/dev/null
done

(
  until [ "$(getprop sys.boot_completed)" = "1" ]; do sleep 5; done
  if [ -n "$LMK" ] && command -v resetprop >/dev/null 2>&1; then
    if [ "$LMK" = "__UNSET__" ]; then
      resetprop -d ro.lmk.swap_compression_ratio
    else
      resetprop ro.lmk.swap_compression_ratio "$LMK"
    fi
    resetprop lmkd.reinit 1
  fi
  if [ -f "$STATE/phantom.orig" ]; then
    OLD="$(cat "$STATE/phantom.orig")"
    if [ "$OLD" = "null" ]; then
      settings delete global settings_enable_monitor_phantom_procs
    else
      settings put global settings_enable_monitor_phantom_procs "$OLD"
    fi
  fi
  if [ -f "$STATE/cached.orig" ]; then
    OLD="$(cat "$STATE/cached.orig")"
    if [ "$OLD" = "null" ]; then
      device_config delete activity_manager max_cached_processes
    else
      device_config put activity_manager max_cached_processes "$OLD"
    fi
  fi
  if [ -f "$STATE/whitelist.added" ]; then
    while read -r pkg; do
      [ -n "$pkg" ] && cmd deviceidle whitelist "-$pkg"
    done < "$STATE/whitelist.added"
  fi
  rm -rf "$STATE"
) >/dev/null 2>&1 &
