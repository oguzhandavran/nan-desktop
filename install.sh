#!/bin/sh
# Build and install NaNDM (greetd greeter), NaNDE (Wayland compositor) and
# nanterm. Run from the repository root.
#
#   ./install.sh
#       build, install under /usr/local (sudo for the system files) and set
#       up this user (statusline, mimeapps, portal config, greetd PAM lines)
#
#   DESTDIR=/tmp/stage PREFIX=/usr NO_BUILD=1 ./install.sh
#       staged install for packages: no sudo, nothing in $HOME, no edits to
#       files already on the system. Every package (dist/arch, debian/,
#       dist/rpm, flake.nix) installs through this.
#
# Variables: PREFIX (/usr/local), SYSCONFDIR (/etc), DESTDIR (empty),
# STAGED (1: package mode without a DESTDIR, as Nix installs straight
# into $out), NO_BUILD (build unless 1), BIN_DIR (target/release), GREETER_USER
# (greeter; Debian's greetd uses _greetd, Fedora's greetd),
# SESSIONS_DIR (/usr/share/wayland-sessions),
# PORTALS_DIR (/usr/share/xdg-desktop-portal).
set -e
PREFIX=${PREFIX:-/usr/local}
SYSCONFDIR=${SYSCONFDIR:-/etc}
DESTDIR=${DESTDIR:-}
BIN_DIR=${BIN_DIR:-target/release}
GREETER_USER=${GREETER_USER:-greeter}
SESSIONS_DIR=${SESSIONS_DIR:-/usr/share/wayland-sessions}
PORTALS_DIR=${PORTALS_DIR:-/usr/share/xdg-desktop-portal}
SHARE="$PREFIX/share/nan-desktop"

[ -n "$DESTDIR" ] && STAGED=1
if [ "$STAGED" = 1 ] || [ "$(id -u)" = 0 ]; then
    SUDO=
else
    SUDO=sudo
fi

[ "$NO_BUILD" = 1 ] || cargo build --release

# install MODE SRC DEST: DEST is relative to DESTDIR
put() {
    $SUDO install -Dm"$1" "$2" "$DESTDIR$3"
}

# the same, with the /usr/local/bin paths inside pointed at $PREFIX/bin
put_fixed() {
    tmp=$(mktemp)
    sed -e "s|/usr/local/bin|$PREFIX/bin|g" -e "s|^user = \"greeter\"|user = \"$GREETER_USER\"|" "$2" >"$tmp"
    put "$1" "$tmp" "$3"
    rm -f "$tmp"
}

# programs
put 755 "$BIN_DIR/nandm" "$PREFIX/bin/nandm"
put 755 "$BIN_DIR/nande" "$PREFIX/bin/nande"
put 755 "$BIN_DIR/nanterm" "$PREFIX/bin/nanterm"
put_fixed 755 nande/data/nande-session "$PREFIX/bin/nande-session"
put 755 nande/data/nande-open "$PREFIX/bin/nande-open"
put 755 nande/data/nande-claude-statusline "$PREFIX/bin/nande-claude-statusline"

# nanterm's shell integration (OSC 133 prompt marks) for bash and zsh
put 644 nanterm/data/shell-integration.sh "$PREFIX/share/nanterm/shell-integration.sh"

# manual pages
put 644 docs/man/nande.1 "$PREFIX/share/man/man1/nande.1"
put 644 docs/man/nanterm.1 "$PREFIX/share/man/man1/nanterm.1"
put 644 docs/man/nande.toml.5 "$PREFIX/share/man/man5/nande.toml.5"
put 644 docs/man/nandm.8 "$PREFIX/share/man/man8/nandm.8"

# the session for login managers, and the lock screen's PAM service
put_fixed 644 nande/data/nande.desktop "$SESSIONS_DIR/nande.desktop"
put 644 dist/pam.d-nande "$SYSCONFDIR/pam.d/nande"

# systemd user units: the session target (graphical-session.target follows
# it) and NaNDE as a service for unit-based session managers
put 644 dist/systemd/nande-session.target "$PREFIX/lib/systemd/user/nande-session.target"
put_fixed 644 dist/systemd/nande.service "$PREFIX/lib/systemd/user/nande.service"
# the headless session for remote viewers (docs/REMOTE.md); nothing is
# enabled: `systemctl --user enable --now nande-vnc.socket`
put_fixed 644 dist/systemd/nande-headless.service "$PREFIX/lib/systemd/user/nande-headless.service"
put 644 dist/systemd/nande-vnc.socket "$PREFIX/lib/systemd/user/nande-vnc.socket"

# desktop entries: nanterm, and NaNDE's files, image viewer and editor as
# the default apps in NaNDE only
put 644 nanterm/data/nanterm.desktop "$PREFIX/share/applications/nanterm.desktop"
for f in nande/data/applications/*.desktop; do
    put 644 "$f" "$PREFIX/share/applications/$(basename "$f")"
done

# NaNDE as the xdg-desktop-portal backend: open / save dialogs in the files
# panel (FileChooser), screen sharing over PipeWire and screenshots with
# NaNDE's own picker (ScreenCast, Screenshot, Access); xdg-desktop-portal-wlr
# stays the fallback
put 644 dist/nande-portals.conf "$PORTALS_DIR/nande-portals.conf"
put 644 dist/nande.portal "$PORTALS_DIR/portals/nande.portal"

# samples and defaults
put 644 nande/data/config.toml "$SHARE/config.toml"
put 644 nande/data/theme.example.toml "$SHARE/theme.example.toml"
put_fixed 644 dist/greetd-config.toml "$SHARE/greetd-config.toml"
# a second seat (docs/MULTISEAT.md): samples only, copied by hand to /etc
put_fixed 644 dist/greetd-seat1-config.toml "$SHARE/multiseat/greetd-seat1-config.toml"
put 644 dist/pam.d-greetd-seat1.sample "$SHARE/multiseat/pam.d-greetd-seat1.sample"
put_fixed 644 dist/systemd/greetd-seat1.service "$SHARE/multiseat/greetd-seat1.service"
put 644 dist/xdpw-config "$SHARE/xdpw-config"
put 644 dist/nande-mimeapps.list "$SHARE/nande-mimeapps.list"
put 644 nandm/config.example.toml "$SHARE/nandm-config.example.toml"
put 644 README.md "$PREFIX/share/doc/nan-desktop/README.md"
put 644 docs/SECURITY-REVIEW.md "$PREFIX/share/doc/nan-desktop/SECURITY-REVIEW.md"

# NaNDM's state directory, made at boot by systemd-tmpfiles
tmp=$(mktemp)
printf 'd /var/cache/nandm 0755 %s %s -\n' "$GREETER_USER" "$GREETER_USER" >"$tmp"
put 644 "$tmp" "$PREFIX/lib/tmpfiles.d/nandm.conf"
rm -f "$tmp"

# NaNDM's configuration: never overwrite one that is there
if [ ! -f "$DESTDIR$SYSCONFDIR/nandm/config.toml" ]; then
    put 644 nandm/config.example.toml "$SYSCONFDIR/nandm/config.toml"
fi

if [ "$STAGED" = 1 ]; then
    echo "Staged under ${DESTDIR:-/} (prefix $PREFIX)."
    exit 0
fi

# ── this machine and this user only (not for packages) ──
install -Dm755 nande/data/nande-claude-statusline "$HOME/.local/bin/nande-claude-statusline"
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
[ -f "$HOME/.config/nande-mimeapps.list" ] || install -Dm644 dist/nande-mimeapps.list "$HOME/.config/nande-mimeapps.list"
[ -f "$HOME/.config/xdg-desktop-portal-wlr/config" ] || install -Dm644 dist/xdpw-config "$HOME/.config/xdg-desktop-portal-wlr/config"
sudo install -d -o "$GREETER_USER" -g "$GREETER_USER" /var/cache/nandm 2>/dev/null || true
echo
echo "Installed. To use NaNDM as the login screen:"
echo "  sudo cp $SHARE/greetd-config.toml /etc/greetd/config.toml"
echo "  sudo systemctl enable greetd   (disable your current display manager first)"
echo "Optional unlock pattern for the lockdown screen: sudo nandm --set-pattern"
