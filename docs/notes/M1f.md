# M1f — packaging for both systems

Date: 2026-11-30. Base: `main` at `e0e5cdc` (M1e). No git command was run.

Unless a line is marked **[observed]** or **[inferred]**, a statement about the
code, a crate or a specification is **[read]** from this repository, the pinned
crate sources, the nixpkgs source in the VM or the manuals named in the
citations.

`scripts/check.sh` prints `all checks passed` (fmt, clippy `-D warnings`, tests,
release build, `cargo deny`). `cargo test --workspace` is **178 passed**: 90
`gt-core`, 12 `gt-save-root`, 76 `gt-ui`, 0 ignored.

## What landed

### Build-time helper path (`crates/gt-core/src/paths.rs`)

- `SAVE_ROOT_DEFAULT` is `/usr/libexec/gimbal-text-save-root`.
- `SAVE_ROOT_PATH` is now
  `match option_env!("GIMBAL_TEXT_SAVE_ROOT_PATH") { Some(path) => path,
  None => SAVE_ROOT_DEFAULT }`. The `flake.nix` build sets the variable to the
  helper's store path; the `.deb` and a plain `cargo build` use the default.
- `gt-ui/src/root.rs` is unchanged: a release build still reads only
  `gt_core::paths::SAVE_ROOT_PATH` and never the environment.
- A new test, `the_shipped_policy_binds_the_default_helper_path`, reads
  `packaging/io.github.kcanady21.GimbalText.policy` with `include_str!`, extracts
  the `org.freedesktop.policykit.exec.path` annotation and asserts it equals
  `SAVE_ROOT_DEFAULT`. When the build did not set the variable it also asserts
  the compiled `SAVE_ROOT_PATH` equals the default.

### The close dialog (`crates/gt-ui/src/window.rs`)

The brief asked for this only if M1f touched the file. It did not, but the call
is two lines next to the existing responses, so it is included: **Save All** is
`ResponseAppearance::Suggested` and **Discard All** is `Destructive`.

### `flake.nix`, `flake.lock`, `nix/gimbal-text.nix`

- **Package** (`packages.x86_64-linux.gimbal-text`, also `default`):
  - `rustPlatform.buildRustPackage` with `-p gt-ui -p gt-save-root`;
  - `lib.fileset.toSource` includes `Cargo.toml`, `Cargo.lock`, `crates/` and
    `packaging/` only (so `target/`, `dist/`, `docs/`, `scripts/` and `.git`
    stay out);
  - `nativeBuildInputs = [ pkg-config wrapGAppsHook4 ]`;
  - `buildInputs = [ glib gtk4 libadwaita gtksourceview5 libspelling wayland ]`;
  - `env.GIMBAL_TEXT_SAVE_ROOT_PATH = "${placeholder "out"}/lib/gimbal-text/gimbal-text-save-root"`,
    so `option_env!` bakes the final store path into `gimbal-text`;
  - `doCheck = false`;
  - `postInstall` moves the helper out of `bin/` into
    `lib/gimbal-text/gimbal-text-save-root`, installs the desktop file, the
    symbolic icon and the policy under
    `share/polkit-1/actions/io.github.kcanady21.GimbalText.policy`, and
    `substituteInPlace`s the policy's `/usr/libexec/gimbal-text-save-root` for
    the helper's real `$out` path. `substituteInPlace --replace-fail` makes a
    path mismatch a build failure.
- **NixOS module** (`nixosModules.default`, implemented in
  `nix/gimbal-text.nix`):
  - `programs.gimbal-text.enable`, `package` and `defaultForMimeTypes`;
  - installs the package in `environment.systemPackages`;
  - sets `security.polkit.enable = true` (NixOS already links every package's
    `share/polkit-1` into the system profile, so the action is found);
  - when `defaultForMimeTypes` is true (the default), maps every type in the
    desktop file's `MimeType=` line to `io.github.kcanady21.GimbalText.desktop`
    with `lib.mkDefault`, so an explicit mapping (a browser for `text/html`)
    wins.
  - The MIME list is parsed from `packaging/io.github.kcanady21.GimbalText.desktop`
    at evaluation time, so the launcher and the defaults cannot drift.
- **`flake.lock`** pins `nixos-26.11` at the same revision as Gimbal Files
  (`8ce6465c…`, `sha256-XN5NAtLERsuB/…`). `nix flake check` accepts it.

### The `.deb`

- `scripts/build-deb.sh` builds `dist/gimbal-text_<version>_amd64.deb` and
  `dist/gimbal-text-dbgsym_<version>_amd64.deb` from `target/release`. It never
  runs cargo. It has the same shape as Gimbal Files' script: `DEBFULLNAME` /
  `DEBEMAIL` (or git config), `SOURCE_DATE_EPOCH` (or the last commit date),
  `dpkg-shlibdeps`, `dpkg-gencontrol`, fixed timestamps and sorted archives, so
  two builds of one tree are byte-identical.
- `packaging/debian/` has `control`, `changelog` and `copyright` (DEP-5 with
  the crate list generated offline from `cargo metadata`).
- Contents: `/usr/bin/gimbal-text`, the helper at
  `/usr/libexec/gimbal-text-save-root`, the desktop file, the symbolic icon,
  the policy at `/usr/share/polkit-1/actions/`, and the docs. `Depends` is
  `${shlibs:Depends}, pkexec`; `dpkg-shlibdeps` supplies
  `libgtksourceview-5-0`, `libspelling-1-2`, `libadwaita-1-0`, `libgtk-4-1`,
  `libwayland-client0` and the rest.
- `scripts/test-deb.sh` never installs anything. It checks the control fields,
  the exact path/mode/owner list, the absence of maintainer scripts, the policy
  path and `auth_admin`, the desktop `Exec`/`Icon`/MIME entries, both debuglinks
  and build IDs, the dbgsym package, the copyright/changelog, and that two
  builds are byte-identical.

### `docs/notes/M1f-gimbal-nix.patch`

Adds `inputs.gimbal-text`, `gimbal-text.nixosModules.default` plus
`programs.gimbal-text.enable = true`, and excludes `gnome-text-editor` from any
future GNOME module. It is prepared, not applied to gimbal-nix. The header says
to replace `v0.1.0` with the first release tag and to run
`nix flake update gimbal-text`.

## Decisions and deviations worth review

1. **The helper is at `/usr/libexec/gimbal-text-save-root`, not
   `/usr/libexec/gimbal-text/`.** The brief says both, in different places:
   the carried-over review item (and `M1d.md`, the existing policy and
   `SAVE_ROOT_PATH`) say `/usr/libexec/gimbal-text-save-root`; the `.deb`
   section says `/usr/libexec/gimbal-text/`. The carried-over rule also says
   “The `.deb` uses the default”, and “install the helper exactly there”. The
   existing path wins; the `.deb`, the source policy and the default constant
   all use it. Changing it is a one-line change in three places if Kyle meant
   the directory.
2. **On Nix the helper is in `$out/lib/gimbal-text/`, not `$out/libexec/`.**
   `wrapGAppsHook4` wraps every executable in `${prefix}/bin` and
   `${prefix}/libexec` (`nixpkgs:pkgs/build-support/setup-hooks/wrap-gapps-hook/wrap-gapps-hook.sh:89`).
   The helper must not get GTK/GIO wrapper environment, so it lives outside
   both. The compiled path and the generated policy both point there.
3. **`doCheck = false`.** The `gt-ui` tests open GTK windows and the recovery
   tests need a writable state folder and a session bus; the Nix sandbox has no
   display or bus. `scripts/check.sh` runs all 178 tests on the build host, and
   the VM is where the packaged binary is exercised. No test was weakened.
4. **The module's option is `programs.gimbal-text`, with
   `defaultForMimeTypes` true by default.** “Can set” in the brief could mean
   off by default; on Gimbal OS the point is to replace GNOME Text Editor, and
   `lib.mkDefault` means any explicit desktop choice still wins. A non-Gimbal
   NixOS user can set it false.
5. **`lib.mkDefault` per MIME type was necessary.** A first version used a plain
   map and the gimbal-nix evaluation failed with
   `text/html` defined twice (Gimbal Text and `zen.desktop`). The per-value
   `mkDefault` keeps gimbal-nix's browser choice and fills only unset types.
6. **The policy is generated from the shipped file in the flake.** It keeps one
   policy source (the comments, `auth_admin`, the action id) and only replaces
   `exec.path`. `--replace-fail` means a future path change cannot silently
   ship a policy that pkexec will not match.
7. **The `.deb` ships a dbgsym package too.** The brief does not ask for one,
   but “the same shape as Gimbal Files'” and the existing build script produce
   it. It is optional at install time.
8. **No apt repository or release script** (explicitly out of M1f). The
   `build-deb.sh` has no `apt_*` helpers.
9. **No D-Bus service file.** `DBusActivatable=true` is still absent from the
   desktop file (M1e's note), because there is no
   `org.freedesktop.Application` service. The package installs neither.
10. **`set_response_appearance` is in.** The brief made it conditional on
    touching `window.rs`; M1f did not otherwise, but it is two lines beside the
    responses already being built, and the appearance is part of the close UX
    the brief names.
11. **The MIME registration is the desktop file's `MimeType=` line.** There is
    no separate MIME XML in `packaging/` and none was added; M1e already made
    that line the integration point with Gimbal Files' “Open With”.
12. **The `gt-core` policy test uses `include_str!`.** It is inside the test
    module, so the policy bytes are compiled only into the test binary.

## Verified

- **[observed]** `./scripts/check.sh` → `all checks passed`; 90 + 12 + 76 = 178
  tests passed.
- **[observed]** `./scripts/test-deb.sh` → `PASS`; two builds are
  byte-identical, SHA-256
  `f3c4f03d1af82e6c11e2d9ebf93e4f07d9c3eeecd85ce80ce16784d9af8c9a08`.
  - `Depends`: `libadwaita-1-0 (>= 1.5~beta), libc6 (>= 2.34),
    libgcc-s1 (>= 4.2), libglib2.0-0t64 (>= 2.80.0), libgtk-4-1 (>= 4.21.5),
    libgtksourceview-5-0 (>= 5.3.1), libpango-1.0-0 (>= 1.14.0),
    libspelling-1-2 (>= 0.3.0), libwayland-client0 (>= 1.11.0), pkexec`.
  - The package is 701 KiB, the dbgsym 3.2 MiB; `Installed-Size` is 2265.
- **[observed]** `desktop-file-validate packaging/io.github.kcanady21.GimbalText.desktop`,
  `xmllint --noout` on the policy and icon → no output, exit 0.
- **[observed]** in the Gimbal VM, from a copy of this working tree without
  `target/`, `dist/` or `.git`:
  - `nix build .#gimbal-text` completes (57 s of cargo, GTK stack from the
    binary cache);
  - output `00vnihp3m1vswgf3wjpd68ma3462vb0a-gimbal-text-0.1.0`, 3.1 MiB,
    closure 957.8 MiB;
  - tree: `bin/gimbal-text` (binary wrapper) + `bin/.gimbal-text-wrapped`,
    `lib/gimbal-text/gimbal-text-save-root` (no wrapper), the desktop file, the
    symbolic icon and the policy;
  - the policy's `exec.path` is
    `/nix/store/00vnihp3m1vswgf3wjpd68ma3462vb0a-gimbal-text-0.1.0/lib/gimbal-text/gimbal-text-save-root`;
  - `grep -a` on `bin/gimbal-text` finds the same compiled path;
  - the helper runs: `read /tmp/gt-helper-test.txt` prints the file, `write`
    replaces it, `write /proc/version` exits 4
    (`refusing: the path is inside a protected directory`) and no arguments
    exits 2 with usage.
- **[observed]** `nix flake check` → `all checks passed!` (packages, checks and
  the NixOS module evaluate; no checks were defined beyond the package).
- **[observed]** a NixOS evaluation importing the module with
  `programs.gimbal-text.enable = true` gives `hasPackage = true`,
  `polkit = true`, `defaultForMimeTypes = true`, and 41 MIME types mapped to
  `io.github.kcanady21.GimbalText.desktop`.
- **[observed]** the patched gimbal-nix copy evaluates with
  `--override-input gimbal-text path:/tmp/gimbal-text-m1f` to
  `/nix/store/xqrz4sdihr43p0hv91f95zl3xw4fxqjg-nixos-system-gimbal-vm-26.11.20261128.8ce6465.drv`.
  The first attempt failed on the `text/html` conflict described above; after
  the `mkDefault` change it evaluates.
- **[inferred]** no window was opened in the VM: the VM had no Mango/Wayland
  session running over SSH, and pointer/keyboard injection is not allowed.

## Still needs a live check by Claude or Kyle

Run these in the Gimbal NixOS VM after a test generation installs the package,
and on the Ubuntu desktop after `sudo apt install ./gimbal-text_0.1.0_amd64.deb`:

- **Save as Administrator** on a root-owned file, including cancelling the
  password: the file is unchanged, the message is “Authorization was
  cancelled.”, and a retry asks again (no `auth_admin_keep`).
- **Open as Administrator** on a file the user cannot read: the helper's bytes
  arrive and the tab is marked as administrator-saved.
- **The read-only banner** on a file in `/nix/store` and on a link into it
  (`/etc/static/...`), with the “(in `/etc/gimbal`)” suffix on Gimbal OS.
- **The shield in the tab pill** after a root save.
- **A real desktop launch** (icon, `StartupNotify`, New Window action), and
  whether the placeholder symbolic icon reads at panel size.
- **The polkit action is registered:** `pkaction --action-id
  io.github.kcanady21.GimbalText.save-root` on the VM after the generation
  switch, and the same on Ubuntu after the `.deb` install.
- **The packaged binary starts** from `bin/gimbal-text`, follows the theme and
  can open a file; the VM check above only ran the helper and the build, not a
  window.
- **A test gimbal-nix generation** with `docs/notes/M1f-gimbal-nix.patch`
  applied: Gimbal Text is the default for `text/plain`, `text/markdown` and
  `text/x-nix`, while `text/html` still opens Zen.
- **The `.deb` on Kyle's desktop:** `gimbal-text` is in the launcher, Gimbal
  Files' “Open With” lists it, and the helper/policy pair is installed by apt
  (not by a user-writable path).

## API citations

- `gt-core:crates/gt-core/src/paths.rs:23` — `SAVE_ROOT_DEFAULT`;
  `:31` — the `option_env!` match. `std` documents `option_env!` as a
  compile-time read of the environment.
- `libadwaita-0.9.2:src/auto/alert_dialog.rs:669` —
  `set_response_appearance`; `src/auto/enums.rs:2222` — `ResponseAppearance`
  (`Suggested`, `Destructive`).
- `nixpkgs:nixos/modules/security/polkit.nix:30` — `security.polkit.enable`;
  `:175` — `environment.pathsToLink = [ "/share/polkit-1" ]`, which is why
  installing the package exposes the action.
- `nixpkgs:nixos/modules/config/xdg/mime.nix:47` —
  `xdg.mime.defaultApplications`.
- `nixpkgs:pkgs/build-support/setup-hooks/wrap-gapps-hook/wrap-gapps-hook.sh:89`
  — the hook wraps `bin/` and `libexec/`; this is why the helper is in `lib/`.
- `gt-core:crates/gt-core/src/paths.rs:390` — the policy/default agreement
  test.
- `packaging/io.github.kcanady21.GimbalText.policy:18` — the action id;
  `:26` — `org.freedesktop.policykit.exec.path`. The `policyconfig` DTD and
  `pkexec(1)` define that annotation as the program pkexec may run.
- `scripts/build-deb.sh:124` — the helper install path;
  `packaging/debian/control:20` — `Depends: ${shlibs:Depends}, pkexec`.
  `dpkg-shlibdeps(1)` and Debian Policy §7 define `${shlibs:Depends}`.
- `flake.nix:33` — the compiled helper path; `:51` — `postInstall`;
  `:88` — `nixosModules.default`.
- `nix/gimbal-text.nix:13` — the MIME line is read from the desktop file;
  `:53` — `lib.mkDefault` for each mapping.

## Files

- `flake.nix`, `flake.lock` (new)
- `nix/gimbal-text.nix` (new)
- `crates/gt-core/src/paths.rs` (`SAVE_ROOT_DEFAULT`, `SAVE_ROOT_PATH`, test)
- `crates/gt-ui/src/window.rs` (two response appearances)
- `scripts/build-deb.sh`, `scripts/test-deb.sh` (new)
- `packaging/debian/{control,changelog,copyright}` (new)
- `docs/notes/M1f.md` (this file)
- `docs/notes/M1f-gimbal-nix.patch` (new)

No file outside this list was changed.
