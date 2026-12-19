#!/usr/bin/env bash
# 在 Linux 上交叉编译 Windows x64 EXE（需要 rustup target 与 mingw-w64）。
# 在 Windows 本机开发时不需要本脚本，直接 `cargo build --release` 即可。
set -euo pipefail
cd "$(dirname "$0")"

rustup target add x86_64-pc-windows-gnu
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc

cargo build --release --target x86_64-pc-windows-gnu
mkdir -p dist
cp target/x86_64-pc-windows-gnu/release/mcje-mod-converter.exe dist/MCJE-ModConverter.exe
echo "已生成 dist/MCJE-ModConverter.exe"
