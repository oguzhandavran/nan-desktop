{
  description = "NaN desktop: an ASCII Wayland desktop (NaNDE), its greetd login screen (NaNDM) and terminal (nanterm)";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      version = (builtins.fromTOML (builtins.readFile ./nande/Cargo.toml)).package.version;
    in
    {
      packages = forAll (pkgs: rec {
        nan-desktop = pkgs.rustPlatform.buildRustPackage {
          pname = "nan-desktop";
          inherit version;
          src = pkgs.lib.cleanSourceWith {
            src = ./.;
            # no build output, and not the cargo-fuzz workspace (its own lock file)
            filter = path: type: !(type == "directory" && builtins.elem (baseNameOf path) [ "target" "fuzz" ".git" ]);
          };
          cargoLock.lockFile = ./Cargo.lock;

          nativeBuildInputs = with pkgs; [ pkg-config makeWrapper rustPlatform.bindgenHook ];
          buildInputs = with pkgs; [ libinput libxkbcommon mesa libgbm libdrm seatd udev pam wayland libglvnd pipewire ];

          # the tests want fonts and a writable home; CI runs them outside Nix
          doCheck = false;

          # install.sh is the one list of files (session entry, man pages,
          # portal files, samples); STAGED: no sudo, nothing outside $out
          postInstall = ''
            mkdir -p bins
            cp $out/bin/nande $out/bin/nandm $out/bin/nanterm bins/
            STAGED=1 NO_BUILD=1 BIN_DIR=bins PREFIX=$out SYSCONFDIR=$out/etc \
              SESSIONS_DIR=$out/share/wayland-sessions PORTALS_DIR=$out/share/xdg-desktop-portal \
              sh ./install.sh
          '';

          # EGL, GBM and the Wayland client library are opened at run time
          postFixup = ''
            for b in nande nanterm; do
              patchelf --add-rpath ${pkgs.lib.makeLibraryPath (with pkgs; [ libglvnd mesa libgbm wayland libxkbcommon ])} $out/bin/$b
            done
          '';

          passthru.providedSessions = [ "nande" ];

          meta = with pkgs.lib; {
            description = "ASCII Wayland desktop, greetd login screen and terminal";
            homepage = "https://github.com/oguzhandavran/nan-desktop";
            license = licenses.mit;
            platforms = platforms.linux;
            mainProgram = "nande";
          };
        };
        default = nan-desktop;
      });

      # NixOS: programs.nande.enable = true; adds the session, the lock
      # screen's PAM service, portals and polkit, and (greeter.enable)
      # NaNDM through greetd.
      nixosModules.default = { config, lib, pkgs, ... }:
        let
          cfg = config.programs.nande;
        in
        {
          options.programs.nande = {
            enable = lib.mkEnableOption "the NaNDE Wayland session";
            package = lib.mkOption {
              type = lib.types.package;
              default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
              description = "The nan-desktop package.";
            };
            greeter.enable = lib.mkOption {
              type = lib.types.bool;
              default = true;
              description = "Use NaNDM as the login screen (enables greetd).";
            };
          };

          config = lib.mkIf cfg.enable {
            environment.systemPackages = [ cfg.package ];
            services.displayManager.sessionPackages = [ cfg.package ];
            # the lock screen authenticates through /etc/pam.d/nande
            security.pam.services.nande = { };
            security.polkit.enable = true;
            services.udisks2.enable = lib.mkDefault true;
            programs.xwayland.enable = lib.mkDefault true;
            xdg.portal = {
              enable = true;
              wlr.enable = lib.mkDefault true;
              configPackages = [ cfg.package ];
              extraPortals = [ cfg.package ];
            };

            services.greetd = lib.mkIf cfg.greeter.enable {
              enable = true;
              settings.default_session = {
                command = "${cfg.package}/bin/nandm";
                user = lib.mkDefault "greeter";
              };
            };
            environment.etc."nandm/config.toml" = lib.mkIf cfg.greeter.enable {
              source = lib.mkDefault "${cfg.package}/share/nan-desktop/nandm-config.example.toml";
            };
            systemd.tmpfiles.rules = lib.mkIf cfg.greeter.enable [
              "d /var/cache/nandm 0755 ${config.services.greetd.settings.default_session.user} - -"
            ];
          };
        };
    };
}
