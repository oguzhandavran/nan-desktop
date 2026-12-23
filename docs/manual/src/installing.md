# Installing

## From a package

- Arch Linux: the PKGBUILD in `dist/aur/`.
- Debian and Ubuntu: `dpkg-buildpackage -us -uc -b` in the source tree.
- Fedora: `dist/rpm/nan-desktop.spec`.
- Nix: `nix build github:oguzhandavran/nan-desktop`; on NixOS set
  `programs.nande.enable = true` from `nixosModules.default`.

## From the source tree

You need Rust, greetd (for the login screen) and xwayland-satellite (for X11
programs). Media keys use `wpctl`, `brightnessctl` and `playerctl`; the wifi,
bluetooth and sound panels use `nmcli`, `bluetoothctl` and `pactl`.

```sh
./install.sh
```

This builds `nande`, `nandm` and `nanterm` and installs them with the
session file, the man pages and the default configuration.

## Starting it

Pick **NaNDE** in NaNDM or in any login manager that lists
`/usr/share/wayland-sessions`. To try it without logging out, start `nande`
inside your current session: it opens as a window (the mod key is then Alt).
