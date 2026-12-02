# Gimbal Text: rules for agents

Gimbal Text is an open-source text and code editor in Rust on GTK4 + libadwaita
+ GtkSourceView 5, for Wayland. It replaces GNOME Text Editor as Gimbal OS's
default once M1 is done. Kyle owns it and approves every change. Agents write
the code from briefs in `../gimbal-text-prompts/`. Claude reviews each return,
runs the live checks and commits. Read the brief you were given before writing
code, and `../gimbal-text-prompts/SCOPE.md` for the settled decisions.

## Layout

```
Cargo.toml          the workspace; every dependency pinned with =x.y.z
crates/gt-core      commands, config, file formats, recovery, path rules. No GTK.
crates/gt-ui        the GTK4 + libadwaita + GtkSourceView app
crates/gt-save-root the root save helper. No GTK, no GIO
packaging/          .desktop, polkit policy, icon, MIME list
scripts/check.sh    fmt, clippy, test, release build, cargo deny
docs/notes/         one notes file per part (M1a.md, M1b.md, …)
```

- `gt-core` and `gt-save-root` have `#![forbid(unsafe_code)]` and must never
  depend on gtk4, gdk4, libadwaita or sourceview5 (`deny.toml` enforces this).
- Only `gt-ui` uses the toolkit. In `gt-ui`, each `unsafe` block (expected only
  in the copied blur module) keeps a `// SAFETY:` comment and a line in the
  notes.
- The look module is copied from Gimbal Files. Each copied file carries a
  second header line naming the source:
  `// Copied from gimbal-files 7a56702 crates/fm-ui/src/look/<file>`.

## Paths and toolchain

```
PROJ="/home/kyle/Documents/03.) Code-Projects/gimbal-text"
T="$HOME/.rustup/toolchains/1.95.0-x86_64-unknown-linux-gnu/bin"
```

Quote every path: the folder names contain a space and parentheses. The distro
`cargo` 1.93.1 has no `fmt` or `clippy`, so run every cargo command with
`PATH="$T:$PATH"`.

## Done means (every change)

From `$PROJ`, all of these pass:

```
PATH="$T:$PATH" cargo fmt --all --check
PATH="$T:$PATH" cargo clippy --workspace --all-targets -- -D warnings
PATH="$T:$PATH" cargo test --workspace
PATH="$T:$PATH" cargo build --workspace --release
PATH="$T:$PATH" cargo deny check
```

`scripts/check.sh` runs all five in order and stops at the first failure.
It runs the tests on a private display (`scripts/headless.sh`: a headless
Mango, or Broadway), because the UI tests open real windows, and on Kyle's
desktop they take his keyboard focus. Run any other UI test command the same
way: `scripts/headless.sh cargo test -p gt-ui <name>`. Never run UI tests on
the desktop's own display.

## What you may run

- The commands above. Cargo may download the crates pinned in `Cargo.lock` from
  crates.io. Nothing else may be downloaded.
- The app, **only** on files under `/tmp/gimbal-text-*` that you created. Run
  it for at most 10 seconds at a time, and stop it by its PID with SIGTERM.
  Never leave it running. Point `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and
  `XDG_DATA_HOME` under `/tmp/gimbal-text-*` every time, so it never reads or
  writes Kyle's real `~/.config/gimbal-text` or `~/.local/state/gimbal-text`.
  If Kyle's instance is already running (`pgrep -a gimbal-text`), a plain
  launch hands its arguments to his window (GApplication); don't launch then.
  Never use `dbus-run-session` to get around it: each private session leaves
  about 15 services running (accessibility bus, account and volume monitors,
  portals), and repeated launches exhaust Kyle's inotify limit.
- Read-only commands: `pkg-config`, `ls`, `grep`, and reading files anywhere.

## What you must never do

- Only ChatGPT (the primary reviewer) and Claude may run git commands. They may
  run read-only git commands for reviews. Git commands that change files,
  staging, commits, branches or remotes require Kyle's explicit approval; push
  only when Kyle says "push". Other coding agents must run no git commands,
  including read-only ones. No `sudo` for any agent.
- No pointer or keyboard injection of any kind: no `/dev/uinput`, `wtype`,
  `ydotool` or `xdotool`. Claude does every live interaction.
- No compositor actions, no changes to `~/.config` (Noctalia, GTK, the
  compositor) and no `gsettings set`.
- **Never delete, move or trash a user file.** Tests use scratch folders under
  `/tmp/gimbal-text-*` that they create and remove themselves. In the app,
  deletes go to the trash by default.
- Don't edit a file your brief doesn't list under Output. If something outside
  your files needs a change, say so in your notes.

## How to write the code

- **Verify, don't recall.** GTK4, libadwaita, GtkSourceView and GIO APIs change.
  Check every name against:
  - the pinned crate source in `~/.cargo/registry/src/*/<crate>-<version>/`, or
    docs.rs at that exact version;
  - GTK's own C source in `../gimbal-refs/gtk-4.22.4/` and libadwaita's in
    `../gimbal-refs/libadwaita-1.9.1/`;
  - GtkSourceView's 5.18 headers in `/usr/include/gtksourceview-5/` and the
    `sourceview5` crate source under `~/.cargo/registry`.
  When you use something non-obvious, cite `crate-version:path:line` in your
  notes.
- **Small changes.** One feature or fix per brief, with a summary Kyle can
  review in minutes.
- **No new dependency without a reason.** Write the reason in your notes. Pin
  it in `[workspace.dependencies]` with `=x.y.z`, and keep its license
  GPL-3.0-compatible (`cargo deny check` enforces this).
- **`gt-core` has no GTK.** Only `gt-ui` uses GTK, GDK, libadwaita or
  GtkSourceView (`deny.toml` enforces this).
- **Every action is a named command.** Menus, buttons and shortcuts only ever
  dispatch commands from `gt-core`'s registry, so a caller can do only what
  Kyle has reviewed.
- **License header.** Every source file starts with
  `// SPDX-License-Identifier: GPL-3.0-or-later` (`#` for shell, TOML, YAML).
- **Attribution.** Ideas from GNOME Text Editor, gedit, Kate, Helix or Zed are
  fine. Adapted code keeps its origin and license in a comment.
- **Tests.** Unit tests for everything in `gt-core`. Put UI logic (layout
  arithmetic, hit tests, state transitions) in pure functions with tests as
  well. Kyle checks the rest by hand.
- **Logging.** `crate::log!` always writes to
  `$XDG_STATE_HOME/gimbal-text/logs/gimbal.log` and, with `GIMBAL_LOG=1`, to
  stderr as `[gimbal <secs.millis>] <module>: <message>`. Use
  `crate::log_verbose!` for high-volume lines.

## The look

- **No fixed sizes, colours, fonts or durations in widgets.**
  - Sizes come from the design tokens times the scale setting.
  - Colours come from the live theme (GTK named colours, as overridden by
    Noctalia's `~/.config/gtk-4.0/noctalia.css`).
  - The font family comes from the desktop unless the config overrides it.
  - Animation durations go through the shared motion setting (`ms(base)`).
- One shared look module holds the tokens, the generated stylesheet, the theme
  watcher, the opacity and blur, and the motion setting. Nothing else builds
  CSS.
- The syntax colours are generated from the same theme colours (M1b's
  `scheme.rs`); never hard-code one.
- Symbolic icons from the mockup are drawn as `gtk::Svg` paintables on
  `gtk::Image`. Loading them by name through the icon theme ignores their
  colour slots.

## Notes file

Each part writes `docs/notes/<part>.md` with:
- what you built;
- what you verified and how (the commands and their output);
- the API citations;
- what needs a live session (Claude checks those);
- anything you'd change outside your files.

Tag every claim **[read]**, **[observed]** or **[inferred]**.

## Stop and ask

Stop and write the question in your notes before anything irreversible, or
when what you find changes the plan.