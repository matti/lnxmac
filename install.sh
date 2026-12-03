#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
BIN_SRC="${1:-$ROOT/target/release/lnxmac}"
EXT_UUID="lnxmac@matti.github.io"
EXT_DIR="$HOME/.local/share/gnome-shell/extensions/$EXT_UUID"
UNIT_DIR="$HOME/.config/systemd/user"

if [[ ! -x "$BIN_SRC" ]]; then
    echo "ERROR: binary not found at $BIN_SRC (build first with: cargo build --release)" >&2
    exit 1
fi

echo "==> Installing binary to ~/.local/bin/lnxmac"
mkdir -p "$HOME/.local/bin"
install -m 0755 "$BIN_SRC" "$HOME/.local/bin/lnxmac"

echo "==> Installing GNOME Shell extension $EXT_UUID"
mkdir -p "$EXT_DIR"
cp "$ROOT/gnome-extension/$EXT_UUID/metadata.json" "$EXT_DIR/"
cp "$ROOT/gnome-extension/$EXT_UUID/extension.js" "$EXT_DIR/"

echo "==> Installing systemd --user service"
mkdir -p "$UNIT_DIR"
cp "$ROOT/systemd/lnxmac.service" "$UNIT_DIR/lnxmac.service"
systemctl --user daemon-reload
systemctl --user enable lnxmac.service

echo "==> Installing udev rule (/dev/uinput) and adding user to input group (requires sudo)"
sudo install -m 0644 "$ROOT/systemd/99-lnxmac-uinput.rules" /etc/udev/rules.d/99-lnxmac-uinput.rules
sudo modprobe uinput || true
sudo udevadm control --reload-rules
sudo udevadm trigger /dev/uinput || true
if ! id -nG "$USER" | tr ' ' '\n' | grep -qx input; then
    sudo usermod -aG input "$USER"
    NEED_RELOGIN=1
else
    NEED_RELOGIN=0
fi

gnome-extensions enable "$EXT_UUID" 2>/dev/null || true

echo ""
echo "Done!"
echo "Log out and back in so GNOME Wayland loads the $EXT_UUID extension"
if [[ "$NEED_RELOGIN" -eq 1 ]]; then
    echo "and your input group membership takes effect."
fi
echo "After logging back in, verify with: lnxmac check"
echo "Start or restart the service with: systemctl --user restart lnxmac.service"
