# SPDX-License-Identifier: GPL-3.0-or-later
# Origin: ../gimbal-nix/laptop.nix at 74ef203e21b8dcc1a33c37be08cd36ff1d5e1947.
# Handoff 07 L3/L4/L5/L6: the services a mainstream laptop ships that the
# bare session did not have. This is a *shared* desktop module (the VM and
# both installed profiles import it); everything that must differ per profile
# is guarded on the hibernation swap mode, which the installer sets to
# "hibernate" for a laptop and "zram" for a desktop.
{ config, lib, pkgs, ... }:
let
  laptop = config.gimbal.swap.mode == "hibernate";
  pam = config.security.pam.services;
  passwordFirst = service: {
    rules.auth.fprintd.order = pam.${service}.rules.auth.unix.order + 1;
  };
in
{
  config = {
    # ---------------------------------------------------------------- L3 --
    # Bluetooth: BlueZ on, adapter powered at boot (default of powerOnBoot,
    # restated for clarity). PipeWire/WirePlumber handles the audio side and
    # Noctalia's bar widget handles the UI; no second GUI is added.
    hardware.bluetooth = {
      enable = true;
      powerOnBoot = true;
    };

    # Battery / power. power-profiles-daemon, not TLP. On a laptop with a
    # working hibernation swap, a critically low battery hibernates instead
    # of the upower default of HybridSleep.
    services.upower = {
      enable = true;
      criticalPowerAction = lib.mkIf laptop "Hibernate";
    };
    services.power-profiles-daemon.enable = true;

    # USB drives, phones (MTP) and trash. gvfs supplies GIO/GVfs backends for
    # Gimbal Files; it also enables udisks2 and FUSE itself. udisks2 is
    # restated so the intent is explicit. Mounts land under /run/media/$USER
    # with ACLs, so they need no root password.
    services.gvfs.enable = true;
    services.udisks2.enable = true;

    # Keyring: the Secret Service, unlocked at greeter login through PAM so
    # no GUI ever asks to create a keyring on first launch. greetd's PAM stack
    # substacks "login", and gnome-keyring turns enableGnomeKeyring on for
    # "login", so pam_gnome_keyring.so runs at greeter auth/session; the
    # explicit greetd setting records that intent.
    services.gnome.gnome-keyring.enable = true;
    security.pam.services.greetd.enableGnomeKeyring = true;

    # Framework BIOS / device firmware through LVFS (CLI only).
    services.fwupd.enable = true;

    # Realtime audio: PipeWire's rtkit.
    security.rtkit.enable = true;

    # Standard folders, created once at first login by xdg-user-dirs-update.
    # That command writes a plain, writable ~/.config/user-dirs.dirs and
    # creates the directories; we deliberately do NOT use home-manager's
    # xdg.userDirs, which would make user-dirs.dirs a read-only store link
    # (the same issue D4 fixed for mimeapps).
    systemd.user.services.gimbal-xdg-user-dirs = {
      description = "Create the standard XDG user folders on first login";
      wantedBy = [ "default.target" ];
      unitConfig.ConditionPathExists = "!%E/user-dirs.dirs";
      serviceConfig = {
        Type = "oneshot";
        ExecStart = "${pkgs.xdg-user-dirs}/bin/xdg-user-dirs-update";
      };
    };

    # Thunderbolt / USB4 device approval. (The option is under
    # services.hardware, not services, in nixpkgs 26.11.)
    services.hardware.bolt.enable = true;

    # Prebuilt tarball programs and AppImages. The module already supplies a
    # base library set; these are the common GUI/audio libraries on top.
    programs.nix-ld = {
      enable = true;
      libraries = with pkgs; [
        alsa-lib atk at-spi2-atk cairo cups dbus fontconfig freetype
        gdk-pixbuf glib gtk3 libGL libglvnd libdrm libpulseaudio
        libxkbcommon nspr nss pango
        libx11 libxcomposite libxcursor libxdamage libxext
        libxfixes libxi libxrandr libxrender libxcb
      ];
    };
    programs.appimage = {
      enable = true;
      binfmt = true;
    };

    environment.systemPackages = with pkgs; [
      brightnessctl # backlight CLI + udev rule for the sysfs fallback
      libsecret     # secret-tool, the Secret Service client
      xdg-user-dirs # xdg-user-dirs-update on PATH for the user
      system-config-printer
    ];

    # Noctalia's brightness widget uses logind's Session.SetBrightness with a
    # fallback to writing /sys/class/backlight/*/brightness directly (it does
    # not call brightnessctl, and the volume widget talks to PipeWire itself).
    # brightnessctl ships 90-brightnessctl.rules, which gives the video group
    # write access to the sysfs nodes; kyle is in video, so the fallback works
    # without a root prompt. The XF86 brightness/volume keys are bound to
    # Noctalia's own IPC commands in desktop/mango/config.conf.
    services.udev.packages = [ pkgs.brightnessctl ];

    # ---------------------------------------------------------------- L4 --
    # Try the password immediately. Submitting an empty password falls
    # through to fingerprint authentication.
    services.fprintd.enable = true;
    security.pam.services.sudo = passwordFirst "sudo";
    security.pam.services.polkit-1 = passwordFirst "polkit-1";
    # Noctalia authenticates the lock screen through "login".
    security.pam.services.login = passwordFirst "login" // { fprintAuth = true; };
    security.pam.services.greetd.fprintAuth = false;
    # greetd's PAM auth stack substacks "login". That would pull the lock
    # screen's pam_fprintd.so into the greeter even with greetd.fprintAuth
    # off, letting a finger authenticate where it cannot unlock the keyring.
    # Retarget just that substack at a dedicated password-only service that
    # still unlocks the keyring; account/password/session keep including
    # "login" as greetd normally does.
    security.pam.services.gimbal-greeter = {
      fprintAuth = false;
      enableGnomeKeyring = true;
    };
    security.pam.services.greetd.rules.auth.login.modulePath = lib.mkForce "gimbal-greeter";

    # Driverless IPP printing: CUPS, cups-browsed for DNS-SD discovery and
    # Avahi with mDNS name resolution. The firewall is opened only for mDNS
    # (avahi.openFirewall = UDP 5353); CUPS keeps its default closed firewall.
    services.printing = {
      enable = true;
      browsed.enable = true;
      openFirewall = false;
    };
    services.avahi = {
      enable = true;
      nssmdns4 = true;
      openFirewall = true;
    };

    # ---------------------------------------------------------------- L5 --
    # Lid close: sleep at once, then hibernate 90 minutes into the sleep.
    # This applies on battery and AC. A docked system ignores the lid.
    #
    # Hibernation-safety net: systemd refuses a sleep operation outright when
    # the mode is not advertised (verb_operate() checks allow[operation]), and
    # AllowSuspendThenHibernate defaults off when hibernation is unavailable.
    # Forcing it on means the lid always suspends first. If the later
    # hibernate fails (e.g. gimbal-hibernate-swap reported a bad swap),
    # systemd's execute_s2h() logs "Couldn't hibernate, will try to suspend
    # again" and re-suspends, so the laptop never does nothing or stays awake.
    services.logind.settings.Login = lib.mkIf laptop {
      HandleLidSwitch = "suspend-then-hibernate";
      HandleLidSwitchDocked = "ignore";
    };
    systemd.sleep.settings.Sleep = lib.mkIf laptop {
      AllowSuspendThenHibernate = "yes";
      HibernateDelaySec = "90min";
    };

    # ---------------------------------------------------------------- L6 --
    # automatic-timezoned leaves /etc/localtime writable by timedated.
    services.automatic-timezoned.enable = lib.mkIf laptop true;
    # NixOS removes the previous generation's managed link during etc setup.
    # Seed it again after that step and retain any time zone set at runtime.
    system.activationScripts.gimbal-localtime = lib.mkIf laptop {
      deps = [ "etc" ];
      text = ''
        if [ ! -e /etc/localtime ] && [ ! -L /etc/localtime ]; then
          ln -s /etc/zoneinfo/America/New_York /etc/localtime
        fi
      '';
    };
  };
}
