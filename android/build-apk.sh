#!/usr/bin/env bash
# 构建 Android APK（需要 Android SDK 与 JDK 17）。
# 首次使用请把 SDK 路径写入 local.properties：sdk.dir=/path/to/Android/Sdk
set -euo pipefail
cd "$(dirname "$0")"

gradle assembleDebug --no-daemon
mkdir -p dist
cp app/build/outputs/apk/debug/app-debug.apk dist/MCJE-ModConverter.apk
echo "已生成 dist/MCJE-ModConverter.apk"
