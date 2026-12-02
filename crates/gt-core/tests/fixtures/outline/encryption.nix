# Copied from gimbal-nix 74ef203 encryption.nix.
# Handoff 07 L2: encryption is a choice made by the installer.
#
# The installer writes gimbal.encryption.enable into configuration.nix and,
# when it is on, adds the LUKS device's allowDiscards / bypassWorkqueues lines.
# nixos-generate-config writes boot.initrd.luks.devices."<name>".device from
# the opened mapping, so there is nothing for this module to construct; it
# records the choice and guards against a half-finished encrypted install.
{ config, lib, ... }:
{
  options.gimbal.encryption.enable = lib.mkEnableOption ''
    LUKS2 encryption of the Btrfs partition, unlocked with a passphrase
    typed at boot
  '';

  config = lib.mkIf config.gimbal.encryption.enable {
    assertions = [
      {
        assertion = builtins.length (builtins.attrNames config.boot.initrd.luks.devices) > 0;
        message = ''
          gimbal.encryption.enable is set, but no boot.initrd.luks.devices were
          generated. Check that the installer opened the LUKS mapping before
          running nixos-generate-config.
        '';
      }
    ];
  };
}
