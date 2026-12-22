# Packages and releases

Every package installs through `install.sh` in staged mode, so they all
ship the same files: the three programs, `nande-session` and
`nande-open`, the session entry, the lock screen's PAM file, the
desktop entries, the portal files, the four man pages, the samples
under `share/nan-desktop/`, and a tmpfiles.d entry for
`/var/cache/nandm`.

```sh
DESTDIR=/tmp/stage PREFIX=/usr NO_BUILD=1 ./install.sh
```

A staged install uses no sudo, writes nothing in `$HOME`, and leaves
files already on the system alone (it does not edit greetd's PAM file
the way a plain `./install.sh` does). Settings: `PREFIX`, `SYSCONFDIR`,
`BIN_DIR`, `GREETER_USER` (the user greetd runs greeters as), and
`SESSIONS_DIR` and `PORTALS_DIR`. `STAGED=1` turns on staged mode
without a `DESTDIR`; Nix uses it.

| Distribution | Files | Build locally |
|---|---|---|
| Arch (release) | `dist/aur/nan-desktop/` | `cd dist/aur/nan-desktop && makepkg -si` (after the tag exists on GitHub) |
| Arch (`-git`) | `dist/aur/nan-desktop-git/` | `cd dist/aur/nan-desktop-git && makepkg -si` |
| Debian / Ubuntu | `debian/` | `dpkg-buildpackage -us -uc -b` (needs rustc ≥ 1.89; add `-d` with a rustup toolchain) |
| Fedora / COPR | `dist/rpm/nan-desktop.spec` | `rpmbuild -ba dist/rpm/nan-desktop.spec`, with the tarball in `~/rpmbuild/SOURCES` |
| Nix / NixOS | `flake.nix` | `nix build .#default`; NixOS: import `nixosModules.default` and set `programs.nande.enable = true` |

On every push to master and on pull requests, `.github/workflows/packages.yml`
builds all of them from the checkout: Arch and Fedora in containers,
Debian on Ubuntu 24.04, Nix with `nix build` and `nix flake check`. The
packages are kept as workflow artifacts for a week. Nothing is uploaded
to a repository.

Each distribution's greetd uses its own greeter user. `GREETER_USER`
writes the right one into the greetd sample and the tmpfiles entry:
`greeter` on Arch and NixOS, `_greetd` on Debian, `greetd` on Fedora.

The Cargo dependencies come from crates.io during the build. COPR needs
"internet access during builds" turned on in the project settings. For
an offline build (official Debian or Fedora), vendor them with
`cargo vendor` and ship them as a second source.

## Publishing (by hand, needs accounts)

- **AUR**: clone `ssh://aur@aur.archlinux.org/nan-desktop.git` (and
  `nan-desktop-git`) and copy the directory into it. For the release
  package, run `updpkgsums` and then `makepkg --printsrcinfo > .SRCINFO`.
  Commit and push.
- **COPR**: `copr-cli create nan-desktop --chroot fedora-rawhide-x86_64 ...`
  with internet access enabled, then build the SRPM from `rpmbuild -bs`.
- **Nix**: the flake works from GitHub as it is
  (`nix run github:oguzhandavran/nan-desktop`). Run `nix flake lock` once
  and commit `flake.lock` so the nixpkgs revision is pinned.

## Releases

`tools/release.sh` makes a release from a clean checkout:

1. In `CHANGELOG.md`, move the "Yayınlanmadı" entries under
   `## [X.Y.Z] - date`, bump the version in the three `Cargo.toml`
   files, `debian/changelog`, the spec and the release PKGBUILD, and
   commit.
2. Run `tools/release.sh`. It:
   - takes that version's notes from CHANGELOG.md
     (`--notes-only` just prints them);
   - makes a signed annotated tag `vX.Y.Z` with `git tag -s`. If git has
     no signing key it only prints the command;
   - runs `cargo build --release --locked`;
   - writes the binaries, a ready-to-unpack tree
     (`sudo tar -C / --strip-components=1 -xzf nan-desktop-X.Y.Z-x86_64-linux.tar.gz`)
     and the source tarball to `target/release-X.Y.Z/`;
   - writes `SHA256SUMS` there and signs it (`SHA256SUMS.asc`) when there
     is a key.
3. Check the files, then `git push origin vX.Y.Z`. The script pushes
   nothing. `.github/workflows/release.yml` checks that the tag matches
   `Cargo.toml`, builds the same files on Ubuntu 24.04 and attaches them
   with the notes to a GitHub release.

Signing needs a key: `gpg --full-generate-key`, then
`git config user.signingkey <id>`. For SSH signing, set
`git config gpg.format ssh` and point `user.signingkey` at the key.
