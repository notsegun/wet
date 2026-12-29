#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "Building wet for Fedora Linux (release)..."
cargo build --release -p wet-desktop

BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
ICON_SVG_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"
ICON_PNG_DIR="$HOME/.local/share/icons/hicolor/256x256/apps"
FONT_DIR="$HOME/.local/share/fonts/wet"

mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_SVG_DIR" "$ICON_PNG_DIR" "$FONT_DIR"

install -m 0755 target/release/wet "$BIN_DIR/wet"
install -m 0644 desktop/assets/run.ntsn.wet.svg "$ICON_SVG_DIR/run.ntsn.wet.svg"
install -m 0644 desktop/assets/wet-256.png "$ICON_PNG_DIR/run.ntsn.wet.png"
install -m 0644 brand/fonts/URWGothic-Book.otf "$FONT_DIR/URWGothic-Book.otf"
install -m 0644 brand/fonts/URWGothic-Demi.otf "$FONT_DIR/URWGothic-Demi.otf"

sed "s|^Exec=wet$|Exec=$BIN_DIR/wet|" desktop/assets/run.ntsn.wet.desktop \
  > "$APP_DIR/run.ntsn.wet.desktop"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APP_DIR" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" || true
command -v fc-cache >/dev/null 2>&1 && fc-cache -f "$FONT_DIR" || true

echo "Installed wet to $BIN_DIR/wet"
