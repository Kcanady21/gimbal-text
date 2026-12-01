# M2e — Settings, the keybinding editor and the title-bar choice

Date: 2026-12-01. Base: `main` at `f4a55db` (M2d), as the brief says. **No git
command was run**, read-only or otherwise; the reviewer checks the starting
commit. Only `crates/gt-core/**`, `crates/gt-ui/**` and this note changed.

Unless a line says **[observed]** or **[inferred]**, a statement about the
code, a crate or a specification is **[read]** from this repository, the
pinned crate sources named in the citations, or the brief.

`scripts/check.sh` passed twice in a row, ending `all checks passed` both
times. **[observed]** `cargo test --workspace` is **403 passed**: 234
`gt-core`, 12 `gt-save-root`, 157 `gt-ui`. M2e adds 16 UI tests (12 in
`shortcuts.rs`, 2 in `title_bar.rs`, 1 in `settings.rs`, 1 in `look/css.rs`)
and 9 core tests (7 in `config.rs`, 2 in `command.rs`).

## What landed

### 1. The Settings dialog (`gt-ui/src/settings.rs`)

- **`app.settings`** opens it, with the default **Ctrl+,** (GNOME's). The ☰
  menu has **Settings…** at the bottom. The shortcut is free: the config's
  uniqueness test covers every default, `the_defaults_are_the_briefs_values`
  asserts it, and no other default owns `<Control>comma`.
- **An `adw::Dialog`** in the `gl-` look (`gl-settings-dialog`), with a
  `ViewSwitcher` tab row in its header and five pages: **Appearance**,
  **Editor**, **Files**, **Window**, **Keyboard Shortcuts**. The dialog's
  content size is `760 × 640` design pixels clamped to the window minus a
  `gap-m` on each side; each page is a `ScrolledWindow`, so a short window
  scrolls rather than clipping.
- **Appearance:** Interface Size, Interface Text and Editor Text (the M2t
  rows), Pane Gap, Opacity (the M2u slider with its 250 ms settle), Reading
  Colours segments, the syntax colour scheme dropdown, and the interface and
  editor fonts as `gtk::FontDialogButton`s with a **Desktop default** button.
  The scheme dropdown is insensitive while a reading scheme is on, with the
  tooltip **"Reading colours are on"** (M2u's rule).
- **Editor:** Word Wrap (Automatic / On / Off), Show Whitespace, Line Numbers,
  Vim Mode, Spell Checking, Spelling Language, Trim Trailing Spaces and Final
  Newline.
- **Files:** Show Ignored Files, Project Sidebar and Restore the Last Session
  at Start.
- **Window:** the title-bar choice, only where the compositor offers the
  protocol, with an **"Applies to new windows"** note.
- **Keyboard Shortcuts:** Gimbal Files' editor as a page, not a separate
  dialog (the brief allowed either). See section 2.
- **Every control dispatches a named command.** The dialog reads config to
  draw itself and calls `State`, which owns every write; `settings.rs` never
  touches `config.toml`.

### 2. The keybinding editor (`gt-ui/src/shortcuts.rs`)

- **Every bindable command** is listed by group with a readable name, its
  current shortcuts and a search box that matches names and keys. A command
  with a required argument is not bindable (`command::bindable_commands`), and
  the editor's own `shortcut.*` writes never appear.
- **Add, remove, replace and reset** per command, plus **Reset All** behind an
  `adw::AlertDialog`. Replace takes the key from its old owner (Gimbal Files'
  "Replace").
- **The capture rule is Gimbal Files' pure `capture`:** letters and numbers
  need Ctrl, Alt or Super; Escape and Backspace cancel; Tab, Return and named
  keys are refused without a command modifier; function, arrow, editing and
  media keys may stand alone. The tests are ported from P2as.
- **Conflicts are compared by keys, not spelling:** `shortcuts.rs`'s pure
  `normalize_accelerator` treats `<Ctrl><Shift>b` and `<Shift><Control>b` as
  one shortcut, so the conflict sentence can name the other command and offer
  **Replace**.
- **GNOME-style names are written:** `gtk::accelerator_name(key, modifiers)`
  produces `<Control><Shift>k`, and the config keeps that spelling.
- **Gimbal Files' desktop-shortcut hint** is in the page.
- **Changes are live:** `shortcut.set`, `shortcut.remove`, `shortcut.reset`
  and `shortcut.reset-all` update `State.config`, write `[shortcuts]` and call
  `State::apply_shortcuts`, which reinstalls every application accelerator.
  Gimbal Text has one application accelerator map rather than a per-window
  `ShortcutController`; the effect is the same (every window uses it at once).
- **Commands without defaults** (`split.add-column`, `session.manage`, the
  opacity and gap commands, the font defaults, and so on) appear with **Not
  set**.
- **A removed key really stays removed.** `command = []` in `[shortcuts]` now
  means "no shortcut" (the parser used to warn and drop it). An absent entry
  still means the defaults, which is how **Reset** works.

### 3. The title-bar choice (`gt-core` config, `gt-ui/src/title_bar.rs`)

- **`title_bar = "gimbal" | "desktop"`**, default `gimbal`, with
  `TitleBarMode`, `config::write_title_bar` and the `view.title-bar` command
  (choice argument `value`).
- **Detection is Gimbal Files':** `display.query_registry(
  "org_kde_kwin_server_decoration_manager")` on a `gdk4_wayland::WaylandDisplay`.
  Broadway, X11 and GNOME have no Wayland display there and answer `false`.
  **No `unsafe`.**
- **`desktop`** builds a plain `gtk::ApplicationWindow` with no titlebar of its
  own, so GTK takes the server-decorated path and Mango draws the bar. The
  header stays as the tab strip; `rebuild_window_buttons` adds no Minimize,
  Maximize or Close and the width budget counts zero. **`gimbal`** is today's
  `adw::ApplicationWindow`.
- **After realise,** `gtk_client_decorated` reads the `csd` / `solid-csd`
  class. A `desktop` window that still came out client-decorated logs one line
  and shows Gimbal Text's own buttons (`WindowDecoration::FallbackButtons`),
  so no window is ever left without a bar and without buttons.
- **The choice applies to new windows.** The Window page says so. Gimbal Files
  also offers **Reopen windows** (P2bb's `look.reopen-windows`); this part uses
  the brief's note option rather than adding a second restore path in M2e. See
  deviation 3.

### 4. The ☰ menu

Before → after:

| Section | Before | After |
| --- | --- | --- |
| Gimbal Text | New Tab, New Window | unchanged |
| File | Open…, Save, Save As…, Save All, Recent, Reload, Close Tab | unchanged |
| Project | Open Folder…, folder, Reveal, Close Folder, Recent Folders | unchanged |
| Session | name, Sessions…, Save Session As… | unchanged |
| View | Sidebar, **Show Ignored Files**, **Appearance** (3 size rows, Pane Gap, Opacity, Reading Colours) | Sidebar, **Word Wrap: Automatic/On/Off**, **Reading Colours: Theme/Light on Gray/Dark on White** (one cycling row), Go to Line… |
| Split / Search / Line Endings / Encoding | the 12 split rows, 4 search rows, 3 line endings, the encoding list | unchanged |
| Editor / Spelling / Syntax Colours | Line Numbers, Current Line, Bracket Matching, Auto Indent, Show Whitespace, Word Wrap, Vim Mode, the spell toggle and languages, the scheme list | moved to Settings (Go to Line stays in View) |
| Bottom | Quit | **Settings…**, Quit |

Moved: the Appearance group and Syntax Colours → Settings › Appearance; the
Editor group and Spelling → Settings › Editor; Show Ignored Files, the sidebar
setting and the new Restore Session → Settings › Files; the title bar → Settings
› Window; the shortcut list → Settings › Keyboard Shortcuts. Kept in ☰ are the
actions and the three working toggles Kyle asked for.

## New config keys and commands

Config: `title_bar` (`gimbal`/`desktop`, default `gimbal`), `restore_session`
(default `true`), `trim_trailing_spaces` (default `false`), `final_newline`
(`auto`/`on`/`off`, default `auto`), and `app.settings`'s Ctrl+, in
`DEFAULT_SHORTCUTS`. The `[shortcuts]` format now accepts an explicit empty
array.

Commands: `app.settings`, `shortcut.set` (accelerator, command),
`shortcut.remove` (accelerator), `shortcut.reset` (command),
`shortcut.reset-all`, `view.title-bar` (value), `view.restore-session`,
`view.trim-trailing-spaces`, `view.final-newline` (value), `view.set-word-wrap`
(value), `view.interface-font` (font), `view.interface-font-default`,
`view.editor-font` (font), `view.editor-font-default`, `spell.enabled`,
`spell.default-language` (language), `spell.default-language-reset`.

## Decisions and deviations

1. **Trim trailing spaces and the final newline needed two global keys.** The
   brief lists both as existing editor settings, but today they exist only as
   per-file `.editorconfig` entries (`gt-core/src/editorconfig.rs`); the global
   config had neither. Adding `trim_trailing_spaces` and `final_newline` as
   save-time defaults is the smallest way to give the two requested controls
   something to switch. A file's `.editorconfig` value still wins. No other
   editor setting was invented.
2. **Spell checking in Settings is the master switch.** The ☰ row was per file
   type (`[spelling_files]`). The Settings page uses the master `spelling` and
   the default `spelling_language` keys that already existed, with three new
   commands. The per-file entries are untouched.
3. **Title bar: note, not reopen.** A window's type cannot change after it is
   built. Gimbal Files rebuilds every window through its session machinery;
   M2e has no second restore path and the brief allows the note. On Kyle's
   Mango the choice will take effect in the next window.
4. **The keybinding editor is a page.** The brief allowed a page or a button.
   A page keeps the dialog to one window and reuses the same `gl-` dialog
   frame. The capture key controller is installed on the `adw::Dialog` in the
   Capture phase, so a captured Ctrl+Q never reaches the application
   accelerator.
5. **Reading Colours stays one cycling row in ☰**, as the brief asks; the
   three segments live in Settings › Appearance.
6. **One accelerator map, not per-window controllers.** `State::
   apply_shortcuts` calls `GtkApplication::set_accels_for_action` for every
   no-argument command. Every window follows the one map; a change is live in
   all of them.
7. **Fonts store the family only.** The font button uses `use-size(false)`;
   `font` / `editor_font` have always been family overrides, and **Desktop
   default** removes the key rather than writing an empty string.
8. **`shortcut.remove` writes `[]`.** Without an explicit empty array, an
   absent entry would restore the default on the next start. Reset still
   removes the entry. `write_shortcuts` updates entries in place, keeping the
   table's and each entry's comments, including the nested
   `[shortcuts.app] quit = …` form.

## Copied from Gimbal Files

Every ported section carries an origin line in its module header.

- `crates/gt-ui/src/shortcuts.rs` ← gimbal-files `7a56702`
  `crates/fm-ui/src/hotkeys.rs`: the pure `capture` rule and its refusal texts,
  `bare_allowed`, the capture key handler, the row with `ShortcutLabel` chips,
  Add / remove / Reset, the conflict sentence and Replace, the search matcher,
  `differs_from_defaults`, Reset All's confirmation, and the test cases.
  Reshaped from Gimbal Files' accelerator → hotkey map to Gimbal Text's
  command → accelerators map.
- `crates/gt-ui/src/title_bar.rs` ← gimbal-files `7a56702`
  `crates/fm-ui/src/frame.rs`: `TitleBarShell`, `WindowDecoration`,
  `title_bar_shell`, `window_decoration`, `decoration_for_shell`,
  `gtk_client_decorated` and `compositor_draws_title_bars`, with the same test
  combinations.
- `crates/gt-ui/src/window.rs`'s build follows Gimbal Files' two window paths
  and its content-setting split (`set_content` for libadwaita, `set_child` for
  GTK).
- `crates/gt-core/src/config.rs`'s `TitleBarMode` and `look.set-title-bar`
  parse/write shape follow P2bb, renamed to Gimbal Text's flat keys and
  `view.title-bar`.
- The rules read in `../gimbal-files-prompts/phase2/P2as-hotkey-editor.md`,
  `P2bb-desktop-title-bar.md` and `P2aw-settings-menu-fits.md`.

## ☰ and menu sizing

The whole menu keeps M2t's outer `ScrolledWindow` (window height minus
`gap-m`) and P2aw's cap. Its rows are shorter now because the tall Appearance,
Editor, Spelling and Syntax Colours groups are gone; the encoding list that
remains keeps its own `MENU_MAX_H` scroller.

## API citations

- **[read]** `gtk4-0.11.5:src/functions.rs:54` (`accelerator_name`) and `:86`
  (`accelerator_parse`); `gtk4-0.11.5:src/auto/functions.rs:35`
  (`accelerator_get_default_mod_mask`).
- **[read]** `gtk4-0.11.5:src/auto/font_dialog_button.rs:59,126,167,175` —
  `font_desc`, `set_font_desc`, `set_use_font`, `set_use_size`.
- **[read]** `gtk4-0.11.5:src/auto/drop_down.rs:66,140,240` —
  `from_strings`, `selected`, `set_selected`; the notify signal is
  `selected-notify`.
- **[read]** `gtk4-0.11.5:src/auto/toggle_button.rs:396` — `set_group`, the
  segmented rows' radio behaviour.
- **[read]** `gtk4-0.11.5:src/auto/widget.rs:862` — `has_css_class`, used to
  read GTK's `csd` decision.
- **[read]** `libadwaita-0.9.2:src/auto/view_stack.rs:72,263` — `add_titled`
  and `set_visible_child_name`; `view_switcher.rs:64,72` — `set_policy` and
  `set_stack`.
- **[read]** `libadwaita-0.9.2:src/auto/dialog.rs:471,501,509` — `present`,
  `set_content_height`, `set_content_width`.
- **[read]** `gdk4-wayland-0.11.5:src/auto/wayland_display.rs:32` —
  `query_registry`.
- **[read]** `gtk-4.22.4:gtk/gtkwindow.c:3147-3162,3213-3214` — the `csd` /
  `solid-csd` classes record GTK's decoration decision (cited by P2bb).
- **[read]** `toml_edit-0.25.17:src/table.rs:264,429` — `decor_mut` and
  `insert`, the comment-preserving `[shortcuts]` write; `get_key_value` /
  `insert_formatted` were read while choosing the in-place update.
- **[read]** gimbal-files `7a56702` `crates/fm-ui/src/hotkeys.rs:54-159`
  (`capture` and its refusals), `:286-401` (search, shortcuts and conflict
  display), `:1005-1106` (the row), and `crates/fm-ui/src/frame.rs:35-109`
  (the title-bar shells).

## Verification

- **[observed]** `scripts/check.sh` twice in a row: fmt, Clippy with
  `-D warnings`, tests, release build and `cargo deny`, both ending
  `all checks passed`.
- **[observed]** `cargo test --workspace`: 234 `gt-core`, 12 `gt-save-root`,
  157 `gt-ui`, 0 failed.
- **[observed]** New tests: the `[shortcuts]` empty-array meaning and its
  write; the new keys' defaults, parsing and write-back with comments; an
  unknown `title_bar`; `capture`'s four refusals/cancels and allowed bare
  keys; search; NAMES exactly matching the bindable list; reset detection;
  conflicts including a different modifier spelling; a command's group; every
  bindable command
  taking no required argument and having an installed action; the four
  title-bar combinations; and the settings/shortcut CSS tokens.
- **[observed]** The release binary contains neither
  `GIMBAL_TEXT_TEST_SETTINGS` nor `settings-test` (`grep -ac` gives 0 in
  `target/release/gimbal-text` and 1 in the debug binary), so the live-run
  hooks are debug-only.

### The Broadway live run

**[observed]** Scratch tree `/tmp/gimbal-text-m2e-live/{config,state,data,
cache,project}`, two text files, `gtk4-broadwayd --port 8090 --address
127.0.0.1 :10` on `XDG_RUNTIME_DIR=/run/user/1000`, and a debug build with
`GDK_BACKEND=broadway`, `BROADWAY_DISPLAY=:10`, `GIMBAL_LOG=1` and the four
scratch `XDG_*` roots. Each app and Broadway run was stopped by PID with
SIGTERM. No input was injected; the commands were driven through
`gapplication action`, and the shortcut/title-bar writes through the debug-only
`settings-test` action.

```text
command: Hotkey ran app.settings (Open Settings.)
settings: opened (the desktop cannot offer a title bar)
command: Hotkey ran view.scale-up (Increase the interface scale by one step.)
look: scale 1.05, ui text 1.00 → item 23 px, row 34 px
command: Hotkey ran view.scale-up (Increase the interface scale by one step.)
look: scale 1.10, ui text 1.00 → item 24 px, row 35 px
command: Hotkey ran view.reading-colors-next (Cycle the editor's reading colours.)
scheme: reading colours Gimbal Gray ("gray"): applied "gimbal-gray"
scheme: view 1 uses Some("gimbal-gray") (Gimbal Gray, gl-reading-gray)
scheme: view 2 uses Some("gimbal-gray") (Gimbal Gray, gl-reading-gray)
settings: debug action page:shortcuts
settings: opened (the desktop cannot offer a title bar)
settings: debug action shortcut:view.sidebar=<Control><Shift>k
settings: debug action title-bar:desktop
title-bar: desktop applies to new windows
settings: debug action restore:off
session: restoring the last session at start is off
```

The `config.toml` afterwards kept its comment and the changes:

```toml
# M2e live run: comments must survive.
scale = 1.1
reading_colors = "gray"
title_bar = "desktop"
restore_session = false

[shortcuts]
"view.sidebar" = ["F9", "<Control><Shift>k"]
```

A second short run proved removal and taking a key from another command:

```toml
[shortcuts]
"view.sidebar" = ["F9"]
"app.quit" = []
```

then, after `shortcut:view.sidebar=<Control>q`:

```toml
[shortcuts]
"view.sidebar" = ["F9", "<Control>q"]
"app.quit" = []
```

The `[]` entry means "no shortcut", so Ctrl+Q is not silently quit after the
next start. A start with `restore_session = false` logged `window: opened a
window` and no `session: restored`, and still wrote `session: saved Default
(1 windows, 1 views)`.

**Under Broadway the title-bar choice is hidden**, as the brief requires:
`settings: opened (the desktop cannot offer a title bar)` is logged and the
Window page shows the explanation instead of the segments. `title-bar:desktop`
still round-trips through the command and the file, so the choice is visible
and effective on Mango.

## Needs a hand test

- Open Settings with **Ctrl+,** and with ☰ → **Settings…**; step through all
  five pages; check the page row, the header's ✕ and Escape.
- The dialog at 0.50/0.75, 0.50/2.00, 2.00/0.75 and 2.00/2.00: rows, switches,
  segments, dropdowns and font buttons grow with the text; the dialog stays
  inside the window and its pages scroll.
- Appearance: step the three sizes, Pane Gap and the Opacity slider (one write
  after the drag settles); switch Reading Colours and check the scheme
  dropdown greys out with "Reading colours are on"; pick a scheme; choose an
  interface and an editor font, then **Desktop default** on each.
- Editor: wrap Automatic/On/Off (☰ still cycles and shows the state), show
  whitespace, line numbers, spell checking and language, Vim mode, trim on
  save, and the final newline's Follow File / On / Off. A file with an
  `.editorconfig` entry must still win over the global default.
- Files: Show Ignored Files, Sidebar, Restore the Last Session at Start. With
  restore off: start with a saved session and confirm one empty window, then
  quit and confirm the session file still updated.
- Keyboard Shortcuts: search by name and by "ctrl"; Add a key, press a
  conflicting key and see the other command's name plus Replace/Cancel; remove
  a chip; Reset one row; **Reset All** asks first. Restart and confirm the keys
  and the comments in `[shortcuts]` survived. Check a captured Ctrl+Q does not
  quit the app.
- ☰: only actions and Sidebar / Word Wrap / Reading Colours / Go to Line plus
  Settings… and Quit remain; the Reading Colours row cycles; Settings… shows
  **Ctrl+,**.
- On Mango: Settings › Window shows **Gimbal's / Desktop's**; choose
  Desktop's, open a new window and confirm Mango's bar sits above the header
  with no Minimize/Maximize/Close of Gimbal Text's; drag and resize; open the
  Settings and shortcut-conflict dialogs and a delete confirmation; choose
  Gimbal's and open a new window for today's look. On GNOME/X11 the choice is
  absent.
- On a compositor that advertises the protocol but defaults to client
  decoration, the **fallback** line is logged and the new window keeps Gimbal
  Text's buttons.

## r1 — the switcher, one close, modifier order and capture focus

Date: 2026-12-01, after the review. **No git command was run.** Only
`crates/gt-ui/src/settings.rs`, `crates/gt-ui/src/shortcuts.rs`,
`crates/gt-ui/src/look/css.rs` and this note changed. This section supersedes
the `ViewSwitcher` sentence in section 1.

### 1. The header switcher

- **`adw::ViewSwitcher` is gone.** The header's title widget is Gimbal Text's
  own `gl-segments` / `gl-segment` toggle row, the same widgets as the
  sidebar's **Files | Search** (section 5 of `sidebar.rs`). Its labels are
  **Appearance**, **Editor**, **Files**, **Window** and **Shortcuts**; there
  are no icons, so libadwaita's stand-in icon can never appear. `PAGES` is the
  one list of names, and the test `the_switcher_labels_are_the_briefs` keeps
  the labels exactly as the brief writes them.
- **Labels are never cut off: the row scrolls sideways.** I chose scrolling
  over a vertical list down the left side. The row keeps its full natural
  width inside a horizontal `ScrolledWindow` (`gl-settings-switcher-scroll`,
  overlay scrollbar, `propagate-natural-width` on), so a narrow dialog scrolls
  the row instead of ellipsising a label.
- **The pages scroll sideways too.** Every page's scroller and the shortcut
  list now use `Automatic` horizontally (they were `Never`), so a page's
  minimum width can no longer force the whole dialog past the window's edge
  at 200 % scale or text. The dialog therefore stays at its design width (or
  the window clamp), which is what makes the switcher's scroll case real.
- The switcher logs its minimum and the dialog's allocated width once the
  dialog is laid out, in M2t's shape, plus the decision line:

```text
settings: switcher min 350 (dialog 760)
settings: switcher fits (min 350 <= header 350)
```

### 2. One close control

The `Close` button is removed; the header bar's own ✕ is the one close
control. Escape is libadwaita's floating-sheet shortcut and still closes the
dialog. While a row is capturing, the dialog's Capture-phase key controller
stops Escape first, so Escape cancels the capture; a second Escape, with no
capture running, closes the dialog.

### 3. GNOME modifier order

- **`ordered_accelerator`** respells an accelerator as **Ctrl, Alt, Shift,
  Super, key**. It runs before the accelerator reaches `shortcut.set`, so the
  config writes `<Control><Shift>r` rather than GDK/Broadway's
  `<Shift><Control>r`. It also orders the chips, the conflict sentence and the
  Replace path, so what is shown is what is stored.
- **Old spellings still parse.** `normalize_accelerator` already compares by
  keys, so an entry written as `<Shift><Control>r` is the same shortcut and is
  rewritten only when that row is captured again.
- `a_written_accelerator_uses_gnome_modifier_order` tests the writer, including
  `<Primary>`, duplicates and a free function key.

### 4. Capture focus and logging

- A capture now records where focus belongs after the rebuild: the prompt's
  **Cancel** button (inside the dialog, so the dialog's key controller always
  sees the next key), then the row's **Add** button when the capture finishes
  or is cancelled. This is `FocusPlace::{Prompt, Row}`; every **Add** press
  sets it, including a second Add after a successful capture.
- The live log now says:

```text
shortcuts: capturing for file.reload
shortcuts: captured <Control><Shift>r
```

- **The debug-only `GIMBAL_TEXT_TEST_CAPTURES` hook** drives the same
  `begin_capture` / `key_pressed` handlers with `command=accelerator` pairs,
  one every 400 ms. CLAUDE.md forbids injecting real keys, so the Broadway run
  uses this to exercise two captures in a row. It is `cfg(debug_assertions)`
  and absent from the release binary.

### Measurement at M2t's four corners

Broadway scratch runs (`/tmp/gimbal-text-m2e-r1-corners2`, one fresh `XDG_CONFIG_HOME`
per corner, `GIMBAL_LOG=1`, 2 s, stopped by PID). The dialog width is the
allocated content width; the header width is the switcher's allocation.
**[observed]**

```text
# 0.50 / 0.75
settings: switcher min 141 (dialog 380)
settings: switcher fits (min 141 <= header 141)

# 0.50 / 2.00
settings: switcher min 310 (dialog 380)
settings: switcher fits (min 310 <= header 310)

# 2.00 / 0.75 — the Broadway window clamped the dialog to 1293
settings: switcher min 564 (dialog 1293)
settings: switcher fits (min 564 <= header 564)

# 2.00 / 2.00 — the Broadway surface was wide enough for the 1520 design width
settings: switcher min 1223 (dialog 1520)
settings: switcher fits (min 1223 <= header 1223)
```

At all four corners every label is whole and the switcher fits exactly; the
scroll branch is the fallback for a window narrower than these dialogs (for
example a 1,024 px window at 2.00 / 2.00, where the dialog is clamped to the
window and 1,223 px of labels cannot fit). The minimum grows with text and
scale: 141 → 310 → 564 → 1,223 px.

### The r1 Broadway run

Scratch tree `/tmp/gimbal-text-m2e-r1-live2`, `gtk4-broadwayd` on `:17`, a debug
build with `GDK_BACKEND=broadway`, `BROADWAY_DISPLAY=:17`, `GIMBAL_LOG=1`, the
four scratch `XDG_*` roots, and a `config.toml` starting with a comment.
**[observed]**

```text
settings: debug action page:shortcuts
settings: opened (the desktop cannot offer a title bar)
shortcuts: capturing for file.reload
shortcuts: captured <Control><Shift>r
shortcut: editor ran shortcut.set
settings: switcher min 350 (dialog 760)
settings: switcher fits (min 350 <= header 350)
shortcuts: capturing for file.reload
shortcuts: captured F9
```

The second capture (F9) conflicts with `view.sidebar`, so the row shows the
conflict sentence instead of writing it. The `config.toml` afterwards:

```toml
# M2e r1 live run: comments must survive.
restore_session = false

[shortcuts]
"file.reload" = ["<Control><Shift>r"]
```

The key is written Ctrl first, the comment survived, and F9 did not move to
`file.reload`. **[observed]**

### Verification

- **[observed]** `scripts/check.sh` passed twice in a row, ending
  `all checks passed` both times.
- **[observed]** `cargo test --workspace` is **405 passed**: 234 `gt-core`,
  12 `gt-save-root`, 159 `gt-ui`. The two new UI tests are the switcher labels
  and the accelerator writer's order.
- **[observed]** The release binary contains neither
  `GIMBAL_TEXT_TEST_CAPTURES` nor `GIMBAL_TEXT_TEST_SETTINGS` (`grep -ac`
  gives 0 in `target/release/gimbal-text` and 1 in the debug binary), so both
  live-run hooks are debug-only.

### r1 API citations

- **[read]** `libadwaita-1.9.1:src/adw-floating-sheet.c:389` — the floating
  sheet's Escape shortcut, so an in-window `adw::Dialog` closes on Escape
  without a Close button of its own.
- **[read]** `gtk-4.22.4:gtk/gtkscrolledwindow.c:1827-1905` — `measure`
  propagates the child's natural width but keeps the scrolling minimum at the
  scrollbar, which is why `Automatic` lets the switcher row and the pages
  shrink and scroll instead of widening the dialog.
- **[read]** `gtk4-0.11.5:src/auto/widget.rs:850` — `width`, the allocated size
  used in the switcher log.

### r1 hand-test additions

- Open Settings at 1.00 / 1.00 in a 1,024 px window: all five labels read in
  full, no icons, and exactly one close control (the header's ✕).
- Press Escape with no capture: the dialog closes. Press Add, then Escape: the
  capture is cancelled and the dialog stays open.
- Add **Ctrl+Shift+R** to Reload from disk, then Add again and press **F9**
  (a conflict with Sidebar): the second prompt takes the key, shows the
  conflict sentence, and focus returns to the row's Add after each capture.
- The chip reads **Ctrl Shift R**, and `config.toml` says
  `"<Control><Shift>r"`. Restart with a hand-written
  `"<Shift><Control>r"`: it still shows and works as the same shortcut.
- At 0.50 / 2.00 and 2.00 / 2.00 on a small window, scroll the switcher
  sideways and check every label can be reached whole.

## Outside this part's files

- `TESTING-BACKLOG.md` was not edited because the brief's Output list names only
  `crates/gt-core/**`, `crates/gt-ui/**` and this note; the hand-test list
  above is the material for it.
- The title bar needs Mango for its real check; the code path is tested and
  logged, but the bar itself is Kyle's session.

## r2 — a bound key is captured, and the chips read Ctrl first

Date: 2026-12-01, after the r1 review. Started from the working tree as it
was; nothing was reverted, staged or committed. Only
`crates/gt-ui/src/app.rs`, `crates/gt-ui/src/shortcuts.rs`,
`crates/gt-ui/src/settings.rs` and this note changed. This section supersedes
r1's sentence that `ordered_accelerator` also orders the chips.

### 1. A capture suspends the application accelerators

- **The bug:** Gimbal Text installs every command's keys with
  `set_accels_for_action` (section 2 and decision 6). GTK runs those
  application accelerators before the Settings dialog's Capture-phase key
  controller, so a key that is already bound ran its command instead of
  reaching the row. F9 toggled the sidebar and was never captured; only a
  free key such as Ctrl+Shift+R worked.
- **`State::suspend_shortcuts`** clears every no-argument command's action
  with `set_accels_for_action(action, &[])`. `State::restore_shortcuts` calls
  `apply_shortcuts`, so the configured map comes back exactly as it was.
  Both are idempotent through `State.accelerators_suspended`, and
  `apply_shortcuts` itself does nothing while a capture is running, so a
  write from another path cannot reinstall a key mid-capture.
- **Every capture end restores:** a key captured (`finish_capture`), Escape or
  Backspace (`cancel_capture`), the row's **Cancel** button
  (`cancel_capture`), the dialog's `closed` signal
  (`Editor::abandon_capture`), and an `Editor` dropped without either (the
  `Drop` guard). A capture that is left hanging therefore cannot leave the
  application without accelerators.
- The live log gains:

```text
shortcuts: accelerators suspended
shortcuts: capturing for file.dismiss-notice
shortcuts: captured F9
shortcuts: accelerators restored
```

- With the accelerators gone, F9 reaches the capture rule, is normalized to
  `F9`, and the conflict path finds `view.sidebar` in the config. The row
  shows **"F9 is used by Toggle the sidebar"** with **Replace**, and neither
  `view.sidebar` nor `sidebar_visible` changes before Replace is pressed.

### 2. The chips are drawn in GNOME order

- **The cause:** the row already passed `ordered_accelerator` to
  `adw::ShortcutLabel`, but libadwaita does not honour the string's modifier
  order. Its `get_labels` checks Shift first, then Ctrl, Alt, Super, Hyper and
  Meta (`libadwaita-1.9.1:src/adw-shortcut-label.c:189-199`), so a
  `<Control><Shift>r` accelerator still read **Shift Ctrl R**.
- **`chip_parts`** splits the ordered accelerator into its modifier labels
  (**Ctrl**, **Alt**, **Shift**, **Super**, **Hyper**, **Meta**) and its key
  label, which comes from `gtk::accelerator_get_label` with no modifiers
  (**R**, **F9**, **,**). The row draws one label per part, in that order,
  inside the existing `gl-shortcut-chip`; libadwaita's `keycap` style is scoped
  under its own `shortcut-label` node, so the chip's existing pill carries the
  look.
- The conflict sentence already used `key_label` and is unchanged.

### Tests

- `capturing_a_bound_key_suspends_the_application_accelerators` builds a
  realised `adw::Dialog` over `shortcuts::page`, begins a capture for
  `file.dismiss-notice`, and emits the sidebar's configured key through the
  dialog's key controller. It asserts:
  - every application accelerator is empty while capturing;
  - the key was captured and the notice names `view.sidebar`;
  - `sidebar_visible` is unchanged (the command did not run);
  - the accelerators are back, equal to the set before the capture.
- `a_chip_lists_ctrl_before_shift` asserts
  `chip_parts("<Shift><Control>r") == ["Ctrl", "Shift", "R"]`, plus Super/
  Alt ordering and a bare F9.

### Verification

- **[observed]** `scripts/check.sh` passed twice in a row, ending
  `all checks passed` both times.
- **[observed]** `cargo test --workspace` is **407 passed**: 234 `gt-core`,
  12 `gt-save-root`, 161 `gt-ui` (two more UI tests than r1).
- The capture test's log is:

```text
shortcuts: accelerators suspended
shortcuts: capturing for file.dismiss-notice
shortcuts: captured F9
shortcuts: accelerators restored
```

### The r2 Broadway run

Scratch tree `/tmp/gimbal-text-m2e-r2-live`, `gtk4-broadwayd` (its socket was
`broadway32.socket`), a debug build with `GDK_BACKEND=broadway`,
`GIMBAL_LOG=1`, fresh scratch `XDG_*` roots, and a `config.toml` starting with
a comment. The dialog was opened through the existing `settings-test` action,
and the debug capture hook drove two captures. **[observed]**

```text
settings: debug action page:shortcuts
settings: opened (the desktop cannot offer a title bar)
shortcuts: accelerators suspended
shortcuts: capturing for file.reload
shortcuts: captured <Control><Shift>r
shortcuts: accelerators restored
shortcuts: accelerators suspended
shortcuts: capturing for file.dismiss-notice
shortcuts: captured F9
shortcuts: accelerators restored
settings: switcher min 350 (dialog 760)
settings: switcher fits (min 350 <= header 350)
```

The second capture reached the conflict path and wrote nothing for
`file.dismiss-notice`; the realised-dialog test asserts the row names Toggle
the sidebar. The config afterwards:

```toml
# M2e r2 live run: comments must survive.
restore_session = false

[shortcuts]
"file.reload" = ["<Control><Shift>r"]
```

There is no `sidebar_visible` line: `view.sidebar` did not run. The debug hook
calls the same `begin_capture` / `key_pressed` handlers but not a physical key,
so the real F9 press remains the review's hand test; the realised-dialog test
above covers the suspend-and-restore side.

### r2 API citations

- **[read]** `libadwaita-1.9.1:src/adw-shortcut-label.c:189-199` — `get_labels`
  appends Shift, Ctrl, Alt, Super, Hyper and Meta in that fixed order, which
  is why `ShortcutLabel` could not be made to show Ctrl first.
- **[read]** `gtk-4.22.4:gtk/gtkaccelgroup.c:818-826` — `gtk_accelerator_get_label`,
  which `chip_parts` calls for the key-only label; its `print_label`
  (`:831-980`) uppercases the printable key.
- **[read]** `gtk4-0.11.5:src/auto/application.rs:127,237` —
  `accels_for_action` and `set_accels_for_action`, the two calls the suspend
  and restore use.

### r2 hand-test additions

- Open Settings › Shortcuts, press Add on **Dismiss the file notice**, then
  press **F9**. The row shows the conflict with **Toggle the sidebar** and
  offers **Replace**; `sidebar_visible` is unchanged and the sidebar does not
  toggle.
- Press **Replace**: F9 moves to Dismiss the file notice; the restore was
  already logged when the capture ended, and F9 now dismisses the notice
  instead of the sidebar.
- Add **Ctrl+Shift+R** to Reload from disk: the chip reads **Ctrl Shift R**,
  and a hand-written `<Shift><Control>r` also reads **Ctrl Shift R**.
- Begin a capture, then close the dialog with Escape twice or the header ✕:
  `shortcuts: accelerators restored` is logged and the window's shortcuts
  still work.
