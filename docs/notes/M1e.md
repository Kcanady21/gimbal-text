# M1e — command line, single instance and integration

Date: 2026-11-30. Base: `main` at `b2b3204` (M1d). No git command was run.

Unless a line is marked **[observed]** or **[inferred]**, a statement about the
code, a crate or a specification is **[read]** from this repository, the pinned
crate sources, the GTK/libadwaita sources or the GIR in `/usr/share/gir-1.0/`.

`scripts/check.sh` prints `all checks passed` (fmt, clippy `-D warnings`,
tests, release build, `cargo deny`). `cargo test --workspace` is **170
passed**: 89 `gt-core`, 12 `gt-save-root`, 69 `gt-ui`, 0 ignored.

## What landed

### The command line (`gt-core/src/cli.rs`, new)

`gimbal-text [OPTION…] [FILE[:LINE[:COL]]]…` is parsed by a pure function.
`parse_with` takes an `exists` test for ambiguous names; `parse` passes
`Path::exists`. `LINE` and `COL` are kept 1-based in [`OpenRequest`] and
turned into the buffer's 0-based values in `gt-ui::window::position`.

- **A `:` is part of the name when the whole argument is a file.** The test is
  made before any suffix is split, so `/tmp/a:12` opens that file, not `/tmp/a`
  at line 12. An `admin://` name is also tested through its plain path.
- Otherwise the last one or two all-digit colon suffixes are a position.
  `notes:12` is line 12, `notes:12:3` is line 12 column 3. `notes:`, `notes:12:x`
  and `notes:1:2:3` follow the same right-to-left rule; the last two numbers
  are read, so the third example is `notes:1` at 2:3.
- **`+LINE`** before a file sets that file's line as in Vim; a file's own
  `:LINE` wins over the pending `+LINE`. A `+LINE` with no following file, and
  a position of 0, are errors. A lone `+`, `+foo` and `+999…` (overflow) are
  ordinary paths.
- `--new-window`/`-n` and `--wait`/`-w` may appear before any file. `--` ends
  the options; after it every token, even `--wait` or `+12`, is a path.
- `--help`/`-h` and `--version`/`-V` are new in this part (not named in the
  brief) so the command line is usable. Help goes to the caller's stdout.
- Non-UTF-8 arguments are paths without a position.
- A `file://` argument, as a desktop file's `%U` produces, is decoded to its
  local path with `gio::File::for_uri` before parsing. `admin://` stays a URI
  for `paths::admin_path`. A non-local URI is left alone and fails at open.
- Sixteen tests cover the existing-name rule, admin URIs, all suffix shapes,
  `+line`, `--`, options, 0, overflow, help/version and relative names.

### One instance (`gt-ui/src/main.rs`, `gt-ui/src/app.rs`)

- The application is an `adw::Application` with
  `HANDLES_OPEN | HANDLES_COMMAND_LINE`.
- `command-line` skips `argv[0]` (GApplication passes the whole argv), parses,
  and opens files through the same `State::open_files` path as `open`.
- **The focused window** is preferred; `State` remembers the last window whose
  `is-active` turned true, so a launch from a terminal still lands in the
  window the user used last. The chosen window is `present()`ed. With no
  window, one is opened.
- `--new-window` creates a window even when others exist.
- Relative paths are resolved against **the caller's working directory**
  (`ApplicationCommandLine::cwd`), not the running instance's. That cwd is also
  used for the "whole argument exists" test, so `cd /tmp; gimbal-text a:12`
  finds `/tmp/a:12` when it exists.
- `admin://` targets stay URIs through the parser. `State::open_files` decodes
  them with `paths::admin_path` and uses the existing readable/admin open.
- `open` (GIO's signal) opens its local files in the focused window; the
  `hint` is ignored.
- `activate` now raises the last focused window instead of always creating a
  new one. The ☰ menu's **New Window** still uses `window.new`.
- A new window's empty untitled tab is reused by the first command-line file,
  so `gimbal-text file` does not show a blank tab in front of it.

### `--wait`

- `open_files` returns one stable tab id per tab it opened or raised.
- `State::wait_for_tabs` runs a nested `glib::MainLoop` **inside the
  `command-line` handler**. GIO keeps the launching process alive until that
  handler returns (see citations), which is exactly what `$EDITOR` and
  `git commit` need. Nothing busy-loops: `tab_closed` wakes the loop when the
  last followed tab goes away.
- `close_tab_now` reports a closed tab by id. A window close also reports all
  of its tabs, from `close-request`.
- `app.quit` calls `cancel_waiters` before quitting, so a `--wait` handler
  cannot keep a quitting process alive.
- This blocks only the invoking process; the primary keeps running its UI in
  the nested loop, and further command lines are handled normally.

**A latent close bug was fixed while testing `--wait`.** `GtkWidget::destroy`
is emitted from `dispose` (`gtk-4.22.4:gtk/gtkwidget.c:7674`), not from
`gtk_window_destroy`. Because `State` holds an `Rc` to the window, the
existing `connect_destroy` handler never ran on a normal window close; the
window list only shrank when the process exited. `close-request` is emitted
synchronously by `gtk_window_close` (`gtk-4.22.4:gtk/gtkwindow.c:1468` and
`:3869`) and is now where the window unregisters and wakes a `--wait`. The
`destroy` handler is kept as a no-op safety net.

### Vim mode and app shortcuts (the M1b/M1c follow-up)

While `/vim_mode` is on, these five application accelerators are not installed,
so GtkSourceView's Vim context receives the keys:

| Key | Command it otherwise runs |
|---|---|
| Ctrl+W | `tab.close` |
| Ctrl+I | `view.goto-line` |
| Ctrl+H | `edit.replace` |
| Ctrl+G | `edit.find-next` |
| Ctrl+Shift+G | `edit.find-previous` |

- The filter compares accelerator strings after lowercasing, so a rebinding to
  e.g. `<Control><Shift>G` is also released.
- The ☰ menu still lists every command and its configured shortcut
  (`config.accelerator` is unchanged); only the application accelerator is
  absent.
- `apply_shortcuts` runs at startup (so a config with `vim_mode = true` starts
  released) and on every `view.vim-mode` toggle. Toggling back installs all
  five again.

### Root helper rules (M1d review)

- `gt-ui/src/root.rs`: `GIMBAL_TEXT_SAVE_ROOT` is honoured only under
  `cfg(debug_assertions)`. A release build always uses the installed path, or
  the helper next to the binary when the installed one is absent, so no
  environment variable can choose what `pkexec` runs.
- `packaging/io.github.kcanady21.GimbalText.policy`: `<allow_active>` is now
  `auth_admin` (was `auth_admin_keep`). Every administrator open and save asks
  for the password; nothing is remembered. The policy comment says so.
- The tab shield's tooltip is still “Saved as administrator”; it does not claim
  a remembered password.

### Packaging (`packaging/`)

- `io.github.kcanady21.GimbalText.desktop`: `Exec=gimbal-text %U`,
  `StartupNotify=true`, a **New Window** desktop action, and one `MimeType=`
  line.
- GNOME Text Editor's current desktop file lists only `text/plain` and
  `application/x-zerosize`. The brief also asks for Markdown and common source
  and config types, so the line is that pair plus `text/markdown`, `text/x-nix`
  and the types this host's shared-mime-info gives those files (for example
  `text/x-csrc`, `text/rust`, `text/x-go`, `application/toml`,
  `application/yaml`, `application/sql`, `application/x-desktop`), plus a few
  common aliases. `desktop-file-validate` is clean.
- **No `DBusActivatable=true`:** there is no `org.freedesktop.Application`
  `.service` file yet. M1f's install (or a later packaging part) must add one
  before that key is safe.
- `icons/io.github.kcanady21.GimbalText-symbolic.svg`: placeholder symbolic
  document, 128 × 128, theme foreground `#2e3436`. The desktop file points its
  `Icon=` at this name. M1f installs it into `hicolor/scalable/apps/`; Kyle's
  real icon replaces it.

## Decisions and deviations worth review

1. **`--wait` blocks the `command-line` handler with a nested main loop.** GIO
   documents that the launching process exits when the primary's handler
   returns, and the command-line D-Bus call uses an indefinite (`G_MAXINT`)
   timeout. The alternative, polling, was tried and failed because a closed
   tab's `GtkSourceBuffer` can outlive the tab; tab ids are deterministic.
2. **Tab ids are allocated by `State` and never reused in one process.** Every
   removal path reports the id: `close_tab_now` and `close-request`. This is
   also what makes `--wait` work when the last tab closes its window.
3. **`connect_close_request` now unregisters the window and reports its tabs.**
   This is a behaviour fix outside M1e's stated feature list, found by the live
   test. It also makes the “window: closed (N open)” log truthful.
4. **`gio =0.22.11` is a direct dependency with the `v2_80` feature.** It is the
   same crate and exact version `gtk4 0.11.5` already uses, not a new crate.
   The feature makes `ApplicationCommandLine::print_literal` available, so
   `--help` from a second launch prints to *that* launch's terminal. GTK 4.22
   requires GLib ≥ 2.84 (`gtk-4.22.4:meson.build:15`), so GLib 2.80 is safe.
   `cargo deny` passes. The root `Cargo.toml` is outside the brief's Output
   list, but the workspace rule pins every dependency there; the line is
   `gio = { version = "=0.22.11", features = ["v2_80"] }` under
   `[workspace.dependencies]`.
5. **`--help` and `--version` exist.** The brief names only the path grammar
   and `--new-window`/`--wait`; a CLI without them would be unfriendly. Error
   text names the bad option and points at `--help`; usage errors exit 2.
6. **The parser's own existence test uses the caller's cwd.** Without this, a
   second launch from another folder would split a real `a:12` file into
   `a` at line 12. The stored relative path is joined with the same cwd only
   for the actual open.
7. **The empty first tab is reused rather than removed.** Removing the only
   tab closes the window, so a new command-line window would flash and vanish.
   Reuse keeps the window and avoids a blank tab. `next_untitled` still counts
   the reused tab, so a later New Tab is “Untitled 2”; harmless and noted.
8. **`admin://` is accepted on the command line.** It is not in the brief's
   grammar, but it is what Gimbal Files' “Open as Administrator” passes
   (see Integration). `paths::admin_path` already owned the decoding.
9. **MIME list is longer than GNOME Text Editor's current two entries.** This
   follows the brief's “common source and config types” wording; the desktop
   validator accepts the long line. `text/x-nix` is declared even though this
   Ubuntu host reports `.nix` as `text/plain` (Gimbal OS may add it).
10. **The window is now raised by `activate`,** instead of always creating a
    window. This is needed for single-instance behaviour and matches the New
    Window command.
11. **`docs/notes/M1d.md` was edited** (outside the brief's Output list) for
    the carried-over `auth_admin` change and the debug-only environment
    override. The brief explicitly asks for stale `auth_admin_keep` notes to
    be corrected.
12. **No new commands were added to `command::COMMANDS`.** Command-line
    opening is not a menu action; the existing `file.open-path` still serves
    Gimbal Files and other callers.
13. **`file://` arguments are decoded before parsing.** A desktop `Exec=%U`
    passes URIs, and the custom `command-line` handler bypasses GIO's own
    conversion; without this the desktop launch would try to open a file
    literally named `file:///…`.
14. **Known gap, not fixed:** closing a whole window with the X button still
    does not ask to save modified tabs; only the per-tab Close command does.
    `--wait` treats such a window close as those tabs closing. This is an M1b
    window-close gap, unchanged by M1e; it is called out so a `$EDITOR` user
    knows to close the tab, not the window, when there are unsaved edits.

## Verified

- **[observed]** `./scripts/check.sh` → `all checks passed`.
- **[observed]** `cargo test --workspace` → 89 + 12 + 69 = 170 passed, 0
  failed.
- **[observed]** `desktop-file-validate packaging/io.github.kcanady21.GimbalText.desktop`
  → no output, exit 0.
- **[observed]** `xmllint --noout` on the policy and the icon → valid.
- **[observed]** a 10-second private-`XDG_*` release launch:
  - `--help` and `--version` print and exit 0, with a running instance too
    (the output reaches the second launch's stdout);
  - `--nope` prints `unknown option "--nope"` and exits 2;
  - a second launch of `two.txt:2` exits 0 and the primary logs a second tab;
  - `file:///tmp/…/one.txt` and `file:///tmp/…/a%20b.txt` (from `%U`) load as
    `/tmp/…/one.txt` and `/tmp/…/a b.txt`;
  - `--new-window two.txt` exits 0 and the primary logs a new window;
  - GIO's `Open` D-Bus call with a `file://` URI opens the tab;
  - `--wait` on an already running instance blocks, and closing that tab with
    `org.gtk.Actions` `tab-close` returns the launching process with 0 while
    the primary keeps the other tab;
  - a *local* `--wait` (no instance running) blocks, then exits 0 when its only
    tab closes;
  - `app.quit` while a `--wait` is blocked returns the waiter 0 and exits;
  - with `vim_mode = true` in a private config, the five shortcut lines are
    absent from startup; toggling `view.vim-mode` off logs them again.
- **[observed]** from `/tmp/gimbal-text-m1e`, `gimbal-text 'a:12'` opened
  `/tmp/gimbal-text-m1e/a:12` in a primary whose cwd was the repo; a relative
  `two.txt` opened the tab with that name.
- **[observed]** every launch used private `XDG_CONFIG_HOME`,
  `XDG_STATE_HOME` and `XDG_DATA_HOME`; every process was stopped by PID with
  SIGTERM, and `pgrep -a gimbal-text` was empty afterwards.
- **[inferred]** no live keyboard input was possible, so the actual routing of
  the five Vim keys was not typed; the logs prove the accelerators are removed.

## Integration with Gimbal Files (no Gimbal Files change needed)

- **Open With:** Gimbal Files builds its submenu from GIO's recommended
  applications and keeps one only if its desktop file handles *all* selected
  types (`gimbal-files:crates/fm-core/src/openwith.rs:60`, `:74`). Declaring the
  type in `MimeType=` is therefore enough for “Open in Gimbal Text” to appear;
  no change is needed in Gimbal Files for the types in our list.
  Empty files are handled too: Gimbal Files maps `application/x-zerosize` back
  to the name-based type (`admin.rs`'s `lookup_type`), and our desktop file
  declares both.
- **Open as Administrator:** Gimbal Files classifies an application as
  `AppFamily::Gio` when `Exec` contains `%u`/`%U`
  (`gimbal-files:crates/fm-core/src/admin.rs:237`), and `admin_uri` then builds
  `admin:///…` for that family (`:281`, `:283`). Our `Exec=gimbal-text %U`
  therefore receives `admin:///etc/...`; `main.rs`/`State::open_files` decode it
  with `paths::admin_path`, and `file.open-path` already did the same. The
  password prompt comes from our own helper and now asks every time.
- **To prefer the plain path instead of `admin://`,** Gimbal Files would need a
  way to know that Gimbal Text saves root-owned files itself (for example an
  application-family or a “handles its own administrator saves” capability),
  and then to pass the plain path. That is a Gimbal Files brief; nothing in
  this part requires it.

## Still needs a live check by Claude or Kyle

- A real `git commit` with `GIT_EDITOR="gimbal-text --wait"` and `$EDITOR` set
  the same way: the commit must wait for the tab and continue after it closes.
- A real desktop launch (icon, `StartupNotify`, New Window action), and whether
  the symbolic placeholder reads acceptably at panel size.
- Two windows with focus moved between them; a launch from a terminal should
  open in the last-focused one and raise it on Wayland (focus-stealing rules
  may change what “raise” looks like).
- The five Vim keys in a live Vim tab: Ctrl+W, Ctrl+I, Ctrl+H, Ctrl+G and
  Ctrl+Shift+G must reach Vim, and the menu must still show them.
- On Gimbal OS with the helper installed: Save as Administrator asks every time
  (no `auth_admin_keep` window), a cancelled prompt says “Authorization was
  cancelled.”, and Gimbal Files' **Open as Administrator** on a text file lands
  in Gimbal Text through `admin://`.
- Whether `text/x-nix` is the type Gimbal OS gives `.nix`, and whether Gimbal
  OS sets Gimbal Text as the default for the listed types.
- `--wait` when the tab is closed by the window's X button, not by the tab
  command (the `close-request` path is shared, but a real click is the check).

## API citations

- `gio-0.22.11:src/auto/flags.rs:106`–`:109` — `HANDLES_OPEN` and
  `HANDLES_COMMAND_LINE`.
- `gio-0.22.11:src/application.rs:52` — `connect_open`; `:87` —
  `connect_command_line` (the handler's `ExitCode` becomes the launcher's
  status).
- `gio-0.22.11:src/auto/application_command_line.rs:48` — `arguments` (the
  whole argv, program name included); `:64` — `cwd`; `:141` / `:158` —
  `print_literal` / `printerr_literal` (gated on the `v2_80` feature).
- `glib-0.22.11:src/auto/main_loop.rs:20` — `MainLoop::new`; `:41` — `quit`;
  `:48` — `run`. `src/exit_code.rs:18` — `ExitCode::new`.
- `gtk4-0.11.5:src/auto/window.rs:1096` — `connect_close_request`;
  `:502` — `WindowExt::destroy` (not used for a tab close after the fix);
  `src/auto/widget.rs:1574` — `connect_destroy` (kept as a safety net).
- `gtk-4.22.4:gtk/gtkwindow.c:1468` — `gtk_window_close` returns when the
  window is unrealized; `:3855` — the default close-request; `:3869` —
  `gtk_window_emit_close_request`; `:7047` — `gtk_window_destroy`.
  `gtk-4.22.4:gtk/gtkwidget.c:7674`–`:7677` — the `destroy` signal is emitted
  from `dispose`.
- `/usr/share/gir-1.0/Gio-2.0.gir:9664`–`:9667` — the remote process waits for
  `done()`; `:9677`–`:9680` — “The launching instance exits once the signal
  handler in the primary instance has returned, and the return value … becomes
  the exit status.” This is the `--wait` contract.
- `gtk-4.22.4:meson.build:15` — GTK 4.22 requires GLib 2.84; the `v2_80`
  feature is therefore safe on every supported host.
- GNOME Text Editor's desktop source:
  `https://github.com/GNOME/gnome-text-editor/blob/main/data/org.gnome.TextEditor.desktop.in.in`
  — `MimeType=text/plain;application/x-zerosize;`, `Exec=gnome-text-editor %U`,
  `Actions=new-window`.
- `gimbal-files:crates/fm-core/src/openwith.rs:60` (`handles_all`) and `:74`
  (`submenu_apps`); `crates/fm-core/src/admin.rs:237` (`app_family`), `:281`
  (`admin_uri`), `:283` (`AppFamily::Gio => "admin://"`).
- `packaging/io.github.kcanady21.GimbalText.policy:21` — `auth_admin`; the
  polkit `policyconfig` DTD and `pkexec(1)` define the `exec.path` binding.

## Files

- `crates/gt-core/src/cli.rs` (new), `src/lib.rs` (`cli`, `VERSION`)
- `crates/gt-ui/src/main.rs`, `src/app.rs`, `src/window.rs`, `src/root.rs`
- `packaging/io.github.kcanady21.GimbalText.desktop` (new),
  `packaging/icons/io.github.kcanady21.GimbalText-symbolic.svg` (new),
  `packaging/io.github.kcanady21.GimbalText.policy`
- `Cargo.toml`, `crates/gt-ui/Cargo.toml` (`gio` with `v2_80`)
- `docs/notes/M1e.md`; `docs/notes/M1d.md` corrected for `auth_admin` and the
  debug-only override

## r1 — deferred `--wait`, one close dialog, installed helper only

Date: 2026-11-30. Same working tree as M1e; no git command was run. Unless
marked otherwise, a statement about the code, a crate or a specification is
**[read]** from this repository, the pinned crate sources, the GTK sources or
the GIR in `/usr/share/gir-1.0/`.

`scripts/check.sh` prints `all checks passed`. `cargo test --workspace` is
**177 passed**: 89 `gt-core`, 12 `gt-save-root`, 76 `gt-ui`, 0 ignored.

### R1: `--wait` without nested loops

- `State::wait_for_tabs` no longer runs a `glib::MainLoop`. It records the
  tab ids, a clone of the `gio::ApplicationCommandLine`, and an
  `ApplicationHoldGuard`, then returns. The `command-line` handler returns
  `glib::ExitCode::SUCCESS` at once.
- `Gio-2.0.gir:9769`–`:9803` is the deferred example: keep the
  `ApplicationCommandLine`, `g_application_hold`, and return `0`; finish later
  with `set_exit_status` and `done()`. `Gio-2.0.gir:9968` documents `done()`
  itself: for a remote invocation it ends the launching process, and it is
  called automatically only when the command line object is disposed.
- `finish_waiter` sets exit status 0 (`gio-0.22.11:src/application_command_line.rs:20`,
  `set_exit_code`, the binding's name for `g_application_command_line_set_exit_status`)
  and calls `done()` (`gio-0.22.11:src/auto/application_command_line.rs:40`).
  Dropping the waiter then releases the hold
  (`gio-0.22.11:src/application.rs:161`).
- `State::tab_closed` finishes every waiter whose last tab closed.
  `app.quit` still finishes every pending waiter the same way.
- **A local first launch is the same process as the primary.** Its
  `done()` is a no-op (`Gio-2.0.gir:9819`, “For local invocation, it does
  nothing”), so the process returns because the application hold is released:
  the tab close closes its window, `tab_closed` finishes the waiter, the hold
  drops, and `application.run()` returns. There is no nested loop and no
  special local branch.

**Live test (release build, private `XDG_*`, `org.gtk.Actions`).** A primary
was started first; then waiter A opened `a.txt`, waiter B opened `b.txt`.
The active tab was B; `tab-previous` selected A and `tab-close` closed it.

| Event | Time |
|---|---|
| A launched | 20:18:39.674 |
| A logged `waiting for 1 tab(s)` | 20:18:39.731 |
| B launched | 20:18:39.733 |
| B logged `waiting for 1 tab(s)` | 20:18:39.789 |
| A's tab closed | 20:18:39.794 |
| **A returned** (B still waiting) | **20:18:39.801** |
| B's tab closed | 20:18:39.803 |
| **B returned** | **20:18:39.809** |

Both waiters exited 0; the primary exited after B's last tab. The log has
`wait: waited tabs are closed` for A at 20:18:39.797 while B's waiter was still
alive, which is the bug M1e's nested loops produced in reverse.

- **Local first launch:** `gimbal-text --wait local.txt` started, logged
  waiting at 20:18:47.689, its only tab was closed with `tab-close`, and the
  process exited 0 at 20:18:47.747.
- **`app.quit` with a waiter:** a remote waiter logged waiting at
  20:18:47.946; `app-quit` ran at 20:18:47.948; the waiter exited 0 at
  20:18:47.955 and the primary exited.

### R2: one dialog before a window closes

- `close-request` now checks every tab in the window. If none is modified it
  unregisters the window and reports the tabs closed as before.
- If any is modified it returns `Stop` and shows one `adw::AlertDialog`:
  title **Save changes?**, a body that names the tabs, and **Cancel**,
  **Discard All**, **Save All** (default Save All, Escape is Cancel).
  - One tab: `“name” has unsaved changes.`
  - Several: `N tabs have unsaved changes:` followed by `• name` lines.
- **Save All** saves the modified tabs in order through the normal save path,
  so an untitled tab asks for a location and a root-owned tab follows the
  administrator-banner rule. A failed or cancelled save drops the completion
  callback: the window stays open and no waiter is told anything.
- **Discard All** removes each tab's pending snapshot and its recovery files,
  then closes.
- Only after all saves succeed, or after Discard All, does `proceed_close`
  set the `closing` flag and call `window.close()`; the second `close-request`
  unregisters the window, reports its tabs closed (finishing `--wait`) and
  lets GTK proceed.
- **Cancel** leaves the window, buffers, snapshots and waiters untouched.
- `app.quit` (Ctrl+Q, ☰ → Quit) runs the same decision for each window in turn
  and stops at the first Cancel. A window with nothing modified closes at
  once. The last window's close still finishes any remaining waiters.
- **Closing the last tab** after a per-tab Save/Discard now sets the same
  `closing` flag before `window.close()`, so the window-wide dialog does not
  ask a second time.
- **Logout:** `State` connects `GtkApplication::query-end`
  (`gtk4-0.11.5:src/auto/application.rs:283`) and sets `session_ending`.
  `close-request` then takes the silent path: it never shows the dialog, and
  recovery snapshots are kept. GTK's own logout path emits `query-end`
  (`gtk-4.22.4:gtk/gtkapplication-dbus.c:142`) and later quits the
  application directly (`:138`), so this is a second guard rather than the
  only one.
- **Pure logic and tests:** `window::tests::the_close_dialog_names_one_tab`,
  `the_close_dialog_lists_every_modified_tab` and
  `each_close_answer_maps_to_its_action` cover the body text and the
  Save All / Discard All / Cancel mapping. The per-tab dialog's existing
  `confirm_close` is unchanged.
- **Live check:** a recovered modified tab plus a `--wait` waiter were open;
  `app-quit` at 20:18:56.861 logged `quit asked across 1 window(s)` but did not
  log `window: closed` a second later. The primary and the waiter were both
  still alive, so the prompt stops a quit and tells no waiter anything. The
  three button outcomes need Kyle's hands.

### R3: release builds use only the installed helper

- `gt-ui/src/root.rs` now separates the pure `choose_helper` decision from the
  build:
  - **release:** the installed path (`gt_core::paths::SAVE_ROOT_PATH`) only;
    the environment variable and the next-to-the-binary folder are not read
    (`#[cfg(not(debug_assertions))]`).
  - **debug:** `GIMBAL_TEXT_SAVE_ROOT`, then the installed file if it exists,
    then `target/…/gimbal-text-save-root` next to the running binary.
- `run` checks the chosen helper with `is_file()` before building the `pkexec`
  argv. A missing helper logs once and returns
  `Err("The administrator helper isn't installed.")` (constant
  `HELPER_MISSING`); `pkexec` is never spawned. The window's existing
  `request_admin_read` / `save_admin` callbacks show it as
  “Cannot open/save as administrator: The administrator helper isn't
  installed.”
- The exact argv is built by `command_with` from the helper that was checked,
  not by looking the path up a second time.
- **Tests:** `root::tests::a_debug_build_honours_the_environment_override`,
  `a_debug_build_prefers_the_installed_helper`,
  `a_debug_build_falls_back_to_the_binary_folder` and
  `a_release_build_uses_only_the_installed_path`. The last one passes a
  malicious environment value and a user-writable binary-folder helper and
  asserts the installed path wins.

### Verified

- **[observed]** `./scripts/check.sh` → `all checks passed` (fmt, clippy
  `-D warnings`, 177 tests, release build, `cargo deny`).
- **[observed]** the three live runs above: two remote waiters in close order,
  a local first launch, and `app.quit` finishing a waiter.
- **[observed]** the R2 prompt stopped `app-quit` with a modified recovered
  tab; no waiter was told anything and the primary stayed alive.
- **[observed]** the release build refused to `pkexec` a helper next to its
  own binary: launching it on `admin:///etc/shadow` logged at 20:19:50.718
  `admin: the administrator helper is not installed at /usr/libexec/gimbal-text-save-root`,
  then `admin: cannot read /etc/shadow: The administrator helper isn't installed.`
  `pgrep -c pkexec` was 0, even though `target/release/gimbal-text-save-root`
  exists on this host.
- **[observed]** every launch used private `XDG_CONFIG_HOME`,
  `XDG_STATE_HOME` and `XDG_DATA_HOME` under
  `/tmp/gimbal-text-m1e-r1*`; every process was stopped by PID with SIGTERM
  (or exited on its own), and `pgrep -a gimbal-text` was empty afterwards.
- **[inferred]** the three dialog buttons and the logout path were not clicked:
  no pointer or keyboard input is allowed. The pure tests and the blocked-quit
  run are the evidence available without Kyle.

### API citations

- `gio-0.22.11:src/auto/application_command_line.rs:40` — `done()`.
- `gio-0.22.11:src/application_command_line.rs:18`–`:27` —
  `exit_code`/`set_exit_code`, the safe names for
  `g_application_command_line_get/set_exit_status`.
- `gio-0.22.11:src/application.rs:161` — `hold()` and its guard.
- `/usr/share/gir-1.0/Gio-2.0.gir:9677` — the normal launch contract;
  `:9769`–`:9803` — the deferred example (hold, keep the command line,
  return 0); `:9968`–`:9987` — `done()` and its automatic call on dispose.
- `gtk-4.22.4:gtk/gtkapplication-dbus.c:142` — `query-end` on `QUERY_END`;
  `:138` — `g_application_quit` on `ENDING`. `gtk-4.22.4:gtk/gtkapplication.c:723`
  — the signal documentation.
- `gtk4-0.11.5:src/auto/application.rs:283` — `connect_query_end`.
- `gtk-4.22.4:gtk/gtkwindow.c:3869` — `gtk_window_emit_close_request`; the
  existing `connect_close_request` citation above still applies.
- `libadwaita-0.9.2:src/auto/alert_dialog.rs:40` — `AlertDialog::new`;
  `src/alert_dialog.rs:25` — `add_responses`; `:32` — `choose`;
  `src/auto/alert_dialog.rs:602` / `:613` — `set_close_response` /
  `set_default_response` (the same API `confirm_close` already used).

### Files changed in r1

- `crates/gt-ui/src/app.rs`, `src/window.rs`, `src/main.rs`, `src/root.rs`
- `docs/notes/M1e.md` (this section)

M1e's known-gap item 14 (“closing a whole window with the X button still does
not ask”) is fixed by R2.
