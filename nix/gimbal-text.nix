# SPDX-License-Identifier: GPL-3.0-or-later
# NixOS module for Gimbal Text. The flake imports it with the package built
# from this repository.
{ gimbalText }:
{ config, lib, ... }:
let
  cfg = config.programs.gimbal-text;
  app = "io.github.kcanady21.GimbalText";

  # The desktop file is the single source of truth for the MIME list: the
  # same line drives the launcher and `xdg.mime.defaultApplications`.
  desktopFile = ../packaging/io.github.kcanady21.GimbalText.desktop;
  mimeLine = lib.findFirst (line: lib.hasPrefix "MimeType=" line) ""
    (lib.splitString "\n" (builtins.readFile desktopFile));
  mimeTypes = lib.filter (type: type != "")
    (lib.splitString ";" (lib.removePrefix "MimeType=" mimeLine));

  # text/html stays in the desktop file so Gimbal Files' "Open With" can offer
  # Gimbal Text, but it must not become the system's HTML handler: a browser
  # owns that type. Keep this list for xdg.mime.defaultApplications only.
  defaultMimeTypes = lib.filter (type: type != "text/html") mimeTypes;
in
{
  options.programs.gimbal-text = {
    enable = lib.mkEnableOption "Gimbal Text";

    package = lib.mkOption {
      type = lib.types.package;
      default = gimbalText;
      defaultText = "gimbal-text.packages.x86_64-linux.default";
      description = "The Gimbal Text package.";
    };

    defaultForMimeTypes = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Make Gimbal Text the default application for every type in its
        desktop file's MimeType line. Set false to install it without
        changing the desktop's defaults.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ cfg.package ];

    # The package's share/polkit-1 is linked into the system profile, and
    # NixOS includes that path in polkit's action search path. The action
    # itself asks for auth_admin on every save (packaging/*.policy).
    security.polkit.enable = true;

    # mkDefault, not a plain value: a desktop that maps text/html to a browser
    # (or any other type to its own choice) keeps that choice. Only unset
    # types fall back to Gimbal Text.
    xdg.mime.defaultApplications =
      lib.mkIf cfg.defaultForMimeTypes
        (lib.genAttrs defaultMimeTypes (_: lib.mkDefault "${app}.desktop"));
  };
}
