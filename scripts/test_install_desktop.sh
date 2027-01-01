#!/usr/bin/env bash
# Exercise a staged macOS upgrade without registering or touching installed apps.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$(uname -s)" == Darwin ]] || exit 0
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
export CARGO_TARGET_DIR="$tmp/target"
bundle="$CARGO_TARGET_DIR/release/bundle/macos/YanShi.app"
dest="$tmp/apps"
old="$dest/Yanshi Studio.app"
mkdir -p "$bundle/Contents/MacOS" "$dest"
printf '#!/bin/bash\n[[ "$1" == --help ]]\n' >"$bundle/Contents/MacOS/yanshi-studio"
chmod +x "$bundle/Contents/MacOS/yanshi-studio"
plist="$bundle/Contents/Info.plist"
plutil -create xml1 "$plist"
plutil -insert CFBundleIdentifier -string io.yanshi.studio "$plist"
plutil -insert CFBundleExecutable -string yanshi-studio "$plist"
plutil -insert CFBundleName -string YanShi "$plist"
install_bundle() {
  ./scripts/install_desktop.sh --dest "$dest" --skip-build
}

install_bundle
mv "$dest/YanShi.app" "$old"
touch "$old/previous"
plutil -replace CFBundleName -string 'Yanshi Studio' "$old/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string unrelated "$old/Contents/Info.plist"
if install_bundle; then exit 1; fi
test -f "$old/previous"
plutil -replace CFBundleIdentifier -string io.yanshi.studio "$old/Contents/Info.plist"

# Fail only the final rename and check that the original package is restored.
mkdir "$tmp/bin"
cat >"$tmp/bin/mv" <<'SH'
#!/bin/bash
if [[ "$2" == */YanShi.app ]]; then exit 1; fi
exec /bin/mv "$@"
SH
chmod +x "$tmp/bin/mv"
if PATH="$tmp/bin:$PATH" install_bundle; then exit 1; fi
test -f "$old/previous"
install_bundle
test -f "$dest/YanShi.app/Contents/Info.plist"
test ! -e "$old"
test -f "$dest"/.YanShi-backup.*/"Yanshi Studio.app/previous"
