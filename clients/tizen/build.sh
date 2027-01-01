#!/bin/bash
# Builds the app into clients/tizen/build/app. See README.md.
#
#   build.sh FOLDER_OF_SAMSUNGS_EMSDK
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
emsdk=$(cd "${1:?Usage: build.sh FOLDER_OF_SAMSUNGS_EMSDK}" && pwd)

cd "$emsdk"
# It reads variables that may not be set
set +eu
source ./emsdk_env.sh > /dev/null
set -eu

# CMake hides what is wrong if the compiler does not start
emcc -v > /dev/null 2>&1 || { emcc -v; exit 1; }

build=$here/build
emcmake cmake -S "$here" -B "$build/native"
cmake --build "$build/native" --parallel

rm -rf "$build/app"
mkdir -p "$build/app"
cp "$here"/app/* "$build/app/"
cp "$build"/native/hemulator.{js,wasm,worker.js} "$build/app/"
if [ -e "$build/native/hemulator.js.mem" ]; then cp "$build/native/hemulator.js.mem" "$build/app/"; fi

# The licenses of what is in it
deps=$build/native/_deps
{
  for part in "Hemulator:$here/../../LICENSE" "Mbed TLS:$deps/mbedtls-src/LICENSE" \
    "ENet:$deps/enet-src/LICENSE" "Opus:$deps/opus-src/COPYING" \
    "Emscripten and musl:$emsdk/fastcomp/emscripten/LICENSE"; do
    echo "--- ${part%%:*} ---"
    cat "${part#*:}"
    echo
  done
  cat "$emsdk/fastcomp/emscripten/system/lib/libc/musl/COPYRIGHT"
} > "$build/app/licenses.txt"
echo "The app is in $build/app"
