# Fedora / COPR spec. Cargo fetches the crates in Cargo.lock, so the COPR
# project needs "Enable internet access during builds", or vendor them
# (cargo vendor) into a second source for an offline build.
#   rpmbuild -ba dist/rpm/nan-desktop.spec   (sources in ~/rpmbuild/SOURCES)
#   copr-cli build <project> nan-desktop-<version>-1.src.rpm
Name:           nan-desktop
Version:        0.3.1
Release:        1%{?dist}
Summary:        ASCII Wayland desktop, greetd login screen and terminal
License:        MIT
URL:            https://github.com/oguzhandavran/nan-desktop
Source0:        %{url}/archive/v%{version}/%{name}-%{version}.tar.gz

ExclusiveArch:  x86_64 aarch64
BuildRequires:  cargo >= 1.89
BuildRequires:  rust >= 1.89
BuildRequires:  gcc
BuildRequires:  pkgconfig(libudev)
BuildRequires:  pkgconfig(libinput)
BuildRequires:  pkgconfig(gbm)
BuildRequires:  pkgconfig(xkbcommon)
BuildRequires:  pkgconfig(libseat)
BuildRequires:  pkgconfig(libdrm)
BuildRequires:  pkgconfig(wayland-server)
BuildRequires:  pkgconfig(libpipewire-0.3)
BuildRequires:  clang-devel
BuildRequires:  pam-devel
BuildRequires:  systemd-rpm-macros

Requires:       mesa-libEGL
Requires:       mesa-dri-drivers
Recommends:     greetd
Recommends:     xwayland-satellite
Recommends:     xdg-desktop-portal
Recommends:     pipewire
Recommends:     polkit
Recommends:     udisks2
Recommends:     unzip
Suggests:       brightnessctl
Suggests:       NetworkManager
Suggests:       bluez
Suggests:       pulseaudio-utils
Suggests:       wf-recorder
Suggests:       wl-clipboard
Suggests:       power-profiles-daemon
Suggests:       gnome-keyring
Suggests:       kitty

%description
NaN desktop draws its whole interface as a grid of characters in one
monospace font: nande, a tiling Wayland compositor with its own bar,
launcher, panels, file manager, editor, lock screen and polkit agent;
nandm, a greeter for greetd on the text console; and nanterm, a terminal
in the desktop's font and palette.

%prep
%autosetup -n %{name}-%{version}

%build
cargo build --release --locked

%check
cargo test --release --locked

%install
# install.sh is the one list of files; staged it uses no sudo and touches
# no $HOME. Fedora's greetd runs greeters as the greetd user.
DESTDIR=%{buildroot} PREFIX=%{_prefix} SYSCONFDIR=%{_sysconfdir} NO_BUILD=1 \
    BIN_DIR=target/release GREETER_USER=greetd ./install.sh

%post
%tmpfiles_create nandm.conf

%files
%license LICENSE
%doc %{_docdir}/%{name}/README.md
%doc %{_docdir}/%{name}/SECURITY-REVIEW.md
%{_bindir}/nande
%{_bindir}/nande-session
%{_bindir}/nande-open
%{_bindir}/nande-claude-statusline
%{_bindir}/nandm
%{_bindir}/nanterm
%{_mandir}/man1/nande.1*
%{_mandir}/man1/nanterm.1*
%{_mandir}/man5/nande.toml.5*
%{_mandir}/man8/nandm.8*
%{_datadir}/wayland-sessions/nande.desktop
%{_datadir}/applications/nanterm.desktop
%{_datadir}/applications/nande-files.desktop
%{_datadir}/applications/nande-view.desktop
%{_datadir}/applications/nande-edit.desktop
%{_datadir}/xdg-desktop-portal/nande-portals.conf
%{_datadir}/xdg-desktop-portal/portals/nande.portal
%{_datadir}/%{name}/
%{_tmpfilesdir}/nandm.conf
%config(noreplace) %{_sysconfdir}/pam.d/nande
%dir %{_sysconfdir}/nandm
%config(noreplace) %{_sysconfdir}/nandm/config.toml

%changelog
* Wed Dec 23 2026 Oğuzhan Davran <42986734+oguzhandavran@users.noreply.github.com> - 0.3.1-1
- ext-transient-seat-v1, general.xwayland option (see CHANGELOG.md)

* Wed Dec 23 2026 Oğuzhan Davran <42986734+oguzhandavran@users.noreply.github.com> - 0.3.0-1
- Third stage: notifications, window rules, portals, accessibility, headless VNC, GPU terminal (see CHANGELOG.md)

* Sun Dec 20 2026 Oğuzhan Davran <42986734+oguzhandavran@users.noreply.github.com> - 0.2.0-1
- Second stage: robustness and daily use (see CHANGELOG.md)
