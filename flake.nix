# SPDX-License-Identifier: GPL-3.0-or-later
{
  description = "Gimbal Text, a GTK text and code editor for Wayland";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";

  outputs = { self, nixpkgs, ... }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      inherit (pkgs) lib;

      gimbal-text = pkgs.rustPlatform.buildRustPackage {
        pname = "gimbal-text";
        version = (lib.importTOML ./Cargo.toml).workspace.package.version;

        # The workspace (with its embedded SVG icons), the install data and the
        # license. `target/`, `dist/`, `docs/` and `scripts/` stay out.
        src = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [
            ./Cargo.toml
            ./Cargo.lock
            ./crates
            ./packaging
          ];
        };
        cargoLock.lockFile = ./Cargo.lock;
        cargoBuildFlags = [ "-p" "gt-ui" "-p" "gt-save-root" ];

        # gt-ui reads this at compile time (`option_env!` in
        # gt-core/src/paths.rs). The helper and the policy must agree exactly.
        env.GIMBAL_TEXT_SAVE_ROOT_PATH =
          "${placeholder "out"}/lib/gimbal-text/gimbal-text-save-root";

        nativeBuildInputs = [ pkgs.pkg-config pkgs.wrapGAppsHook4 ];
        buildInputs = [
          pkgs.glib
          pkgs.gtk4
          pkgs.libadwaita
          pkgs.gtksourceview5
          pkgs.libspelling
          pkgs.webkitgtk_6_0
          pkgs.wayland
        ];

        # The UI tests open GTK windows and need a display and a session bus;
        # the Nix sandbox has neither. `scripts/check.sh` runs them on the
        # build host, and the release build is tested in the VM.
        doCheck = false;

        postInstall = ''
          app=io.github.kcanady21.GimbalText
          helper="$out/lib/gimbal-text/gimbal-text-save-root"
          # cargo installs both binaries into bin/. The helper belongs in
          # lib/gimbal-text so it is never on PATH, and so wrapGAppsHook4
          # (which scans bin/ and libexec/) cannot wrap it with GTK/GIO
          # environment it does not use.
          install -Dm755 "$out/bin/gimbal-text-save-root" "$helper"
          rm -f "$out/bin/gimbal-text-save-root"

          install -Dm644 "packaging/$app.desktop" \
            "$out/share/applications/$app.desktop"
          install -Dm644 "packaging/icons/$app-symbolic.svg" \
            "$out/share/icons/hicolor/scalable/apps/$app-symbolic.svg"
          # The .desktop file's MimeType= line is the MIME registration.
          install -Dm644 "packaging/$app.policy" \
            "$out/share/polkit-1/actions/$app.policy"
          substituteInPlace "$out/share/polkit-1/actions/$app.policy" \
            --replace-fail /usr/libexec/gimbal-text-save-root "$helper"
        '';

        meta = {
          description = "GTK text and code editor for Wayland";
          homepage = "https://github.com/Kcanady21/gimbal-text";
          license = lib.licenses.gpl3Plus;
          mainProgram = "gimbal-text";
          platforms = [ system ];
        };
      };
    in
    {
      packages.${system} = {
        inherit gimbal-text;
        default = gimbal-text;
      };
      checks.${system} = { inherit gimbal-text; };

      nixosModules.default = import ./nix/gimbal-text.nix {
        gimbalText = gimbal-text;
      };
    };
}
