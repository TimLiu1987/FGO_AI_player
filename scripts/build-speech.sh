#!/bin/sh
# 編譯 macOS 語音輔助程式，放到 Tauri 與命令列都找得到的位置。
set -e
cd "$(dirname "$0")/.."
[ "$(uname)" = Darwin ] || exit 0
src=native/macos/aifgo-speech.swift
out="apps/desktop/src-tauri/binaries/aifgo-speech-$(rustc --print host-tuple)"
mkdir -p "$(dirname "$out")" target/debug
if [ "$src" -nt "$out" ]; then
  swiftc -parse-as-library -O -o "$out" "$src"
fi
cp "$out" target/debug/aifgo-speech
