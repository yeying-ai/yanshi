#!/usr/bin/env bash
# ==============================================================================
# Build and install YanShi.app into /Applications on macOS.
#
# Usage:
#   ./scripts/install_desktop.sh               # Build release .app bundle and install to /Applications
#   ./scripts/install_desktop.sh --skip-build  # Install existing built YanShi.app without rebuilding
#   ./scripts/install_desktop.sh --open        # Launch YanShi.app after installation
#   ./scripts/install_desktop.sh --dest <dir>  # Override destination directory (default: /Applications)
# ==============================================================================
set -euo pipefail

REPO_DIR="$(cd "$(dirname "$0")/.." && pwd)"
MANIFEST_PATH="${REPO_DIR}/yanshi-desktop/Cargo.toml"
APP_NAME="YanShi.app"
DEST_DIR="${DEST_DIR:-/Applications}"
DO_BUILD=1
OPEN_AFTER=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build)
      DO_BUILD=0
      shift
      ;;
    --open)
      OPEN_AFTER=1
      shift
      ;;
    --dest)
      [[ $# -ge 2 ]] || { echo "Error: --dest requires a directory path" >&2; exit 2; }
      DEST_DIR="$2"
      shift 2
      ;;
    --dest=*)
      DEST_DIR="${1#*=}"
      shift
      ;;
    -h|--help)
      sed -n '2,10p' "$0"
      exit 0
      ;;
    *)
      echo "Unknown argument: $1 (use --help for usage)" >&2
      exit 2
      ;;
  esac
done

log() {
  printf "\n\033[1;34m==> [%s] %s\033[0m\n" "$(date '+%H:%M:%S')" "$*"
}

ok() {
  printf "\033[1;32m✓ %s\033[0m\n" "$*"
}

err() {
  printf "\033[1;31m✗ %s\033[0m\n" "$*" >&2
}

if [[ "$(uname -s)" != "Darwin" ]]; then
  err "install_desktop.sh only targets macOS (.app -> /Applications)."
  exit 1
fi

if [[ "$DO_BUILD" -eq 1 ]]; then
  log "Building release macOS bundle (${APP_NAME}) with Dioxus 0.7 Web UI"
  (cd "${REPO_DIR}/yanshi-desktop" && cargo tauri build --bundles app)
  ok "Built ${APP_NAME}"
fi

resolve_target_dir() {
  if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
    printf '%s\n' "$CARGO_TARGET_DIR"
    return
  fi
  cargo metadata --manifest-path "$MANIFEST_PATH" --no-deps --format-version 1 \
    | python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])'
}

TARGET_DIR="$(resolve_target_dir)"
SRC_APP="${TARGET_DIR}/release/bundle/macos/${APP_NAME}"

if [[ ! -d "$SRC_APP" ]]; then
  err "Bundle not found at: ${SRC_APP}"
  err "Run ./scripts/install_desktop.sh without --skip-build first."
  exit 1
fi

mkdir -p "$DEST_DIR"
if [[ ! -w "$DEST_DIR" ]]; then
  err "Destination directory is not writable: ${DEST_DIR}"
  err "Re-run with elevated permissions (e.g. sudo ./scripts/install_desktop.sh --skip-build) or pass --dest ~/Applications."
  exit 1
fi

DEST_APP="${DEST_DIR}/${APP_NAME}"
LEGACY_APP="${DEST_DIR}/Yanshi Studio.app"
verify_identity() {
  local plist="$1/Contents/Info.plist"
  if [[ -L "$1" || ! -f "$plist" ]] ||
     [[ "$(plutil -extract CFBundleIdentifier raw "$plist")" != io.yanshi.studio ]] ||
     [[ "$(plutil -extract CFBundleExecutable raw "$plist")" != yanshi-studio ]]; then
    err "Unexpected bundle identity: $1"
    exit 1
  fi
}

STAGE="$(mktemp -d "$DEST_DIR/.YanShi-stage.XXXXXXXX")"
STAGING_APP="$STAGE/$APP_NAME"
BACKUP=""
cleanup_staging() {
  if [[ -n "$BACKUP" && ! -e "$DEST_APP" ]]; then
    for original in "$DEST_APP" "$LEGACY_APP"; do
      if [[ -d "$BACKUP/${original##*/}" && ! -e "$original" ]]; then
        mv "$BACKUP/${original##*/}" "$original" || err "Recover previous app from $BACKUP"
      fi
    done
  fi
  rm -rf "$STAGE"
}
trap cleanup_staging EXIT

log "Staging ${APP_NAME} into ${DEST_DIR}"
ditto "$SRC_APP" "$STAGING_APP"
verify_identity "$STAGING_APP"
if [[ "$(plutil -extract CFBundleName raw "$STAGING_APP/Contents/Info.plist")" != YanShi ]]; then
  err "Rebuild the bundle with productName YanShi."
  exit 1
fi

INNER_BIN="${STAGING_APP}/Contents/MacOS/yanshi-studio"
if [[ ! -x "$INNER_BIN" ]]; then
  err "Missing executable inside staged bundle: ${INNER_BIN}"
  exit 1
fi
"$INNER_BIN" --help >/dev/null
ok "Verified staged Mach-O binary (${INNER_BIN})"

for original in "$DEST_APP" "$LEGACY_APP"; do
  if [[ -e "$original" || -L "$original" ]]; then
    verify_identity "$original"
    if pgrep -x yanshi-studio >/dev/null; then
      err "Finish active runs and quit YanShi before upgrading."
      exit 1
    fi
  fi
done

for original in "$DEST_APP" "$LEGACY_APP"; do
  if [[ -d "$original" ]]; then
    if [[ -z "$BACKUP" ]]; then
      BACKUP="$(mktemp -d "$DEST_DIR/.YanShi-backup.XXXXXXXX")"
      log "Keeping previous app in $BACKUP"
    fi
    mv "$original" "$BACKUP/"
  fi
done
mv "$STAGING_APP" "$DEST_APP"

LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
if [[ "$DEST_DIR" == /Applications && -x "$LSREGISTER" ]]; then
  "$LSREGISTER" -f "$DEST_APP" >/dev/null 2>&1 || true
fi

ok "Installed ${DEST_APP}"

if [[ "$OPEN_AFTER" -eq 1 ]]; then
  log "Launching ${DEST_APP}"
  open "$DEST_APP"
fi
