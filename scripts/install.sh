#!/bin/bash
# One-time setup / upgrade script for UziWatch (Rust).
set -euo pipefail

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

echo "=== 1. Generating tray icons ==="
if command -v python3 >/dev/null 2>&1 && [[ -f "${PROJECT_ROOT}/icons/generate_icons.py" ]]; then
  /usr/bin/python3 "${PROJECT_ROOT}/icons/generate_icons.py"
fi

echo "=== 2. Building UziWatch Rust release binary ==="
(cd "${PROJECT_ROOT}" && cargo build --release)

echo "=== 3. Installing CLI/daemon binary to ~/.local/bin/uziwatch ==="
mkdir -p "$HOME/.local/bin"
rm -f "$HOME/.local/bin/uziplex" "$HOME/.local/bin/uziwatch"
install -m 0755 "${PROJECT_ROOT}/target/release/uziwatch" "$HOME/.local/bin/uziwatch"

echo "=== 4. Migrating config (if needed) ==="
mkdir -p "$HOME/.config/uziwatch"
if [[ ! -f "$HOME/.config/uziwatch/config.json" && -f "$HOME/.config/uziplex/config.json" ]]; then
  cp "$HOME/.config/uziplex/config.json" "$HOME/.config/uziwatch/config.json"
  echo "Migrated ~/.config/uziplex/config.json -> ~/.config/uziwatch/config.json"
fi
if [[ ! -f "$HOME/.config/uziwatch/plex-icon.png" && -f "$HOME/.config/uziplex/plex-icon.png" ]]; then
  cp "$HOME/.config/uziplex/plex-icon.png" "$HOME/.config/uziwatch/plex-icon.png"
fi

echo "=== 5. Installing and restarting uziwatch.service (user daemon + tray) ==="
mkdir -p "$HOME/.config/systemd/user"
if systemctl --user is-active --quiet uziplex.service 2>/dev/null; then
  systemctl --user stop uziplex.service
fi
if systemctl --user is-enabled --quiet uziplex.service 2>/dev/null; then
  systemctl --user disable uziplex.service
fi
rm -f "$HOME/.config/systemd/user/uziplex.service"

cp "${PROJECT_ROOT}/uziwatch.service" "$HOME/.config/systemd/user/uziwatch.service"
systemctl --user daemon-reload
systemctl --user enable --now uziwatch.service
systemctl --user restart uziwatch.service

echo ""
echo "=== UziWatch installation complete! ==="
"$HOME/.local/bin/uziwatch" check || true
