#!/bin/sh
# 打包可公開下載的 macOS App：release 打包、檢查、壓縮。任何一項失敗就結束。
set -eu
cd "$(dirname "$0")/.."
root=$PWD
app=target/release/bundle/macos/AiFGO.app
fail() { echo "失敗：$*" >&2; exit 1; }

# 執行檔不可留下這台電腦的路徑。後面的規則優先；參數以 0x1f 分隔，路徑可含空格
CARGO_ENCODED_RUSTFLAGS=$(printf -- '--remap-path-prefix=%s=%s\037' "$HOME" /home "$root" /aifgo "${CARGO_HOME:-$HOME/.cargo}" /cargo)
export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS%?}"
rm -rf "$app"
(cd apps/desktop && pnpm tauri build)

echo "檢查簽章"
codesign --verify --deep --strict --verbose=2 "$app"

min=$(plutil -extract LSMinimumSystemVersion raw "$app/Contents/Info.plist")
echo "檢查最低系統版本（App 為 ${min}）"
for f in "$app"/Contents/MacOS/*; do
  got=$(vtool -show-build "$f" | awk '$1 == "minos" { print $2 }' | sort -V | tail -1)
  echo "  $(basename "$f")：$got"
  [ -n "$got" ] || fail "讀不到 $f 的最低系統版本"
  [ "$(printf '%s\n' "$got" "$min" | sort -V | tail -1)" = "$min" ] || fail "$f 需要 macOS $got"
done

echo "檢查本機路徑"
found=0
LC_ALL=C grep -rlaF -e "$HOME" -e "$root" "$app" || found=$?
[ "$found" = 1 ] || fail "上列檔案含有本機路徑，或無法讀取"

version=$(plutil -extract version raw apps/desktop/src-tauri/tauri.conf.json)
arch=$(lipo -archs "$app/Contents/MacOS/aifgo-desktop" | tr ' ' -)
zip=target/AiFGO-$version-macos-$arch.zip
rm -f "$zip"
ditto -c -k --keepParent "$app" "$zip"

echo "檢查解壓縮後的簽章"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
ditto -x -k "$zip" "$tmp"
codesign --verify --deep --strict --verbose=2 "$tmp/AiFGO.app"

echo "完成：$zip"
shasum -a 256 "$zip"
