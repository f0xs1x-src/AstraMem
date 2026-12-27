#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
MODE="${1:-release}"
for abi in arm64-v8a armeabi-v7a; do
  [ -f "build/$abi" ] || { echo "binary $abi has not been built" >&2; exit 1; }
done
rm -rf build/stage build/unitrd.zip
mkdir -p build/stage dist
cp -R module/. build/stage/
rm -rf build/stage/bin build/stage/system
(cd build && zip -q0 unitrd.zip arm64-v8a armeabi-v7a)
cp build/unitrd.zip build/stage/unitrd
VERSION="$(grep '^version=' module/module.prop | cut -d= -f2)"
SUFFIX=""
[ "$MODE" = debug ] && SUFFIX="-debug"
OUT="$PWD/dist/AstraMem-$VERSION$SUFFIX.zip"
rm -f "$OUT"
(cd build/stage && zip -qr9 "$OUT" .)
echo "$OUT"
