#!/usr/bin/env bash
# Installs Jetty for the current user (no root): every binary with `cargo install --locked` from this checkout
# (`jetty`, `jetty-server`, `jetty-tray`; the server starts `jetty-tray` from its own directory), then the desktop
# entry and icons (scripts/install-desktop.sh). Run it again after pulling to upgrade.
# `--uninstall` removes the binaries and the desktop files. A running server keeps its old build until restarted.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# "<path under apps/> <package>" for every binary Jetty ships.
apps() {
  echo "client jetty-client-app"
  echo "server jetty-server-app"
  echo "tray jetty-tray-app"
}
# Sourced (by scripts/check.sh and scripts/bench-common.sh), this file only defines `apps`.
[[ "${BASH_SOURCE[0]}" != "$0" ]] && return 0
usage() { echo "usage: $0 [--uninstall]" >&2; exit 2; }
[ $# -le 1 ] || usage
mode=install
case "${1:-}" in
  "") ;;
  --uninstall) mode=uninstall ;;
  *) usage ;;
esac

if [ "$mode" = uninstall ]; then
  while read -r _ pkg; do
    cargo uninstall "$pkg" || echo "install: $pkg was not installed" >&2
  done < <(apps)
  bash "$root/scripts/install-desktop.sh" --uninstall
  exit 0
fi

while read -r dir _; do
  cargo install --locked --path "$root/apps/$dir"
done < <(apps)
# Where `cargo install` puts `jetty`: cargo's root is CARGO_INSTALL_ROOT, else CARGO_HOME, else ~/.cargo. (A cargo
# config `install.root` is not read.) The desktop entry names exactly this file, whatever else on PATH is `jetty`.
jetty="${CARGO_INSTALL_ROOT:-${CARGO_HOME:-$HOME/.cargo}}/bin/jetty"
if [ ! -f "$jetty" ] || [ ! -x "$jetty" ]; then
  echo "install: cargo did not leave an executable at $jetty" >&2
  exit 1
fi
bash "$root/scripts/install-desktop.sh" --bin "$jetty"

if pids="$(pgrep -x jetty-server)"; then
  echo "install: jetty-server is running (pid ${pids//$'\n'/ }) on its old build; restart it to use the new one"
  echo "  (restarting ends its terminals)."
fi
echo "installed Jetty"
