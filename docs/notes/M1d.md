# M1d — root-owned and generated files

Date: 2026-11-30. Base: `main` at `9b90fe8` (M1c), as the brief states. No git
command changed the tree.

`scripts/check.sh` prints `all checks passed` (fmt, clippy `-D warnings`, tests,
release build, `cargo deny`). `cargo test --workspace` is **147 passed**:
73 `gt-core`, 12 `gt-save-root`, 62 `gt-ui`, 0 ignored.

## What landed

### Path rules (`gt-core/src/paths.rs`, pure and tested)

- `is_generated(path)` is **true** when the path is inside `/nix/store`, or any
  link it resolves through points into the store. A test passes an explicit
  fake store (`is_generated_in`) under `/tmp`.
  - It walks components, resolving every symlink itself instead of only
    calling `canonicalize`, so a chain into the store is found even when the
    final path leaves it again.
  - `.`/`..` are applied in order; `link/..` still counts because the link was
    inside the store. Chains stop after 40 hops.
  - This covers `/nix/store` directly, a link to a store file, a link chain,
    a link that only passes through the store, and a missing path (false).
- `needs_admin(path)`:
  - existing path: `access(W_OK)`, not an owner/uid comparison, so ACLs and
    supplementary groups count;
  - missing path: `access(W_OK | X_OK)` on its folder, i.e. can this user
    create entries there.
- `can_read(path)` uses `access(R_OK)`; the open error path uses it to tell
  "unreadable, offer the helper" from every other load failure.
- `admin_path("admin:///etc/x")` → `/etc/x`. Percent escapes are decoded as
  bytes (so `%FF` survives), `admin://localhost/etc/x` is accepted, and a
  relative or malformed URI is refused. The tests are adapted from the exact
  URIs Gimbal Files' `admin_uri` produces (`../gimbal-files` `admin.rs`).
- `generated_message(has_gimbal_config)` is the banner text, with the
  `(in /etc/gimbal)` suffix only when the folder exists.

### The helper (`gt-save-root/src/main.rs`)

`gimbal-text-save-root read <path>` and `write <path>` are implemented. Every
message goes to stderr as `[gimbal-text-save-root] …`; stdout is only `read`'s
bytes. Exit codes are distinct:

| Code | Refusal |
|---|---|
| 2 | usage |
| 3 | not an absolute path |
| 4 | inside `/nix/store`, `/proc`, `/sys`, `/dev` or `/run` |
| 5 | final component is a symlink |
| 6 | not a regular file |
| 7 | over 64 MiB |
| 8 | I/O error |

- The folder is `canonicalize`d (so folder symlinks are resolved); the final
  component is checked with `symlink_metadata` and never followed. The
  resolved path is checked against the protected prefixes again, so
  `/etc/../proc/...` and a folder link into `/proc` are refused.
- `read` refuses from metadata size and again after reading. `write` reads at
  most 64 MiB + 1 byte from stdin and refuses the +1 before touching a file.
- Existing file: sibling temp (`O_EXCL`, 0600), write + `fsync`, owner/group,
  mode (after chown, so set-id bits survive), all extended attributes, rename
  over the original, then `fsync` of the folder. The folder fsync is logged if
  the filesystem refuses it after the rename already succeeded.
- New file: `O_EXCL`, 0644, owner/group passed by the caller (the real helper
  passes 0/0). If the folder has a default ACL the kernel applies it and the
  explicit mode is skipped; otherwise 0644 is set after creation. A failure
  (for example chown) removes the half-created file.
- Attributes: every xattr on the original is copied. The three that matter for
  the brief are `security.selinux`, `system.posix_acl_access` and
  `system.posix_acl_default`; if the original lacks them, they are removed
  from the temp so a folder's default ACL cannot add one. A failure is logged
  and the save continues (some filesystems and the normal-user test
  environment do not allow the attribute).

### Polkit and the app bridge

- `packaging/io.github.kcanady21.GimbalText.policy` declares
  `io.github.kcanady21.GimbalText.save-root`, message
  “Authentication is required to save a file as administrator.”,
  `auth_admin` for the active session (changed from `auth_admin_keep` in
  M1e, so every save asks), and the `exec.path` annotation
  `/usr/libexec/gimbal-text-save-root`.
- `gt-core::paths::SAVE_ROOT_PATH` is the same path. A development build falls
  back to the helper next to `gimbal-text` (`target/…`);
  `GIMBAL_TEXT_SAVE_ROOT` overrides it only in a debug build (M1e).
- `gt-ui/src/root.rs` runs `pkexec <helper> <read|write> <path>` with
  `gio::Subprocess` (stdin/stdout/stderr pipes) and
  `communicate_future(Some(bytes))`, so the password dialog never blocks the
  main loop. Exit 126/127 become “Authorization was cancelled.” and “not
  installed or not authorised”; other failures use the helper's last stderr
  line.

### The editor

- A loaded path is tested with `is_generated`; generated tabs get
  `View::set_editable(false)` and a permanent banner. Copying and selection
  still work. Every edit path is also closed off: Replace One/All, line-ending
  changes, Vim mode and spell-check correction actions are refused or
  disabled, so a programmatic command cannot modify a “read-only” buffer.
  **Save** on such a tab shows the banner text as a toast and writes nothing;
  **Save As** is allowed and, once saved outside the store, clears the
  read-only state (and re-enables Vim if the config asks for it).
- `Notice` gains `NeedsAdmin`, `Unreadable` and `Generated`, and the banner
  gains **Save as Administrator** and **Open as Administrator** buttons. The
  commands are `file.save-as-admin` and `file.open-as-admin`.
- A normal save of a file that `needs_admin` only sets the banner
  “You don't have permission to save this file.” It never starts `pkexec`
  automatically.
- An unreadable open keeps the path and name and offers **Open as
  Administrator** instead of renaming the tab “Untitled”. The helper's `read`
  fills the buffer; the tab is then marked as an administrator tab.
- After an administrator save the tab shows the `security-high-symbolic`
  shield in its pill and every later save of that tab goes through the helper.
  A successful save also updates the monitor, recent files and recovery state.
- `admin://` arguments to `file.open-path` become plain paths: readable files
  open normally, unreadable ones go straight through the helper.
- A `loaded` flag stops any save of a path whose bytes never arrived. Without
  it, Ctrl+S on a just-failed unreadable open could offer to replace the file
  with an empty buffer.

## Decisions and deviations worth review

1. **New dependencies:** `rustix =1.1.6` (gt-core) and `xattr =1.6.1`
   (gt-save-root), both pinned in `[workspace.dependencies]`. Reasons:
   `access(2)` with ACL and supplementary-group rules and extended attributes
   have no `std` API, and both crates forbid unsafe code at the workspace
   level. Licences are MIT/Apache-2.0; `cargo deny` passes. `xattr` already
   uses `rustix` on Linux, so the helper's tree stays small.
2. **The installed helper path is `/usr/libexec/gimbal-text-save-root`.**
   M1f must install it there, root-owned and not writable by users (pkexec
   refuses otherwise), and install the policy under
   `/usr/share/polkit-1/actions/`. The policy and
   `paths::SAVE_ROOT_PATH` must stay identical.
3. **`needs_admin` uses `access(2)`, not mode bits.** An ACL that grants write
   access therefore saves normally; a root-owned 0644 file the user cannot
   write offers the helper. A read-only filesystem also reports “needs admin”,
   because access(2) fails there; the helper's save then fails with the
   filesystem's own message.
4. **Generated detection follows link chains itself.** Plain
   `canonicalize` loses an intermediate link that points into the store and
   then leaves it; the brief asks for “any link it resolves through”.
5. **The generated banner is forced by `sync_banner` while
   `tab.generated` is set.** Other notices cannot hide it, and there is no
   Dismiss button. `file.dismiss-notice` cannot remove it.
6. **The administrator save serialises the buffer itself.** It cannot use
   `GtkSourceFileSaver` because the bytes must go to the helper's stdin.
   `gt-core::format::text_for_disk` adds GtkSourceView's implicit final
   newline when needed and applies LF/CRLF/CR; GLib converts the chosen
   charset. Consequences:
   - a UTF-8 BOM is not written, the same M1c limitation as `FileSaver`;
   - the helper's `read` has no GtkSourceView detector, so invalid UTF-8 is
     decoded as Latin-1 and a later administrator save writes Latin-1 back.
     `.editorconfig` `charset` still wins for the save, as in M1c;
   - the normal and administrator paths share `prepare_buffer_for_save`, so
     trimming and final-newline rules, and their undo behaviour, are the same.
7. **No automatic administrator save.** `file.save-as-admin` exists for the
   banner; `file.save` only shows the banner. Closing a dirty tab and choosing
   Save follows the same rule.
8. **Open as Administrator is automatic only for an `admin://` argument.**
   A missing `R_OK` from any other open shows the banner instead.
9. **`Save As` is allowed for generated and unreadable files only after their
   contents loaded**; the `loaded` guard above prevents an empty write. Once a
   generated file is saved elsewhere it becomes an ordinary editable tab.
10. **The helper copies all xattrs, not only the three named ones.** It
    removes `security.selinux` and the two ACL attributes when the original
    lacks them. Attribute failures are warnings; the mode and owner are still
    applied.
11. **Running the helper as a normal user** cannot create a `root:root` new
    file: it fails, cleans up and exits 8. The unit test passes the current
    uid/gid so the mode/content logic is testable; the real `pkexec` path
    passes 0/0.
12. **The folder `fsync` failure is a warning, not a failed save**, because it
    happens after the rename has already committed the file.
13. **`gt-core` gained `paths.rs`; no change was needed in `deny.toml`.**
    `gt-save-root` depends only on `xattr`; it does not link `gt-core`, GTK or
    GIO.

## Verified

- **[observed]** `./scripts/check.sh` → `all checks passed`.
- **[observed]** `cargo test --workspace` → 73 + 12 + 62 = 147 passed, 0
  failed.
- **[observed]** `xmllint --noout packaging/io.github.kcanady21.GimbalText.policy`
  → no output (valid).
- **[observed]** helper as the normal user on `/tmp/gimbal-text-*`:
  - `write` on a 0640 file wrote `new\nline\n`, kept `640 1000 1000`; temp and
    mode survived;
  - `read` returned exactly the bytes;
  - symlink final component → exit 5, `refusing: the final component is a
    symlink`;
  - `/nix/store/x` → exit 4, protected directory;
  - a folder → exit 6, not a regular file;
  - a relative path → exit 3, must be absolute;
  - a missing file on `read` → exit 8, “the file does not exist”;
  - a new path as the normal user → exit 8 and the half-created file was
    removed (chown to root refused, as expected outside pkexec).
- **[observed]** unit tests cover every refusal code, the 64 MiB boundary,
  reading exact bytes, existing-file mode/owner and `user.*` xattr copying
  (when the test filesystem supports it), new-file mode/content, cleanup and
  the policy/banner text.
- **[observed]** a 10-second release-build launch with private
  `XDG_{CONFIG,STATE,DATA}_HOME` under `/tmp/gimbal-text-*` opened its untitled
  tab and exited only when `timeout` sent SIGTERM; no panic or new warning from
  the M1d code.
- **[inferred]** no live in-app test was possible for the new commands: M1e
  (opening a path from the command line) has not landed, the file chooser
  needs a portal session, and agents cannot inject pointer or keyboard input.
  The helper logic itself was exercised directly.

## Still needs a live check by Claude or Kyle

- Install the helper at `/usr/libexec/gimbal-text-save-root` and the policy,
  then **Save as Administrator** on a root-owned file, including a second
  save (which asks again under `auth_admin`), and a cancelled password.
- Preserve a real SELinux label and a real POSIX ACL through an administrator
  save (the unit environment only has `user.*` xattrs).
- Open a root-owned unreadable file normally → **Open as Administrator**; and
  open `admin:///etc/...` from Gimbal Files' “Open as Administrator”.
- A file in `/nix/store`, directly and through a symlink, opens read-only, the
  banner appears, copying works, and Save does nothing. Check the banner's
  `(in /etc/gimbal)` suffix on Gimbal OS and its absence on the Ubuntu
  desktop.
- The shield in the tab after an administrator save, and the toast/banner
  wording and layout.
- Save As from a generated file clears read-only; save of a still-loading or
  unreadable tab does not write an empty file.

## API citations

- `rustix-1.1.6:src/fs/abs.rs:244` — `access`; `src/backend/libc/fs/types.rs:15`
  — `Access` flags (`READ_OK`, `WRITE_OK`, `EXEC_OK`).
- `xattr-1.6.1:src/lib.rs:43` — `get`; `:61` `set`; `:79` `remove`; `:100`
  `list`.
- `gio-0.22.10:src/auto/subprocess.rs:25` — `newv`; `:129`
  `communicate_future`; `:190` `exit_status`; `:202` `has_exited`.
- `gio-0.22.10:src/auto/flags.rs:2969`–`:2978` — the three pipe flags.
- `glib-0.22.11:src/bytes.rs:69` — `Bytes::from_owned` (stdin to the helper).
- `glib-0.22.11:src/convert.rs:57` — `convert` (Latin-1 fallback and admin-save
  charset).
- `sourceview5-0.11.3:src/auto/encoding.rs:64` — `Encoding::from_charset`.
- `gtk4-0.11.5:src/auto/text_view.rs:1071` — `set_editable` (read-only
  generated tab); `src/auto/image.rs:74` — `Image::from_icon_name` (shield).
- `/usr/share/gir-1.0/Gio-2.0.gir` — `GSubprocess` communicate semantics:
  `g_subprocess_communicate` writes the given bytes to the stdin pipe, reads
  stdout/stderr to EOF, and reaps the child.
- `pkexec(1)` and the polkit `policyconfig` DTD — the `exec.path` annotation
  binds the helper program to the action; `auth_admin` asks on every save.

## Files

- `crates/gt-core/src/paths.rs` (new), `src/format.rs`, `src/command.rs`,
  `src/lib.rs`, `Cargo.toml`
- `crates/gt-save-root/src/main.rs`, `Cargo.toml`
- `crates/gt-ui/src/root.rs` (new), `src/window.rs`, `src/header.rs`,
  `src/app.rs`, `src/main.rs`, `src/look/css.rs`
- `packaging/io.github.kcanady21.GimbalText.policy` (new)
- `Cargo.toml`, `Cargo.lock`
- `docs/notes/M1d.md`
