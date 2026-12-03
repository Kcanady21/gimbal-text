# Refusing to run under sudo (Dec 3)

Kyle ran `sudo gimbal-text /etc/nixos/configuration.nix` on the laptop and got
only GTK's `Gtk-WARNING **: … Failed to open display`. **[observed]** sudo
drops `WAYLAND_DISPLAY`, so GTK can't reach the session; his Ghostty shell has
it. Built by Claude (Kyle: make the message clearer).

## What changed

- `gt_core::cli::running_as_root()`: `rustix::process::geteuid().is_root()`
  (rustix-1.1.6 `src/process/id.rs:53`, needs the `process` feature, added to
  the workspace pin; no new crate, Cargo.lock unchanged).
- `gt_core::cli::root_refusal(args)`: the message, with the same arguments as a
  ready-to-run command, shell-quoted where the shell would split them.
- `gt-ui` `main()`: the very first thing. As root it prints the message to
  stderr and exits 1, before the log starts (it would land in root's home) and
  before GTK.

Any root run is refused, not only sudo: an editor running as root can change
any file, and saving system files already goes through `pkexec` +
`gimbal-text-save-root` (`root.rs`).

## Checks

- **[observed]** `scripts/check.sh` passes (fmt, clippy, 257 UI/core tests,
  release build, deny).
- **[observed]** New tests: the message repeats the command without sudo; odd
  paths are quoted (`'/home/k/03.) Code/a b.txt'`, `'it'\''s'`, `''`); a test
  run isn't root.
- **[observed]** The release binary in a user namespace (`unshare -r`, uid 0,
  no display variables) prints:

```
Gimbal Text doesn't run with sudo or as root.

Under sudo it can't open a window on your screen, and an editor running as
root could change any file on the system by mistake. Run it as yourself:

    gimbal-text /etc/nixos/configuration.nix

It can still edit system files: when you save one that needs administrator
rights, it asks for your password and saves just that file.
```

and exits 1.
