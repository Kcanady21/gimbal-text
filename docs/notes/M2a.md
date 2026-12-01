# M2a — the project folder and sidebar

Date: 2026-11-30. Base: `main` at `2c34bd6` (M1f), as the brief states. **No
git command was run.**

Unless a line is marked **[observed]** or **[inferred]**, a statement about the
code, a crate or a specification is **[read]** from this repository, the pinned
crate sources named in the citations, or the Gimbal Files tree at `7a56702`.

`scripts/check.sh` prints `all checks passed` (fmt, clippy `-D warnings`, tests,
release build, `cargo deny`). `cargo test --workspace` is **206 passed**: 105
`gt-core`, 12 `gt-save-root`, 89 `gt-ui`, 0 ignored. (M2a was 199; r1 adds
`moved_path` and six merge tests.)

## What landed

### 1. A window's project folder (`gt-core`)

- **`crates/gt-core/src/project.rs`**:
  - `Project::open` requires an existing directory, canonicalises it and keeps
    the absolute root. `Project::name`, `contains` and `relative` are pure
    path questions.
  - `ProjectSlot` owns the open / replace / close transition and returns
    `Opened::First`, `Opened::Same` or `Opened::Replaced(old)`.
  - `compare_names` and `compare_entries` give natural, case-insensitive
    ordering with folders first (`file2` before `file10`).
- **`crates/gt-core/src/cli.rs`**:
  - `CommandLine::folder: Option<PathBuf>` is the first directory argument.
  - `parse_with_dirs` takes the existing `exists` test plus an `is_dir` test;
    `parse` uses the real filesystem. `parse_with` keeps the old file-only
    behaviour for the existing tests.
  - `gimbal-text <folder> [file…]` opens the folder and then the files.
    `--new-window` puts both in a new window. If more than one directory is
    given, the first becomes the project and the rest are ignored.
- **`crates/gt-ui/src/window.rs`**:
  - `EditorWindow::project: RefCell<ProjectSlot>`.
  - `open_project` runs the M1e save check (**Save All / Discard All /
    Cancel**) when a *different* project replaces the current one. Save All now
    uses the shared `save_tabs_then` chain, which also the close dialog uses.
  - `install_project`, `close_project`, `project_root`.
  - Opening a file inside the project still goes through `open_path`, so it is
    a normal tab.
- **Recent folders:** `EditorWindow::recent_folders` filters the same
  `gtk::RecentManager` the recent files use and returns the ten newest
  directories. Opening a project adds its root to the manager and the
  **Recent Folders** menu lists it. `recent_files` now skips directories so
  "Open Recent" cannot try to load one as a text file.
- **Commands** (`crates/gt-core/src/command.rs`):
  - the brief's `project.open (path)`, `project.open-dialog`, `project.close`,
    `project.reveal-active-file`, `view.sidebar`, `view.focus-sidebar`;
  - `view.show-ignored` for the ☰ toggle;
  - `tree.open (path)`, `tree.open-new-window`, `tree.copy-path`,
    `tree.show-in-files`, `tree.new-file`, `tree.new-folder`, `tree.rename`,
    `tree.trash`, so every right-click entry and keyboard action has a named
    command (see “Decisions”).
- **Shortcuts:** F9 = `view.sidebar`, Ctrl+Shift+E = `view.focus-sidebar`.
  Neither existed in `DEFAULT_SHORTCUTS`; the existing uniqueness test now
  covers the new entries too.
- **Config:** `sidebar_visible = true`, `sidebar_width` (348 default, 300–1200
  design px), `show_ignored = false`. `write_sidebar_width` saves a drag; the
  animation never writes it.

### 2. The sidebar (`gt-ui`)

- **`crates/gt-ui/src/sidebar_layout.rs`**: the pure arithmetic, adapted from
  Gimbal Files' `crates/fm-ui/src/layout.rs`: `inset`, `strip_width`,
  `left_position`, `left_from_position`, `panel_button_inset`, `button_inset`,
  `motion_width`, `collapse_progress`, `outline_opacity`, plus
  `expanded_width`/`design_width` for the saved width. Unit tests cover the
  strip, linear motion, the last-35 % outline fade, and the minimum width.
- **`crates/gt-ui/src/sidebar.rs`**:
  - A left `gl-panel` inside a `gtk::Overlay` and a horizontally clipping
    `gtk::ScrolledWindow`, with a separate `gl-panel-outline` and the
    `sidebar-show-symbolic` toggle button. The panel sits `gap-s` in from the
    window's left and bottom edges, under the header.
  - The toggle is at the panel's **top-right** edge, as the brief asks. During
    collapse it remains there and glides to the strip's centre.
  - Title row: the project folder's name in `gl-title` (`text-title`, scaled),
    ellipsized, with the full path as a tooltip. With no project the title is
    empty and the page says “No folder open” with an **Open Folder…** button.
  - The tree is a `gtk::ListView` over `gtk::TreeListModel`, fed by a root
    `gio::ListStore` of `glib::BoxedAnyObject` entries. A folder's children are
    created on first expansion by `read_entries`, which uses
    `enumerate_children_future` / `next_files_future` on the main context (GIO
    does the blocking I/O off the main thread).
  - Rows use `DIR_ROW_H`, `TEXT_ITEM`, `ICON_PIN`; folders sort first, then
    files, natural and case-insensitive; icons are `folder-symbolic` for
    directories and `gio::content_type_get_symbolic_icon` for files.
  - Each expanded folder gets a `gio::FileMonitor` (`WATCH_MOVES`); collapsing
    drops it, and the root monitor is dropped while the whole panel is
    collapsed. Created, deleted, moved and renamed entries update that folder's
    store one entry at a time, so its expanded children stay expanded. A
    changed or created `.gitignore` invalidates the matcher and reloads every
    loaded folder.
  - Single click selects; double-click and Enter dispatch `tree.open` (folders
    toggle, files dispatch `file.open-path`). The active tab's path is selected
    when it is visible. `project.reveal-active-file` expands the ancestors
    (retrying as their async loads arrive) and scrolls the file into view.
  - Right-click menu: Open, Open in New Window, Copy Path, Show in Files, New
    File…, New Folder…, Rename…, Move to Trash. Each entry dispatches one of
    the `tree.*` commands.
  - File operations use GIO: `create` (a new empty file, refusing an
    existing name),
    `make_directory`, `set_display_name`, `trash`. Renaming an open file
    follows it to the new path and restarts its monitor; trashing a file (or
    anything under a trashed folder) puts the open tab on M1c's “deleted on
    disk” banner. Nothing uses a permanent delete.
  - Keyboard: Up/Down keep the list's own movement; Right/Left expand/collapse
    (Left also goes to the parent); Enter opens; F2 renames; Delete trashes
    (the folder confirmation is the same as the menu's); Escape returns focus
    to the editor.
- **`crates/gt-ui/src/window.rs`**: the body is now a `gtk::Paned` with the
  sidebar as the start child. The collapse/expand animation is an
  `adw::TimedAnimation` over `ms(200)`, exactly like Gimbal Files:
  - the paned edge moves each frame, the panel contents keep their layout and
    are clipped, the outline fades over the last 35 %, and the button glides;
  - the strip ends with no outline and the same button;
  - a second toggle makes a new generation and starts from the current edge, so
    a mid-animation click reverses;
  - a scale change mid-animation restarts the motion at the new scale;
  - the saved width is written only from a real drag (`applying_layout`, the
    animation guard and a pointer-down flag exclude programmatic positions and
    window resizes; the release records the final position).
  - Dragging below `sidebar-min` is pushed back to the minimum.
- **Look**: `crates/gt-ui/src/look/tokens.rs` restores `DIR_ROW_H` = 32,
  `SIDEBAR_W` = 348, `SIDEBAR_MIN` = 300, `TEXT_ITEM` = 22, `ICON_PIN` = 24.
  `look/css.rs` adds `.gl-panel`, `.gl-panel-outline`, `.gl-panel.gl-anim`,
  `.gl-icon-slot`, `.gl-tree*`, `.gl-tree-expander` and `.gl-sidebar-open`.
  No literal size, colour or duration is used; dimmed ignored entries use
  `alpha(@window_fg_color, 0.55)`.

### 3. `.gitignore` (`gt-core`)

- **`crates/gt-core/src/ignored.rs`** wraps the `ignore` crate:
  - `Ignorer::for_project(root)` reads the global excludes file named by git's
    `core.excludesFile` / XDG config, then `<root>/.git/info/exclude`, then a
    cached matcher per directory's `.gitignore`.
  - `is_ignored(path, is_dir)` applies git's precedence (global, then
    `info/exclude`, then root→deep `.gitignore`, nearest match wins) and always
    ignores `.git`. Dotfiles such as `.editorconfig` are *not* ignored.
  - `invalidate(dir)` drops one cached matcher when its `.gitignore` changes.
  - The UI never names the `ignore` crate.
- **`show_ignored`** is passed into the tree. When false, ignored entries are
  absent. When true, they are shown dimmed; `.git` is included too, because the
  brief says “shows everything”.
- Unit tests use scratch layouts with a nested `.gitignore`, `!keep.log`,
  `build/`, `.git/info/exclude`, a global file, and an invalidation test.

### 4. Carried-over items

- **Line 1 under the header:** `Tab::put_cursor` still scrolls immediately, then
  `scroll_to_cursor_when_mapped` scrolls again on an idle callback once the view
  is mapped (retrying every 10 ms for up to 2 s while the window settles). This
  targets the first command-line scroll that ran before the header/view height
  was final.
- **`text/html`:** `nix/gimbal-text.nix` computes `defaultMimeTypes` by removing
  `text/html` from the desktop file's `MimeType=` list and only feeds that list
  to `xdg.mime.defaultApplications`. The desktop file still advertises
  `text/html`, so Open With is unchanged.

## Decisions and deviations worth review

1. **The collapse button is top-right in the panel, not left.** Gimbal Files'
   own left sidebar puts its button first in the title row; the M2a brief
   explicitly says “a button at the panel's top-right edge”. I followed the
   brief. The arithmetic is the same mirror image: `button_inset` is used as an
   end margin.
2. **The tree has named commands beyond the brief's list.** The brief says the
   right-click entries are commands. The registry had no commands for Copy
   Path, Show in Files, New File/Folder, Rename or Trash, so I added the
   `tree.*` set and `view.show-ignored`. Menus, the sidebar's Open Folder
   button and the collapse button all dispatch commands; the only direct widget
   state changes are the expander arrow and the paned drag, which are navigation
   controls rather than actions.
3. **The saved width is design pixels, 348 default, 300–1200.** 348 is Gimbal
   Files' `SIDEBAR_W`; 300 is its `SIDEBAR_MIN`. Clamping in the parser and in
   `write_sidebar_width` means a hand-edited value cannot make the panel
   unusable. The animation writes nothing.
4. **Opening a project does not force the sidebar open.** `sidebar_visible` is
   respected, so a user who collapsed the sidebar and launches
   `gimbal-text <folder>` keeps it collapsed until F9. Opening from the dialog
   similarly leaves the current state alone. I chose this over auto-expanding so
   the config actually persists.
5. **Every reload is a merge, so expanded folders stay expanded.** Created,
   deleted, moved and renamed entries are still applied one at a time, and
   `load_into` now compares a folder's new listing with its current rows
   (`merge_steps`) and only removes, inserts or rebinds what changed. A
   `.gitignore` change, Show Ignored Files, a rename and a trash therefore keep
   every expanded folder that still exists. The M2a splice that rebuilt the
   folder (and collapsed it) was replaced in r1.
6. **Symlinks are followed in the tree** (`FileQueryInfoFlags::NONE`). A
   symlinked directory therefore appears as a folder. The tree is lazy, so a
   symlink loop only expands as far as the user asks.
7. **`.git` is shown only with `show_ignored`.** `.gitignore` always hides it
   (and anything below it); `show_ignored` follows the brief's “shows
   everything”, dimmed.
8. **One monitor per expanded folder, not per file.** The root monitor is also
   dropped while the whole sidebar is collapsed and reinstalled (with a
   refresh) on expand. This keeps the inotify budget bounded.
9. **`ignore` is pinned at `=0.4.33`, licensed MIT/Unlicense.** Writing a
   partial gitignore matcher would get nested files, negations and directory
   patterns wrong; this is ripgrep's field-tested engine. Its transitive crates
   (`globset`, `walkdir`, `same-file`, `crossbeam-*`, `regex-automata`,
   `bstr`, `aho-corasick`, `memchr`) pass `cargo deny`.
10. **Recent folders come from the existing `GtkRecentManager`.** Opening a
    project adds the directory URI; the menu filters for entries that are still
    directories and takes ten. No second recent list was invented.
11. **`Show in Files` calls `org.freedesktop.FileManager1.ShowItems`** on the
    session bus, with the file's URI. A missing bus/service is a toast, never a
    crash.
12. **The line-1 fix is a second scroll after mapping.** The original
    `scroll_to_iter` is kept so the cursor is visible immediately; the idle
    scroll corrects the top position once the header and view have their final
    size. It is a timing fix, not a layout constant.
13. **The NixOS module removes only `text/html` from the defaults.** The
    desktop file's `MimeType=` line remains the single list, so Open With still
    sees HTML; `defaultMimeTypes` is the filtered view used for
    `xdg.mime.defaultApplications`.

## r1 — reloads, folder renames and watches (2026-12-01)

`M2a-review.md` asked for eight fixes. Each one is below with its file and
function.

1. **A folder reload is a difference, not a replacement** —
   `crates/gt-ui/src/sidebar.rs`, `merge_steps` (pure, unit-tested) and
   `apply_merge`; `load_into` builds the new `Vec<Entry>` and applies the steps.
   Removed rows go, new rows are inserted at `insertion_index`, unchanged rows
   keep their `glib::BoxedAnyObject` (and so their `TreeListRow`, expanded
   state and children), and a changed row is replaced only when its name,
   `is_dir` or icon changed. An `ignored` flip updates the boxed `Entry` in
   place and `rebind_bound_row` updates the bound row's dim state. I first
   emitted `items_changed(pos, 1, 1)` as the brief suggested, but GTK's
   `TreeListModel` answers that by removing and re-adding the node, which
   folded the folder in a scratch run; updating the bound widgets keeps the
   row object and its expanded children. The sort is still `compare_entries`.
2. **A folder rename carries its open tabs** —
   `crates/gt-core/src/project.rs`, `moved_path` (pure, unit-tested: the item,
   a descendant, `src2/a.txt` against `src`, and an unrelated path), and
   `crates/gt-ui/src/window.rs`, `renamed_path`. Every tab at or below the old
   path is remapped, monitored again, renamed and redrawn; the window title and
   status refresh. Only the active tab's new path is added to recent files.
3. **Watches and stores leave with their rows** —
   `crates/gt-ui/src/sidebar.rs`, `forget_subtree`, called by `apply_merge` for
   every removed or replaced row and by `remove_entry`. It drops every store,
   monitor, generation and fresh marker whose path equals the row or is below
   it. `refresh` now reloads the root plus the paths in the new `expanded` set,
   not every store ever created. `log_watch_count` writes
   `sidebar: watching N folder(s)` at `log_verbose` after each monitor change.
4. **The expanded handler is per bound row, not per address** —
   `crates/gt-ui/src/sidebar.rs`, `build_factory`. `watched_rows` is gone;
   `bind` connects `notify::expanded` and keeps the `SignalHandlerId` in
   `RowSlots.expanded`, `connect_unbind` disconnects it and clears the slots'
   entry and row, and `connect_teardown` removes the `slots` record. A rebound
   row cannot get two handlers, and a new row always gets one.
5. **Show in Files no longer blocks the main loop** —
   `crates/gt-ui/src/window.rs`, `show_in_files`. It uses
   `gio::bus_get_future` with `gio::BusType::Session` and
   `DBusConnection::call_future` inside `glib::spawn_future_local`; the failure
   toasts are unchanged.
6. **File icons line up with folder icons** —
   `crates/gt-ui/src/sidebar.rs`, `build_factory`. A file row keeps the
   expander button in the row, visible but at `set_opacity(0.0)` with
   `set_can_target(false)` and `set_can_focus(false)`, so the same depth has the
   same icon x-position. `look/css.rs` did not need a change.
7. **A refused name says why** — `crates/gt-ui/src/window.rs`, `name_dialog`.
   A name with `/`, `.` or `..` shows
   `A name can't contain “/” or be “.” or “..”.`; an empty name still closes
   silently like Cancel.
8. **The first expand reads once** — `crates/gt-ui/src/sidebar.rs`,
   `child_store` records the folder in `fresh` as it starts its read, and the
   `notify::expanded` handler consumes that marker and skips `refresh_dir`.
   Later expands (after collapse) still re-read, which is now a cheap merge.

### API citations (r1)

- `gio-0.22.11:src/auto/functions.rs:62` — `bus_get_future`;
  `src/auto/dbus_connection.rs:150` — `DBusConnection::call_future`.
- `gio-0.22.11:src/auto/list_store.rs:53` — `insert`, `:64` — `remove`;
  `src/list_store.rs:58` — `splice` (the old rebuild, now unused here).
- `gtk 4.22.4:gtk/gtktreelistmodel.c:315` —
  `gtk_tree_list_model_items_changed_cb` removes the old node and inserts a new
  one for `removed = added = 1`, which is why r1 does not use
  `items_changed` for a rebind.
- `gtk4-0.11.5:src/auto/tree_list_row.rs:163` — `connect_expanded_notify`;
  `src/signal_list_item_factory.rs:101` — `connect_unbind`, `:73` —
  `connect_teardown`; `src/auto/widget.rs:1125` — `set_can_focus`, `:1133` —
  `set_can_target`, `:1338` — `set_opacity`.
- `glib-0.22.11:src/object.rs:2178` — `ObjectExt::disconnect`;
  `src/functions.rs:289` — `spawn_future_local`.

### Verified (r1)

- **[observed]** `./scripts/check.sh` → `all checks passed`; 105 + 12 + 89 =
  206 tests passed.
- **[observed]** a scratch run under `/tmp/gimbal-text-m2a-r1` (scratch
  `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME`, `GIMBAL_LOG=1`),
  stopped by PID after about 9 s, with `gapplication action` for the app's own
  commands and scratch filesystem writes for the monitor events:
  - **Reveal Active File** expanded `src`, logged `sidebar: watching …/src`,
    `watching 2 folder(s)` and one `read …/src (3 entries)`. There was no
    second read from that expand.
  - **Show Ignored Files** twice re-read `src` and the root (the expected
    refresh), with no `stopped watching …/src` line; **Reveal Active File**
    again only logged `revealed …/src/a.txt` and did not re-read `src`. The
    watched-folder count stayed 2.
  - Creating, renaming and deleting `new.txt` at the root logged `added
    …/new.txt`, `removed …/new.txt`, `added …/renamed.txt`, `removed
    …/renamed.txt`; `src` was not re-read and no collapse/watch line appeared.
  - Writing `.gitignore` with `src/hidden.txt` re-read the root (4 entries) and
    `src` (2 entries); the hidden row left and `src` stayed expanded, again
    with no `stopped watching …/src`.
  - A second scratch run showed ignored files, expanded `src`, then wrote a
    `.gitignore` with `src/` so the `src` row's own `ignored` flag flipped.
    Both folders re-read, `src` was not replaced, no `stopped watching …/src`
    appeared, and a second Reveal Active File only logged `revealed` (no
    re-read), so the in-place rebind kept it expanded.
  - A third run expanded `src` and moved it to `lib` on disk. The root monitor
    logged `stopped watching …/src`, `watching 1 folder(s)`, `removed …/src`
    and `added …/lib`, so the leaving row took its watch with it.
- **[inferred]** Folder rename via the tree dialog, the Name toast and the
  Show in Files toast need a hand test (no pointer/keyboard injection), but
  `moved_path` covers the path mapping and `show_in_files` is now asynchronous.

### Needs a hand test (r1)

- With `src` expanded, toggle **Show Ignored Files** on and off; `src` and any
  folder below it stay expanded. Do the same after a rename, a trash, New File
  and New Folder.
- With ignored files shown, add a `.gitignore` rule that makes an expanded
  folder ignored; it dims but stays expanded and keeps its watch.
- Rename a **folder** with files open inside it; every tab under it follows the
  new path, keeps saving, and its monitor still reports outside changes.
- Collapse and re-expand a folder after changing it on disk; the change appears
  and deeper expanded folders stay expanded.
- **Show in Files** with Gimbal Files closed; the editor stays responsive until
  the toast appears.
- Check a file row's icon sits exactly under a folder row's icon at the same
  depth.
- New File / New Folder / Rename with `/`, `.` or `..` shows the refusal toast;
  an empty name closes like Cancel.
- Watch the log on a first expand: one `read` for that folder, none from the
  expand handler; a folder removed from the tree logs `stopped watching` and
  reduces `watching N folder(s)`.

## Verified

- **[observed]** `./scripts/check.sh` → `all checks passed`; 104 + 12 + 83 =
  199 tests passed.
- **[observed]** a scratch launch on `/tmp/gimbal-text-m2a-run` with a scratch
  `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `XDG_DATA_HOME`, stopped by PID after
  8 s:
  - `project: opened /tmp/gimbal-text-m2a-run/project`;
  - `file: loaded …/src/a.txt (UTF-8, LF)`;
  - `sidebar: read …/project (5 entries)` — `a.log` and `build/` were hidden,
    `keep.log`, `.gitignore`, `file2.txt`, `file10.txt` and `src` were present;
  - `recently-used.xbel` contains the project folder and the file.
- **[observed]** with `show_ignored = true`, the same root reads **7 entries**
  (`a.log` and `build` included).
- **[observed]** with `sidebar_visible = false` the launch still worked and read
  the root; no window was opened by hand to see the strip.
- **[observed]** driving the app's own actions with
  `gapplication action io.github.kcanady21.GimbalText <action>` (no pointer or
  keyboard injection), in a 6 s scratch run:
  - `project-reveal-active-file` expanded `src`, then `src/deep`, logged
    `sidebar: watching …/src`, `read …/src (1 entry)`, `…/src/deep (1 entry)`,
    then `sidebar: revealed …/b.txt`;
  - `view-sidebar` logged `collapsing`, stopped watching the root after
    300 ms (`ms(200)`), and logged `collapsed (panel 348 px)`;
  - a second `view-sidebar` logged `expanding`, re-watched the root and logged
    `expanded (panel 348 px)`;
  - two `view-sidebar` calls 100 ms apart logged `collapsing` then `expanding`
    and finished expanded without a panic;
  - creating, deleting and renaming at the root logged `sidebar: added` and
    `sidebar: removed` for the one entry, with no `stopped watching …/src`
    lines: the expanded `src/deep` rows stayed expanded;
  - after writing a `.gitignore` with `*.tmp` and then `c.tmp`, the root
    re-read with 3 visible entries (the ignored `c.tmp` absent).
- **[observed]** every scratch launch used only `/tmp/gimbal-text-*` and a
  scratch XDG tree, ran for at most 8 s, and was stopped by its PID.
- **[inferred]** the interactive parts below (portals, dialogs, drag, right
  click) were not exercised because pointer/keyboard injection is forbidden for
  coding agents.

## Needs a hand test

Copy these into `TESTING-BACKLOG.md`:

- **Open Folder…** through the ☰/empty-page button uses the portal; the panel
  title is the folder name and its tooltip is the full path.
- **F9** collapses and expands the panel; the outline fades only near the strip;
  a second F9 mid-animation reverses; no width is written by the animation.
- **Drag the panel's inner edge**; the width is saved to `sidebar_width`,
  survives a restart, and cannot go below 300 design px.
- **Recent Folders** in ☰ lists the last ten folders and reopens one.
- **`gimbal-text <folder>`** and **`--new-window <folder>`** open the project;
  a file inside it opens as a tab.
- **Opening a different folder** with modified tabs asks Save All / Discard All /
  Cancel, and Cancel keeps the old project.
- **Tree:** a large folder opens fast; folders come before files; `file2` is
  before `file10`; icons follow the desktop's icon theme; a folder is read only
  when first expanded.
- **Tree live updates:** creating, deleting and renaming inside an expanded
  folder changes the rows; a collapsed folder is not watched.
- **Selection and opening:** a single click selects, double-click and Enter open
  a file (or switch to its tab); a folder toggles.
- **Switching tabs** highlights the visible file in the tree;
  `project.reveal-active-file` expands down and scrolls to it.
- **Right-click:** Open, Open in New Window, Copy Path, Show in Files (Gimbal
  Files appears with the item), New File…, New Folder…, Rename…, Move to Trash.
- **Rename an open file:** its tab follows the new name and the file monitor
  keeps working.
- **Trash an open file:** the “deleted on disk” banner appears; trashing a
  folder asks first; nothing is permanently deleted.
- **Keyboard:** arrows move/expand/collapse, Enter opens, F2 renames, Delete
  trashes, Escape returns to the editor.
- **`.gitignore`:** a nested file, `!keep.log`, `build/` and `.git` behave as
  git does; editing an expanded folder's `.gitignore` refreshes the visible
  rows; **Show Ignored Files** shows them dimmed and persists.
- **With no project** the panel says “No folder open” and offers Open Folder…;
  with the sidebar off only the strip/button remains.
- **Line 1:** `gimbal-text SCOPE.md:20` and a file opened at line 20 put line 1
  exactly under the header, not a few pixels below it.
- **NixOS module:** after a test generation, `text/html` is not a default for
  Gimbal Text (a browser still wins), while Gimbal Files' Open With still lists
  Gimbal Text for HTML.
- **Scale change during the collapse animation** retargets smoothly instead of
  snapping.
- The project is still per run; restoring it belongs to M2d.

## API citations

- `ignore-0.4.33:src/gitignore.rs:234` — `matched_path_or_any_parents`;
  `:320` — `GitignoreBuilder`; `:405` — `add`; `:583` —
  `gitconfig_excludes_path`.
- `gtk4-0.11.5:src/auto/tree_list_model.rs:24` — `TreeListModel::new`;
  `:109` — `row`; `src/auto/tree_list_row.rs:56` — `item`, `:63` — `parent`,
  `:81` — `set_expanded`.
- `gtk4-0.11.5:src/auto/list_view.rs:135` — `scroll_to`;
  `:205` — `set_single_click_activate`.
- `gtk4-0.11.5:src/auto/file_dialog.rs:571` — `select_folder`.
- `gio-0.22.11:src/file.rs:347` — `enumerate_children_future`;
  `src/auto/file_enumerator.rs:206` — `next_files_future`;
  `src/auto/file.rs:1131` — `monitor_directory`, `:1756` — `query_info`,
  `:916` — `make_directory`,
  `:296` — `create`, `:2624` — `set_display_name`,
  `:2881` — `trash`;
  `src/auto/functions.rs:175` — `content_type_get_symbolic_icon`;
  `src/auto/dbus_connection.rs:190` — `call_sync`.
- `libadwaita-0.9.2:src/auto/timed_animation.rs:25` — `TimedAnimation::new`;
  `src/auto/callback_animation_target.rs:21` — `CallbackAnimationTarget::new`.
- `gt-core:crates/gt-core/src/project.rs:48` — `Project::open`;
  `:85` — `ProjectSlot`; `:136` — `compare_names`.
- `gt-core:crates/gt-core/src/ignored.rs:26` — `Ignorer::for_project`;
  `:52` — `is_ignored`; `:77` — `invalidate`.
- `gt-core:crates/gt-core/src/cli.rs:47` — `CommandLine::folder`;
  `:93` — `parse_with_dirs`.
- `gt-core:crates/gt-core/src/config.rs:63` — F9, `:64` — Ctrl+Shift+E;
  `:113` — `sidebar_visible`, `:115` — `sidebar_width`, `:117` —
  `show_ignored`; `:663` — `write_sidebar_width`.
- `gt-ui:crates/gt-ui/src/window.rs:783` — `open_project`;
  `:880` — `start_sidebar_animation`; `:949` — `sidebar_dragged`;
  `:1240` — `trash_path`; `:3286` — `scroll_to_cursor_when_mapped`.
- `gt-ui:crates/gt-ui/src/sidebar.rs:254` — `set_project`;
  `:373` — `set_rest`; `:402` — `frame`; `:431` — `reveal_path`;
  `:538` — `build_factory`; `:900` — `load_into`; `:933` — `monitor_dir`;
  `:1063` — `read_entries`.
- `gimbal-files 7a56702:crates/fm-ui/src/layout.rs` — `strip_width`,
  `motion_width`, `collapse_progress`, `outline_opacity`,
  `button_inset` (adapted in `sidebar_layout.rs`);
  `crates/fm-ui/src/frame.rs` — `panel`, `sidebar_host`,
  `toggle_sidebar_to`, `begin_motion`, `frame_sidebar`, `finish_sidebar`
  (adapted); `crates/fm-ui/src/look/css.rs` — `.gl-panel`,
  `.gl-panel-outline`; `crates/fm-ui/src/look/tokens.rs` — `DIR_ROW_H`,
  `SIDEBAR_W`, `SIDEBAR_MIN`, `TEXT_ITEM`, `ICON_PIN`.

## Files

- `Cargo.toml`, `Cargo.lock` (`ignore =0.4.33`)
- `crates/gt-core/Cargo.toml`
- `crates/gt-core/src/lib.rs`
- `crates/gt-core/src/project.rs` (new)
- `crates/gt-core/src/ignored.rs` (new)
- `crates/gt-core/src/cli.rs`
- `crates/gt-core/src/command.rs`
- `crates/gt-core/src/config.rs`
- `crates/gt-ui/src/main.rs`
- `crates/gt-ui/src/app.rs`
- `crates/gt-ui/src/window.rs`
- `crates/gt-ui/src/header.rs`
- `crates/gt-ui/src/sidebar.rs` (new)
- `crates/gt-ui/src/sidebar_layout.rs` (new)
- `crates/gt-ui/src/look/tokens.rs`
- `crates/gt-ui/src/look/css.rs`
- `nix/gimbal-text.nix`
- `docs/notes/M2a.md` (this file)

No file outside this list was changed. `TESTING-BACKLOG.md` was not edited;
the hand-test list above is for Claude to copy.
