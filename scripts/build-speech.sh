#!/bin/sh
# 編譯 macOS 語音輔助程式，放到 Tauri 與命令列都找得到的位置。
set -e
cd "$(dirname "$0")/.."
[ "$(uname)" = Darwin ] || exit 0
src=native/macos/aifgo-speech.swift
conf=apps/desktop/src-tauri/tauri.macos.conf.json
host=$(rustc --print host-tuple)
out="apps/desktop/src-tauri/binaries/aifgo-speech-$host"
mkdir -p "$(dirname "$out")" target/debug
if [ "$src" -nt "$out" ] || [ scripts/build-speech.sh -nt "$out" ] || [ "$conf" -nt "$out" ]; then
  # 最低系統版本和 App 相同；Swift 把 aarch64 稱為 arm64
  arch=$(echo "${host%%-*}" | sed 's/aarch64/arm64/')
  min=$(plutil -extract bundle.macOS.minimumSystemVersion raw "$conf")
  swiftc -parse-as-library -O -target "$arch-apple-macosx$min" -file-prefix-map "$PWD=/aifgo" -o "$out" "$src"
fi
# 先刪除再複製：直接覆寫執行過的檔案，macOS 會因簽章快取不符而拒絕執行
rm -f target/debug/aifgo-speech
cp "$out" target/debug/aifgo-speech
