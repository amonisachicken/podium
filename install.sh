#!/bin/sh
# Install Podium from a GitHub release, user-local and without sudo.
#
#   curl -fsSL https://raw.githubusercontent.com/amonisachicken/podium/main/install.sh | sh
#
# Options:
#   --no-autostart   do not preload Podium at login
#   --uninstall      remove the user-local installation
#   --help
set -eu

REPO="amonisachicken/podium"
ASSET="podium-launcher-x86_64-linux.tar.gz"
RELEASE_BASE="${PODIUM_RELEASE_BASE:-https://github.com/$REPO/releases/latest/download}"
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
APPS="$DATA_HOME/applications"
ICONS="$DATA_HOME/icons/hicolor"
METAINFO="$DATA_HOME/metainfo"
AUTOSTART="$CONFIG_HOME/autostart"
DESKTOP="$APPS/dev.podium.Podium.desktop"
AUTOSTART_FILE="$AUTOSTART/dev.podium.Podium.desktop"
METAINFO_FILE="$METAINFO/dev.podium.Podium.metainfo.xml"

no_autostart=0
uninstall=0

usage() {
    cat <<'USAGE'
Install Podium (user-local, no sudo).

Usage:
  install.sh [--no-autostart]
  install.sh --uninstall
  install.sh --help

The default install creates:
  ~/.local/bin/podium-launcher
  ~/.local/share/applications/dev.podium.Podium.desktop
  ~/.local/share/icons/hicolor/*/apps/dev.podium.Podium.*
  ~/.local/share/metainfo/dev.podium.Podium.metainfo.xml
  ~/.config/autostart/dev.podium.Podium.desktop   (preloads the launcher)

Set PODIUM_RELEASE_BASE to test against another release URL.
USAGE
}

fail() {
    printf 'install.sh: %s\n' "$*" >&2
    exit 1
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --no-autostart) no_autostart=1 ;;
        --uninstall) uninstall=1 ;;
        --help|-h) usage; exit 0 ;;
        *) fail "unknown option: $1 (try --help)" ;;
    esac
    shift
done

quit_running() {
    for executable in "$BIN_DIR/podium-launcher" "$BIN_DIR/podium"; do
        if [ -x "$executable" ]; then
            "$executable" quit >/dev/null 2>&1 || true
        fi
    done
}

remove_files() {
    rm -f "$BIN_DIR/podium-launcher" "$DESKTOP" "$AUTOSTART_FILE" "$METAINFO_FILE"
    for size in 32 64 128 256 512; do
        rm -f "$ICONS/${size}x${size}/apps/dev.podium.Podium.png"
    done
    rm -f "$ICONS/scalable/apps/dev.podium.Podium.svg"
}

refresh_caches() {
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -f -t "$ICONS" >/dev/null 2>&1 || true
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$APPS" >/dev/null 2>&1 || true
    fi
}

if [ "$uninstall" -eq 1 ]; then
    quit_running
    remove_files
    refresh_caches
    printf 'Podium removed from %s.\n' "$HOME"
    exit 0
fi

case "$(uname -s)" in
    Linux) ;;
    *) fail "Podium only supports Linux (Wayland)" ;;
esac

case "$(uname -m)" in
    x86_64|amd64) ;;
    *) fail "no prebuilt binary for $(uname -m); build from source instead" ;;
esac

command -v curl >/dev/null 2>&1 || fail "curl is required"
command -v tar >/dev/null 2>&1 || fail "tar is required"
command -v sha256sum >/dev/null 2>&1 || fail "sha256sum is required"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/podium.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT INT TERM HUP

printf 'Downloading Podium from %s\n' "$RELEASE_BASE"
curl -fsSL --retry 3 -o "$tmp/$ASSET" "$RELEASE_BASE/$ASSET"
curl -fsSL --retry 3 -o "$tmp/$ASSET.sha256" "$RELEASE_BASE/$ASSET.sha256"
(cd "$tmp" && sha256sum -c --status "$ASSET.sha256") || fail "checksum verification failed"
tar -xzf "$tmp/$ASSET" -C "$tmp"
[ -x "$tmp/podium-launcher" ] || fail "the release archive does not contain podium-launcher"

quit_running
mkdir -p "$BIN_DIR" "$APPS" "$ICONS" "$METAINFO" "$AUTOSTART"
install -m 755 "$tmp/podium-launcher" "$BIN_DIR/podium-launcher"

if [ -d "$tmp/hicolor" ]; then
    cp -R "$tmp/hicolor/." "$ICONS/"
fi
if [ -f "$tmp/dev.podium.Podium.metainfo.xml" ]; then
    install -m 644 "$tmp/dev.podium.Podium.metainfo.xml" "$METAINFO_FILE"
fi

cat > "$DESKTOP" <<DESKTOP_ENTRY
[Desktop Entry]
Type=Application
Version=1.0
Name=Podium
Name[zh_CN]=Podium 启动台
GenericName=Application Launcher
GenericName[zh_CN]=应用启动台
Comment=Launchpad-style application launcher for Wayland
Comment[zh_CN]=Wayland 下的 Launchpad 风格应用启动台
Exec="$BIN_DIR/podium-launcher" toggle
Icon=dev.podium.Podium
Terminal=false
Categories=Utility;GTK;
Keywords=launcher;launchpad;apps;applications;启动台;应用;
StartupNotify=false
DESKTOP_ENTRY
chmod 644 "$DESKTOP"

if [ "$no_autostart" -eq 1 ]; then
    rm -f "$AUTOSTART_FILE"
else
    cat > "$AUTOSTART_FILE" <<AUTOSTART_ENTRY
[Desktop Entry]
Type=Application
Name=Podium service
Name[zh_CN]=Podium 后台服务
Comment=Preload the Podium launcher at login
Comment[zh_CN]=登录时预加载 Podium 启动台
Exec="$BIN_DIR/podium-launcher" service
Icon=dev.podium.Podium
Terminal=false
NoDisplay=true
X-GNOME-Autostart-enabled=true
X-GNOME-Autostart-Delay=2
AUTOSTART_ENTRY
    chmod 644 "$AUTOSTART_FILE"
fi

refresh_caches

printf '\nPodium installed:\n'
printf '  launcher: %s\n' "$BIN_DIR/podium-launcher"
printf '  desktop:  %s\n' "$DESKTOP"
if [ "$no_autostart" -eq 1 ]; then
    printf '  autostart: disabled\n'
else
    printf '  autostart: %s\n' "$AUTOSTART_FILE"
fi
printf '\nOpen "Podium" from the application menu, or run:\n'
printf '  %s toggle\n' "$BIN_DIR/podium-launcher"
printf 'Bind that command to a key in your desktop settings for a global shortcut.\n'
