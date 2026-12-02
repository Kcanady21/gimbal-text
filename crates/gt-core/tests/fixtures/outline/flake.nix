# SPDX-License-Identifier: GPL-3.0-or-later
# Origin: ../gimbal-nix/flake.nix at 74ef203e21b8dcc1a33c37be08cd36ff1d5e1947.
{
  description = "Gimbal OS on NixOS";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";
  # To refresh Mesa and Linux firmware, run `nix flake update nixpkgs-unstable`,
  # then deploy the new system generation.
  inputs.nixpkgs-unstable.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.home-manager = {
    # TODO: When release-26.11 exists, switch to it, run nix flake update home-manager, and redeploy.
    url = "github:nix-community/home-manager";
    inputs.nixpkgs.follows = "nixpkgs";
  };
  inputs.mango = {
    url = "github:Kcanady21/mango/local/group-drag";
    inputs.nixpkgs.follows = "nixpkgs";
    inputs.scenefx.inputs.nixpkgs.follows = "nixpkgs";
  };
  # gimbal-session's `nixos` branch: the session core without the Ubuntu
  # update gate. Update with `nix flake update gimbal-session`, then deploy.
  inputs.gimbal-session = {
    url = "github:Kcanady21/gimbal-session/nixos";
    inputs.nixpkgs.follows = "nixpkgs";
    inputs.mango.follows = "mango";
  };
  # Gimbal Files is built from source. Updating it: move the tag in the URL
  # below, run `nix flake update gimbal-files`, then deploy.
  inputs.gimbal-files = {
    url = "github:Kcanady21/gimbal-files/v0.2.0";
    inputs.nixpkgs.follows = "nixpkgs";
  };
  # Handoff 07 L7: Framework 13 hardware profiles.
  inputs.nixos-hardware = {
    url = "github:NixOS/nixos-hardware";
    inputs.nixpkgs.follows = "nixpkgs";
  };
  outputs = { self, nixpkgs, nixpkgs-unstable, home-manager, mango, gimbal-session, gimbal-files, nixos-hardware, ... }:
    let
      system = "x86_64-linux";
      rollingPkgs = nixpkgs-unstable.legacyPackages.${system};
      # The installer records one of these keys in the generated flake.nix.
      frameworkModules = import ./hardware-profiles.nix { nixosHardware = nixos-hardware; };
      # The installer ISO records the commit it was built from. A dirty tree
      # has `dirtyRev` instead of `rev`, and an ISO built from it could not be
      # matched against GitHub's `stable`, so refuse to build one.
      installerRev =
        self.rev or (throw ''
          Refusing to build the installer ISO from a tree that is not a clean
          commit. The ISO records its own commit so installed systems can
          compare it with GitHub's `stable`, and an uncommitted tree has no
          such commit. Commit the changes first.
        '');
      # An offline fallback install pins every input by NAR hash, so the ISO
      # must carry every input's source, including transitive ones. Fetch each
      # locked node into the store; referencing them in the ISO configuration
      # keeps them in its closure.
      installerInputSources =
        map (node: builtins.fetchTree (builtins.removeAttrs node.locked [ "__final" ]))
          (builtins.filter (node: node ? locked)
            (builtins.attrValues
              (builtins.fromJSON (builtins.readFile ./flake.lock)).nodes));
      desktopModules = [
        ./encryption.nix
        ./base.nix
        ({ lib, ... }: {
          hardware.graphics = {
            package = rollingPkgs.mesa;
            package32 = rollingPkgs.pkgsi686Linux.mesa;
          };
          hardware.enableRedistributableFirmware = lib.mkDefault true;
          nixpkgs.overlays = [ (_: _: { inherit (rollingPkgs) linux-firmware; }) ];
        })
        home-manager.nixosModules.home-manager
        { home-manager.sharedModules = [ mango.hmModules.mango ]; }
        ./user.nix
        mango.nixosModules.mango
        gimbal-session.nixosModules.default
        # Enabled for both the VM and installed profiles. The compositor is the
        # same Mango fork package home-manager uses.
        ({ config, ... }: {
          gimbal.session.enable = true;
          gimbal.session.compositor = config.programs.mango.package;
        })
        ./desktop/mango.nix
        ./desktop/noctalia.nix
        (import ./desktop/files.nix {
          gimbalFiles = gimbal-files.packages.${system}.gimbal-files;
        })
        ./storage.nix
        ./swap.nix
        ./laptop.nix
      ];
    in {
      # Changes only when a newer Gimbal OS needs a newer installer, for
      # example when machine.json replaces configuration.nix. Installed
      # systems and the installer compare this number before taking an update.
      lib.installerInterface = 1;

      # The installer writes the hardware and host-specific module.
      # Accept either the original single-path call (so an existing install
      # without the new setting still evaluates) or the attrset form carrying
      # the detected Framework hardware-profile key.
      lib.mkInstalledSystem = args:
        let
          machine = if builtins.isPath args then args else args.machine;
          hardwareProfile =
            if builtins.isPath args then null
            else (args.hardwareProfile or null);
          hardwareModules =
            if hardwareProfile != null && builtins.hasAttr hardwareProfile frameworkModules
            then [ frameworkModules.${hardwareProfile} ]
            else [ ];
        in nixpkgs.lib.nixosSystem {
          inherit system;
          specialArgs.kernelSkipFile = (builtins.dirOf machine) + "/kernel-skip.json";
          modules = desktopModules ++ [ ./laptop-apps.nix machine ] ++ hardwareModules;
        };

      nixosConfigurations.gimbal-vm = nixpkgs.lib.nixosSystem {
        inherit system;
        specialArgs.kernelSkipFile = ./kernel-skip.json;
        modules = desktopModules ++ [ ./hardware-configuration.nix ./configuration.nix ];
      };

      nixosConfigurations.gimbal-installer = nixpkgs.lib.nixosSystem {
        inherit system;
        specialArgs = {
          gimbalSource = self.outPath;
          gimbalRev = installerRev;
          gimbalRevDate = self.lastModified or 0;
          gimbalInterface = self.lib.installerInterface;
          gimbalInputSources = installerInputSources;
        };
        modules = [ ./installer/iso.nix ];
      };

      packages.${system}.installer-iso = self.nixosConfigurations.gimbal-installer.config.system.build.isoImage;

      # N6: the NixOS VM test that replaces the Ubuntu canary. Run with
      #   nix build .#checks.x86_64-linux.gimbal-session
      checks.${system}.gimbal-session = import ./checks/gimbal-session.nix {
        pkgs = nixpkgs.legacyPackages.${system};
        gimbalSessionPkg = gimbal-session.packages.${system}.gimbal-session;
        gimbalSessionModule = gimbal-session.nixosModules.default;
        mangoPkg = mango.packages.${system}.mango;
      };
    };
}
