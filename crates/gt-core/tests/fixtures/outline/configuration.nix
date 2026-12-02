# SPDX-License-Identifier: GPL-3.0-or-later
# Origin: ../gimbal-nix/configuration.nix at 74ef203e21b8dcc1a33c37be08cd36ff1d5e1947.
# Test VM settings.
{ config, lib, ... }:
{
  boot.kernelParams = [ "console=tty0" "console=ttyS0,115200" ];

  # Handoff 08 B1: the test VM keeps Kyle's layout; the live ISO and a fresh
  # install default to US QWERTY unless the installer menu says otherwise.
  gimbal.keyboard.layout = "us";
  gimbal.keyboard.variant = "workman";

  networking.hostName = "gimbal-vm";
  gimbal.user = "kyle";
  gimbal.snapshots.enable = true;
  gimbal.swap.mode = "hibernate";
  gimbal.swap.sizeGiB = lib.mkIf (config.gimbal.swap.mode == "hibernate") 16;
  gimbal.swap.resumeOffset = lib.mkIf (config.gimbal.swap.mode == "hibernate") 1083354;

  users.users.${config.gimbal.user} = {
    openssh.authorizedKeys.keys = [ "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFDhEGK6sX3kcgDQj3sOWDT0VCqberu6JEQ7SjjhbK7w gimbal-nixvm" ];
  };
  users.users.root.openssh.authorizedKeys.keys = [ "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFDhEGK6sX3kcgDQj3sOWDT0VCqberu6JEQ7SjjhbK7w gimbal-nixvm" ];
  # Test VM only: wheel can use sudo without a password prompt.
  security.sudo.wheelNeedsPassword = false;

  services.openssh = {
    enable = true;
    settings = { PasswordAuthentication = false; PermitRootLogin = "prohibit-password"; };
  };
  services.qemuGuest.enable = true;

  # Test VM only: agents work over SSH, which Noctalia doesn't count as
  # activity, so idle sleep would suspend the VM mid-task. Keep the screen-off
  # and lock steps from gimbal.toml so the VM still exercises them. Noctalia
  # reads every *.toml in its config dir; this one sorts after gimbal.toml.
  home-manager.users.${config.gimbal.user}.xdg.configFile."noctalia/vm.toml".text = ''
    [idle.behavior.lock-and-suspend]
    enabled = false
  '';

}
