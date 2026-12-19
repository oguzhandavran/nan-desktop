#!/bin/sh
# Build and install NaNDM (greetd greeter) and NaNDE (Wayland compositor).
# Run from the repository root. Uses sudo for the system files.
set -e
cargo build --release
sudo install -Dm755 target/release/nandm /usr/local/bin/nandm
sudo install -Dm755 target/release/nande /usr/local/bin/nande
sudo install -Dm755 nande/data/nande-session /usr/local/bin/nande-session
install -Dm755 nande/data/nande-claude-statusline "$HOME/.local/bin/nande-claude-statusline"
sudo install -Dm644 nande/data/nande.desktop /usr/share/wayland-sessions/nande.desktop
sudo install -Dm644 dist/pam.d-nande /etc/pam.d/nande
# screen sharing / screenshots through xdg-desktop-portal-wlr
sudo install -Dm644 dist/nande-portals.conf /usr/share/xdg-desktop-portal/nande-portals.conf
[ -f "$HOME/.config/xdg-desktop-portal-wlr/config" ] || install -Dm644 dist/xdpw-config "$HOME/.config/xdg-desktop-portal-wlr/config"
[ -f /etc/nandm/config.toml ] || sudo install -Dm644 nandm/config.example.toml /etc/nandm/config.toml
sudo install -d -o greeter -g greeter /var/cache/nandm 2>/dev/null || true
echo
echo "Installed. To use NaNDM as the login screen:"
echo "  sudo cp dist/greetd-config.toml /etc/greetd/config.toml"
echo "  sudo systemctl enable greetd   (disable your current display manager first)"
echo "Optional unlock pattern for the lockdown screen: sudo nandm --set-pattern"
