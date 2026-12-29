#!/usr/bin/env sh
set -eu

VERSION="2.0.3"
URL="https://wet.ntsn.run/download/linux?v=2.0.3"
EXPECTED_SHA256="5924e8c29d6da496bdb4b2c40ae05db2c21e0966ae5b9d021d59e34481e53974"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

echo "downloading wet $VERSION for fedora linux (x86_64)..."
curl -fsSL "$URL" -o "$TMP/wet.tar.gz"

ACTUAL_SHA256="$(sha256sum "$TMP/wet.tar.gz" | awk '{print $1}')"
if [ "$ACTUAL_SHA256" != "$EXPECTED_SHA256" ]; then
  echo "checksum mismatch: expected $EXPECTED_SHA256, got $ACTUAL_SHA256" >&2
  exit 1
fi

tar -xzf "$TMP/wet.tar.gz" -C "$TMP"
SRC="$TMP/wet-linux-x86_64"

BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
ICON_SVG_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"
ICON_PNG_DIR="$HOME/.local/share/icons/hicolor/256x256/apps"
FONT_DIR="$HOME/.local/share/fonts/wet"

mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_SVG_DIR" "$ICON_PNG_DIR" "$FONT_DIR"

install -m 0755 "$SRC/wet" "$BIN_DIR/wet"
install -m 0644 "$SRC/run.ntsn.wet.svg" "$ICON_SVG_DIR/run.ntsn.wet.svg"
install -m 0644 "$SRC/wet-256.png" "$ICON_PNG_DIR/run.ntsn.wet.png"
install -m 0644 "$SRC/URWGothic-Book.otf" "$FONT_DIR/URWGothic-Book.otf"
install -m 0644 "$SRC/URWGothic-Demi.otf" "$FONT_DIR/URWGothic-Demi.otf"

sed "s|^Exec=wet$|Exec=$BIN_DIR/wet|" "$SRC/run.ntsn.wet.desktop" \
  > "$APP_DIR/run.ntsn.wet.desktop"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APP_DIR" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" || true
command -v fc-cache >/dev/null 2>&1 && fc-cache -f "$FONT_DIR" || true

echo ""
echo "installed wet $VERSION to $BIN_DIR/wet"
echo "launch from your application menu or run: $BIN_DIR/wet"
