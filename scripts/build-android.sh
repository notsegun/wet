#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

ANDROID_SDK="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-$HOME/Android/Sdk}}"
NDK_DIR="${ANDROID_NDK_HOME:-$(ls -d "$ANDROID_SDK"/ndk/* 2>/dev/null | sort -V | tail -n 1 || true)}"

if [[ -z "$NDK_DIR" || ! -d "$NDK_DIR" ]]; then
  echo "Android NDK not found. Set ANDROID_NDK_HOME or ANDROID_SDK_ROOT." >&2
  exit 1
fi

echo "Building wet-core native libraries (arm64-v8a, x86_64)..."
ANDROID_NDK_HOME="$NDK_DIR" cargo ndk \
  -t arm64-v8a -t x86_64 -P 26 \
  -o android/app/src/main/jniLibs \
  build --release -p wet-core

echo "Building Android APKs..."
(
  cd android
  ANDROID_HOME="$ANDROID_SDK" ANDROID_SDK_ROOT="$ANDROID_SDK" \
    ./gradlew :app:testDebugUnitTest :app:assembleDebug :app:assembleRelease
)

ls -lh android/app/build/outputs/apk/debug/*.apk android/app/build/outputs/apk/release/*.apk
