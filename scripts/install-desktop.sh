#!/usr/bin/env bash
# Writes ~/.local/share/applications/jetty.desktop (idempotent: rewrites the same content).
# Install the binaries first: cargo install --path apps/client && cargo install --path apps/server
set -euo pipefail
dir="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$dir"
cat >"$dir/jetty.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Jetty
Comment=Agent-aware terminal emulator
Exec=jetty
Terminal=false
Categories=System;TerminalEmulator;
StartupWMClass=jetty
DESKTOP
echo "wrote $dir/jetty.desktop"
