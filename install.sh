#!/bin/sh
# Mussie installer: downloads the latest release into ~/.local and adds a
# menu entry. Re-run it to update; run with --uninstall to remove.
set -eu

REPO="nikitapolakov547-cloud/mussie"
APP_ID="io.github.nikitapolakov547_cloud.Mussie"
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[33m  !\033[0m %s\n' "$*"; }

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$BIN_DIR/mussie" \
        "$DATA_DIR/applications/$APP_ID.desktop" \
        "$DATA_DIR/icons/hicolor/scalable/apps/$APP_ID.svg"
    say "Mussie removed. Your music, playlists and cache were left untouched."
    exit 0
fi

case "$(uname -m)" in
    x86_64 | amd64) ARCH=x86_64 ;;
    *) echo "Prebuilt binaries are x86_64 only. Build from source: https://github.com/$REPO#build-from-source" >&2; exit 1 ;;
esac

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

URL="https://github.com/$REPO/releases/latest/download/mussie-$ARCH-linux.tar.gz"
say "Downloading $URL"
if command -v curl >/dev/null 2>&1; then
    curl -fL --progress-bar "$URL" -o "$TMP/mussie.tar.gz"
else
    wget -q --show-progress "$URL" -O "$TMP/mussie.tar.gz"
fi
tar -xzf "$TMP/mussie.tar.gz" -C "$TMP"

say "Installing to $BIN_DIR"
install -Dm755 "$TMP/mussie/mussie" "$BIN_DIR/mussie"
install -Dm644 "$TMP/mussie/$APP_ID.desktop" "$DATA_DIR/applications/$APP_ID.desktop"
install -Dm644 "$TMP/mussie/$APP_ID.svg" "$DATA_DIR/icons/hicolor/scalable/apps/$APP_ID.svg"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$DATA_DIR/applications" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -qf "$DATA_DIR/icons/hicolor" 2>/dev/null || true

# Runtime pieces the binary cannot bundle.
missing=""
command -v gst-inspect-1.0 >/dev/null 2>&1 || missing="$missing gstreamer"
if command -v gst-inspect-1.0 >/dev/null 2>&1; then
    gst-inspect-1.0 playbin3 >/dev/null 2>&1 || gst-inspect-1.0 playbin >/dev/null 2>&1 || missing="$missing gst-plugins-base"
    gst-inspect-1.0 mpegaudioparse >/dev/null 2>&1 || missing="$missing gst-plugins-good"
    gst-inspect-1.0 avdec_aac >/dev/null 2>&1 || missing="$missing gst-libav"
fi
command -v yt-dlp >/dev/null 2>&1 || missing="$missing yt-dlp"
command -v ffmpeg >/dev/null 2>&1 || missing="$missing ffmpeg"
[ -d /usr/share/icons/Adwaita ] || missing="$missing adwaita-icon-theme"

if [ -n "$missing" ]; then
    warn "Not found:$missing"
    warn "Arch:          sudo pacman -S --needed gstreamer gst-plugins-base gst-plugins-good gst-libav yt-dlp ffmpeg adwaita-icon-theme"
    warn "Debian/Ubuntu: sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-libav yt-dlp ffmpeg adwaita-icon-theme"
    warn "Fedora:        sudo dnf install gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-libav yt-dlp ffmpeg adwaita-icon-theme"
fi

case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) warn "$BIN_DIR is not in PATH; start Mussie from the app menu or add it to PATH." ;;
esac

say "Done. Launch \"Mussie\" from your app menu or run: mussie"
