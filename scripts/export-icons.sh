#!/usr/bin/env bash
# Regenerates the committed PNG exports of assets/icons/jetty.svg (the hicolor sizes desktops look up).
# Run after editing the SVG, then commit the PNGs. Needs rsvg-convert (librsvg).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../assets/icons"
command -v rsvg-convert >/dev/null || { echo "export-icons: rsvg-convert not found (install librsvg)" >&2; exit 2; }
for s in 16 22 24 32 48 64 128 256 512; do
  mkdir -p "hicolor/${s}x${s}/apps"
  rsvg-convert --width "$s" --height "$s" jetty.svg --output "hicolor/${s}x${s}/apps/jetty.png"
done
echo "exported $(pwd)/hicolor"
