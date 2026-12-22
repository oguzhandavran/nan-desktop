#!/bin/sh
# Build and install NaNDM (greetd greeter) and NaNDE (Wayland compositor).
# Run from the repository root. Uses sudo for the system files.
set -e
cargo build --release
sudo install -Dm755 target/release/nandm /usr/local/bin/nandm
sudo install -Dm755 target/release/nande /usr/local/bin/nande
sudo install -Dm755 target/release/nanterm /usr/local/bin/nanterm
sudo install -Dm644 nanterm/data/nanterm.desktop /usr/local/share/applications/nanterm.desktop
sudo install -Dm644 dist/man/nande.1 /usr/local/share/man/man1/nande.1
sudo install -Dm644 dist/man/nanterm.1 /usr/local/share/man/man1/nanterm.1
sudo install -Dm755 nande/data/nande-session /usr/local/bin/nande-session
sudo install -Dm755 nande/data/nande-open /usr/local/bin/nande-open
install -Dm755 nande/data/nande-claude-statusline "$HOME/.local/bin/nande-claude-statusline"
sudo install -Dm644 nande/data/nande.desktop /usr/share/wayland-sessions/nande.desktop
sudo install -Dm644 dist/systemd/nande-session.target /usr/lib/systemd/user/nande-session.target
sudo install -Dm644 dist/systemd/nande.service /usr/lib/systemd/user/nande.service
sudo install -Dm644 dist/pam.d-nande /etc/pam.d/nande
# unlock the GNOME keyring (browser and mail passwords) with the login password
if [ -f /etc/pam.d/greetd ] && ! grep -q pam_gnome_keyring /etc/pam.d/greetd; then
    sudo sed -i -e '/^auth.*system-local-login/a auth       optional     pam_gnome_keyring.so' \
        -e '/^session.*system-local-login/a session    optional     pam_gnome_keyring.so auto_start' /etc/pam.d/greetd
fi
# fingerprint at login (NaNDM shows fprintd's prompts); the lock screen
# talks to fprintd itself
if [ -f /etc/pam.d/greetd ] && ls /usr/lib*/security/pam_fprintd.so /lib*/security/pam_fprintd.so >/dev/null 2>&1 \
    && ! grep -q pam_fprintd /etc/pam.d/greetd; then
    sudo sed -i '0,/^auth/s//auth       sufficient   pam_fprintd.so\nauth/' /etc/pam.d/greetd
fi
# screen sharing / screenshots through xdg-desktop-portal-wlr
sudo install -Dm644 dist/nande-portals.conf /usr/share/xdg-desktop-portal/nande-portals.conf
# open / save dialogs in NaNDE's files panel (FileChooser portal)
sudo install -Dm644 dist/nande.portal /usr/share/xdg-desktop-portal/portals/nande.portal
# NaNDE's files, image viewer and editor as the default apps, in NaNDE only
for f in nande/data/applications/*.desktop; do
    sudo install -Dm644 "$f" "/usr/local/share/applications/$(basename "$f")"
done
[ -f "$HOME/.config/nande-mimeapps.list" ] || install -Dm644 dist/nande-mimeapps.list "$HOME/.config/nande-mimeapps.list"
[ -f "$HOME/.config/xdg-desktop-portal-wlr/config" ] || install -Dm644 dist/xdpw-config "$HOME/.config/xdg-desktop-portal-wlr/config"
[ -f /etc/nandm/config.toml ] || sudo install -Dm644 nandm/config.example.toml /etc/nandm/config.toml
sudo install -d -o greeter -g greeter /var/cache/nandm 2>/dev/null || true
echo
echo "Installed. To use NaNDM as the login screen:"
echo "  sudo cp dist/greetd-config.toml /etc/greetd/config.toml"
echo "  sudo systemctl enable greetd   (disable your current display manager first)"
echo "Optional unlock pattern for the lockdown screen: sudo nandm --set-pattern"
