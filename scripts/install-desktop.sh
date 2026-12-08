#!/usr/bin/env bash
# Installs Jetty's desktop entry and icons for the current user (no root), per the freedesktop specs:
#   $XDG_DATA_HOME/applications/jetty.desktop   (Icon=jetty; StartupWMClass=jetty, the window's app id;
#                                                Exec is `jetty`'s absolute path: the desktop session's PATH often
#                                                lacks ~/.cargo/bin, which shell startup files add)
#   $XDG_DATA_HOME/icons/hicolor/<size>/apps/jetty.png, scalable/apps/jetty.svg, symbolic/apps/jetty-symbolic.svg
# Idempotent. `--uninstall` removes exactly those files. Refreshes the icon and desktop caches when the tools exist.
# Install the binaries first: cargo install --path apps/client && cargo install --path apps/server && cargo install --path apps/tray
set -euo pipefail
usage() { echo "usage: $0 [--uninstall]" >&2; exit 2; }
[ $# -le 1 ] || usage
mode=install
case "${1:-}" in
  "") ;;
  --uninstall) mode=uninstall ;;
  *) usage ;;
esac

src="$(cd "$(dirname "${BASH_SOURCE[0]}")/../assets/icons" && pwd)"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
apps="$data/applications"
hicolor="$data/icons/hicolor"

# Prints "<source> <destination>" for every icon file, relative to $src and $hicolor.
icon_files() {
  for s in 16 22 24 32 48 64 128 256 512; do echo "hicolor/${s}x${s}/apps/jetty.png ${s}x${s}/apps/jetty.png"; done
  echo "jetty.svg scalable/apps/jetty.svg"
  echo "jetty-symbolic.svg symbolic/apps/jetty-symbolic.svg"
}

refresh_caches() {
  # GTK desktops read the icon cache (-t: the user's hicolor has no index.theme); Plasma rescans on its own.
  if command -v gtk-update-icon-cache >/dev/null && [ -d "$hicolor" ]; then
    gtk-update-icon-cache --quiet --force --ignore-theme-index "$hicolor" || true
  fi
  if command -v update-desktop-database >/dev/null && [ -d "$apps" ]; then
    update-desktop-database --quiet "$apps" || true
  fi
}

if [ "$mode" = uninstall ]; then
  rm -f "$apps/jetty.desktop"
  while read -r _ dst; do rm -f "$hicolor/$dst"; done < <(icon_files)
  # A cache over an emptied tree would only be stale: drop it when no other icon is left.
  if [ -f "$hicolor/icon-theme.cache" ] && [ -z "$(find "$hicolor" -type f ! -name icon-theme.cache -print -quit)" ]; then
    rm -f "$hicolor/icon-theme.cache"
  fi
  refresh_caches
  echo "removed Jetty's desktop entry and icons from $data"
  exit 0
fi

bin="$(command -v jetty || true)"
case "$bin" in
  /*) ;;
  *) echo "install-desktop: jetty not found on PATH; install the binaries first:" >&2
     echo "  cargo install --path apps/client && cargo install --path apps/server && cargo install --path apps/tray" >&2
     exit 1 ;;
esac
# Exec quotes the path; refuse the characters the desktop entry spec would need escaped inside quotes.
case "$bin" in
  *[\"\`\$\\]* | *$'\n'*) echo "install-desktop: can't write $bin into Exec (it holds \", \`, \$ or \\)" >&2; exit 1 ;;
esac

while read -r from _; do
  [ -s "$src/$from" ] || { echo "install-desktop: missing $src/$from (run scripts/export-icons.sh)" >&2; exit 1; }
done < <(icon_files)
while read -r from dst; do
  install -D -m 0644 "$src/$from" "$hicolor/$dst"
done < <(icon_files)

mkdir -p "$apps"
cat >"$apps/jetty.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Jetty
Comment=Agent-aware terminal emulator
Exec="$bin"
Icon=jetty
Terminal=false
Categories=System;TerminalEmulator;
StartupWMClass=jetty
DESKTOP
refresh_caches
echo "wrote $apps/jetty.desktop and icons under $hicolor"
