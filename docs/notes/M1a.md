# M1a — skeleton, rules and the look

Written 2026-11-30 against the empty repo at `e1ab595` ("Start Gimbal Text"),
with Gimbal Files at `7a56702` as the source of the look. No git command ran,
the app was launched only with scratch `XDG_*` folders under `/tmp`, and no
pointer or keyboard input was injected.

## What was built

A new `gimbal-text` window that already looks like Gimbal Files:

- the custom header: ☰, a pill tab strip with one active "Untitled" pill, and
  the desktop's window buttons (from `gtk-decoration-layout`, filtered by the
  compositor's capabilities);
- the live Noctalia theme (the same watcher as Gimbal Files), the 0.85
  translucency, and the `ext-background-effect-v1` blur path;
- `scale` (0.50–1.00), `opacity` (0.50–1.00), `font`, `editor_font` and an
  empty `[shortcuts]` table in `gt-core`, with every invalid value replaced by
  its default and logged;
- the command registry with `app.quit`, `window.new`, `view.scale-up`,
  `view.scale-down`, `view.scale-reset`; the ☰ menu and every shortcut
  dispatch only those commands;
- `CLAUDE.md`, `deny.toml` and `scripts/check.sh` adapted from Gimbal Files.

## What was copied, and what was removed

Every copied file's second line is
`// Copied from gimbal-files 7a56702 crates/fm-ui/src/<file>`. Removals:

| File | Kept | Removed |
| --- | --- | --- |
| `look/tokens.rs` | spacing, control/header sizes, lines, radii, `PILL_W`, `DEFAULT_W/H`, type sizes, `ICON_TAB_CLOSE/NAV/HEADER_SMALL`, the colour roles `BG`…`RULE` | `LINE_HEAVY`, grid/section/pinned/dir/status tokens, drive bars, cells, sidebar, preview, `SEARCH_*`, `PATH_MIN`, `TRASH`, picker sizes, `ICON_ROW/PIN/GRID/SEARCH`, `PINNED_FG`, `PIN_SEL` (all file-manager-only) |
| `look/css.rs` | `window.gimbal-look`, `.gl-header`, `.gl-icon-button` (+ `nav`, `winbtn`, `float`, `maximize`, `close`), `.gl-strip`, `.gl-pill*`, `.gl-menu*`, `.gl-title`, `.gl-rule`, `.gl-mono/.gl-text`, `drag_layout` | every drive/grid/list/sidebar/preview/trash/search/open-with/properties/accordion rule, `bar_class`, `bar_css`, and P2ba's view-toggle budget from `header_fits` |
| `look/icons.rs` | Save, Float, Maximize, Close, NewTab and `FLOAT_PALETTE` | Folder, Save As and Discard icons and their palettes |
| `look/theme.rs` | verbatim (plus the origin line) | — |
| `look/blur.rs` | verbatim (plus the origin line) | `Blur::set_opacity` (no opacity command in M1a) |
| `look/mod.rs` | the one provider, theme watcher, monospace watcher | `Look::scale` and `set_opacity` (unused in M1a) |
| `log.rs` | the file sink, 1 MiB rotation, `GIMBAL_LOG=1` stderr, panic hook, GLib writer, `log!`/`log_verbose!` | the run marker and crash records, the fatal-signal handler with its `unsafe` libc block, `portal.log`, `install_quit_signals` |
| `header.rs` | ☰, the External-scroller header with window buttons outside it, the `Fixed` strip, the pill and its ✕, window-button rebuild from layout + caps, in-place Maximize/Restore swap, Float under niri, the decoration-layout and capability watchers, the pill slide CSS classes | the path bar, nav buttons, refresh, search, Trash, view toggle, accordion/overflow, drag reorder, Settings menu and portal rows, sort menus, FileManager1, admin/archive pills, and every `fm_core` `Window` dependency (4 236 → 466 lines) |
| `platform.rs` | `controls`, `window_buttons` and its tests, `toggle_float`/niri IPC | `title_bar_shell`, `window_decoration`, `decoration_for_shell`, `gtk_client_decorated`, `compositor_draws_title_bars`: P2bb's Settings choice needs a config key M1a does not have (see below) |

New files (not copied): `crates/gt-core/src/{lib,config,command}.rs`,
`crates/gt-ui/src/{main,app,window}.rs`, the `gt-save-root` placeholder, the
workspace `Cargo.toml`, `deny.toml`, `scripts/check.sh` and `CLAUDE.md`.

## Decisions and deviations worth review

- **`write_scale`.** Changing the scale from the ☰ menu writes `scale` back to
  the config through `toml_edit`, preserving comments and every other key, with
  a temp file and a rename. Without it the setting would not survive a restart.
  A missing file is started empty; a file that cannot be read or is not valid
  TOML is left untouched and the error logged, so a hand-editing typo cannot
  wipe the rest of the config (r1). **[read]** `toml_edit`'s document
  round-trip is tested in `config.rs`.
- **Dotted shortcut keys.** TOML reads `app.quit = "…"` under `[shortcuts]` as
  a nested table (`app` → `quit`). `config.rs` joins the nesting back with
  dots, so both that natural form and the quoted `"app.quit"` form work.
  Without it every unquoted key was silently dropped; the test
  `every_value_is_read` caught it.
- **The pill's ✕ closes the window.** Until M1b's tabs, a single document's
  close is the window's close.
- **`sourceview5 =0.11.3` is pinned but not used yet.** It is the release whose
  `[dependencies.gtk] version = "0.11"` matches `gtk4 0.11.5`
  (`sourceview5-0.11.3/Cargo.toml`); its `v5_18` feature selects the installed
  GtkSourceView 5.18. M1b uses it. **[read]**
- **P2bb's "Desktop's title bar" is not here.** The brief's M1a config list has
  no `title_bar` key, so the window is always Gimbal's libadwaita shell with
  its own buttons. The setting and the compositor-bar detection belong with
  Settings (M2); `platform.rs` keeps the P2ax layout/capability rules, which
  are the whole of the button behaviour.
- **Packaging and the helper are placeholders.** `packaging/` arrives with
  M1e/M1f; `gt-save-root` exists (`#![forbid(unsafe_code)]`) but refuses every
  call until M1d.
- **No `unsafe` anywhere.** The copied blur module needs none; the trimmed
  `log.rs` dropped the signal handler that did.

## Verification

Full gates, from the repo root, with the pinned toolchain on `PATH`:

```
./scripts/check.sh
==> cargo fmt --all --check
==> cargo clippy --workspace --all-targets -- -D warnings
==> cargo test --workspace
==> cargo build --workspace --release
==> cargo deny check
advisories ok, bans ok, licenses ok, sources ok
all checks passed
```

`cargo test --workspace`: **57 passed, 0 failed** (19 in `gt-core`, 38 in
`gt-ui`). **[observed]**

The CSS test the brief asks for is `look::css::tests::spec_rules`: the plain
stylesheet contains no `#`, `rgb(`, `hsl(`, colour word or `font-family`; with
`font = "Fira Sans"` the only family is that override.

### Live runs (this machine)

Each run used a fresh `/tmp/gimbal-text-*` scratch folder for `XDG_CONFIG_HOME`,
`XDG_STATE_HOME` and `XDG_DATA_HOME`, `GIMBAL_LOG=1`, and a 4–6 s timeout.

- **Start:** the window opened, the theme provider reloaded
  `~/.config/gtk-4.0/noctalia.css` and watched it plus
  `noctalia-extensions.css`, and both default shortcut strings were installed.
  Log: `window: opened a window at scale 1.00`. **[observed]**
- **Scale from config:** `scale = 0.75`, `opacity = 0.7` and an `app.quit`
  override produced `config: scale 0.75, opacity 0.70 … 1 shortcut(s)` and
  `window: opened a window at scale 0.75`. **[observed]**
- **Invalid config:** `scale = 9`, `opacity = "x"` and an unknown shortcut
  produced three warnings and started at the defaults:
  `config: scale: 9 is outside 0.5–1, using 1`. **[observed]**
- **Blur:** the log says `ext_background_effect_manager_v1 is not advertised;
  keeping the window transparent`. A scratch Wayland client listing the
  registry confirmed Mango in this session advertises no such global (it does
  advertise `wp_alpha_modifier_v1`, `ext_image_copy_capture_manager_v1`, …).
  So this is the compositor/environment, not the copied module; Mango's own
  `blur=1` config is what blurs under the window. **[observed]**
- **Window buttons:** the layout is `appmenu:minimize,maximize,close`. After
  the first configure, Mango's capabilities
  (`EDGE_CONSTRAINTS | INHIBIT_SHORTCUTS`) left only ✕, the same as Gimbal
  Files. `NIRI_SOCKET` is unset in Kyle's Mango session, so Mango does not get
  niri's IPC and the Float button: the buttons follow the layout and Mango's
  capabilities. **[observed]**

## What needs Kyle's eyes

1. The header and pill match Gimbal Files at scale 1.00 and 0.50 (pill width,
   border weight, ✕ circle, header height).
2. The window buttons match the desktop's layout in Kyle's normal session:
   only ✕ today, the same as Gimbal Files.
3. Noctalia rewriting `noctalia.css` recolours the window live.
4. The 0.85 translucency and whatever blur Mango gives it look right.
5. ☰ → Scale Up / Scale Down / Reset Scale change the size (no shortcut until
   M1b takes Ctrl+= / Ctrl+− / Ctrl+0 for text zoom), and the change persists
   in `~/.config/gimbal-text/config.toml`.

## API citations

- **[read]** `gtk4-0.11.5:src/auto/settings.rs:166` (`gtk_decoration_layout`)
  and `:1000` (`connect_gtk_decoration_layout_notify`, one-argument closure).
- **[read]** `gdk4-0.11.5:src/auto/toplevel.rs:299`
  (`connect_capabilities_notify`).
- **[read]** GTK's own button logic: `gtk-4.22.4:gtk/gtkwindowcontrols.c:250`
  (`update_window_buttons`), which the copied `window_buttons` mirrors.
- **[read]** `gtk-4.22.4:gtk/gtkrendericon.c:97-134` for the `GtkSvg`
  symbolic-paintable path (from the copied `icons.rs`).
- **[read]** `sourceview5-0.11.3:Cargo.toml` — `[dependencies.gtk] version =
  "0.11"`, `package = "gtk4"`.

## Outside this part's files

- The two `cargo deny` duplicate-version warnings are the GTK stack's normal
  set (transitive `gdk4`/`gtk4` copies); `bans` is `ok`.
- `mango-prompts` may want the missing `ext-background-effect-v1` noted once
  M1b needs blur to be visible; Gimbal Files has the same fallback today.

## r1 — the review's three fixes (2026-11-30)

Built on M1a's uncommitted tree (repo still `e1ab595`). Three files changed:
`crates/gt-core/src/config.rs`, `crates/gt-ui/src/platform.rs`,
`docs/notes/M1a.md`.

- **R1: no default shortcuts for the UI scale.** `view.scale-up`,
  `view.scale-down` and `view.scale-reset` are gone from
  `DEFAULT_SHORTCUTS`; they stay commands and ☰ menu entries, and a user can
  still bind them in `[shortcuts]`. The old `<Control>plus`/`minus`/`0` belong
  to M1b's editor text zoom (Ctrl+= / Ctrl+− / Ctrl+0), and `<Control>plus`
  needs Shift on a US layout. New test
  `config::tests::no_default_shortcut_takes_the_text_zoom_keys` asserts no
  default shortcut uses `<Control>plus`, `<Control>equal`, `<Control>minus` or
  `<Control>0`, with a comment pointing at M1b. **[read]**
- **R2: never overwrite a config that can't be read or parsed.** `write_key`
  now starts from an empty document only when the file is missing; any other
  read error, or text that isn't valid TOML, returns the error without
  writing, and `set_scale` already logs it while keeping the scale for the
  session. Tests: new
  `config::tests::writing_leaves_invalid_toml_byte_identical_and_fails` (the
  file is unchanged byte for byte and `write_scale` returns `Err`);
  `config::tests::writing_creates_a_missing_folder_and_a_fresh_file` now also
  asserts the new file is exactly `scale = 0.6`; the existing
  `config::tests::writing_the_scale_keeps_the_rest_of_the_file` still covers
  comments and other keys. **[read]**
- **R3: the niri/Mango wording.** `platform.rs`'s module comment, the
  `WindowButton::Float` doc and the `window_buttons` doc say `niri` again
  (Gimbal Files' wording). The P2bb deferral note stays. Mango does not speak
  niri's IPC and does not set `NIRI_SOCKET`, so the "Window buttons" bullet
  above and Kyle's checks are corrected: in his Mango session the buttons
  follow the layout and Mango's capabilities (only ✕ today), like Gimbal
  Files. No code change. **[read]**

`scripts/check.sh`: **59 passed, 0 failed** (21 in `gt-core`, 38 in `gt-ui`);
fmt, clippy `-D warnings`, the release build and `cargo deny check` all pass,
and the script ends with `all checks passed`. **[observed]**