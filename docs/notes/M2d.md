# M2d — Named sessions

Date: 2026-12-01. Base: `main` at `f7ed9d8` (M2u), as the brief says. **No git
command was run**, read-only or otherwise; the reviewer checks the starting
commit. Only `crates/gt-core/**`, `crates/gt-ui/**` and this note changed.

Unless a line says **[observed]** or **[inferred]**, a statement about the
code, a crate or a specification is **[read]** from this repository, the
pinned crate sources named in the citations, or the brief.

`scripts/check.sh` passed twice in a row, ending `all checks passed` both
times. **[observed]** `cargo test --workspace` is **378 passed**: 225
`gt-core`, 12 `gt-save-root`, 141 `gt-ui`. M2d adds 14 core tests (12 in
`session.rs`, 2 in `workspace/tests.rs`).

## What landed

### 1. The session file (`gt-core/src/session.rs`)

A new pure TOML module, ported from Gimbal Files' `session.rs` and reshaped for
Gimbal Text's workspace:

- **The document:** `Session { focused_window, windows }`, `WindowState` with
  `project`, `sidebar_visible`, `sidebar_width`, flat `focused_tab` and groups
  in strip order; `GroupState` with `name`, `number`, positional `columns`,
  `heights`, `widths` and its `tabs`; `TabState` with `file` (`None` for
  Untitled), cursor line/column, optional selection bounds and scroll x/y.
- **Positional references only.** A group's columns name positions in its
  `tab` list; a window's focus is a flat position across its groups. No ids are
  written. A path or name that is not UTF-8 is written as `{ bytes = [ … ] }`
  and both forms read back.
- **Paths:** `$XDG_STATE_HOME/gimbal-text/sessions/<name>.toml` and
  `$XDG_STATE_HOME/gimbal-text/session-current`; a relative or missing XDG
  directory falls back to `~/.local/state`. `valid_name` refuses empty names,
  `.`, `..`, `/` and NUL. The current name is trimmed, validated and defaults
  to `Default`.
- **Save/load:** `save` writes the whole document through `<file>.tmp` then
  `rename`. An empty workspace (`windows.is_empty()`) leaves the previous file
  alone. `load` returns a fresh one-window session for a missing file and a
  fresh session plus one `SessionProblem` for an unreadable, unparsable or
  wrong-version file. `preserve_bad` copies the file to `<name>.toml.bad`.
- **Missing files:** `load` takes an `exists` test. A file that is gone is
  skipped, its positions are removed from its columns, emptied columns are
  dropped with their heights and widths, and a group left with one tile becomes
  one normal tab. A group left with two or more tiles in one column gets the
  two-column floor. `Loaded.missing_files` is the count the UI toasts. Hand
  heights and widths survive on untouched columns; a changed column falls back
  to `Default`.
- **The picker's data:** `list` reads every `*.toml`, counts its files and
  uses the file's mtime for "last used"; `ago` turns that into "just now",
  "N minutes ago", "N hours ago", "yesterday" or "N days ago".
- **Tests:** the two-window round trip (one window is a three-column split with
  hand widths and heights, selections and scroll), a missing file with column
  repair, a split left with one tile, a non-UTF-8 path, a bad file,
  `preserve_bad`, a wrong version, an empty workspace, path and name rules,
  the picker list and relative times.

### 2. The model restore (`gt-core/src/workspace/mod.rs`)

`workspace::RestoredGroup` plus `Window::restored(groups, focused_tab)` rebuild
a window's groups, strip and selection from the session's positional columns.
It validates that the columns name every tab exactly once, that a split has two
or more columns and that a window's focus is inside it, then runs
`check_invariants`. The session's group numbers are kept; a duplicate split
number is refused rather than silently renumbered.

### 3. Saving and restoring (`gt-ui`)

- **The working session saves itself.** `State::schedule_session_save` is a
  one-second one-shot debounce, cleared when it fires. It is called from
  `sync_order`, `set_active`, project open/close, the sidebar toggle and width
  drag, split size changes, tab load/save/rename, cursor movement and both
  scroll adjustments. `save_session_now` gathers every open window through
  `EditorWindow::session_state` and logs
  `session: saved Default (2 windows, 7 views)` plus one line per window with
  its column counts, stored widths and each view's cursor line.
- **Save points:** `app.quit` saves before asking the windows; a window close
  saves the remaining windows, and the last window is saved while it is still
  in the list so its final layout is not lost; `query-end` saves silently
  before the M1e silent-close path; session switches save the old session
  before the save checks. A save is refused while `session_restoring` is true.
- **No save during a restore:** restored files still loading are counted by
  `begin_restore_loads`/`finish_restore_load`. `session_restoring` clears only
  when the last one arrives (or an error reports itself), so a slow loader
  cannot write the new session with empty buffers.
- **Restoring at start:** `ensure_started(true)` loads the current name and
  file. Every window is built with `EditorWindow::new_empty` and
  `restore_session`, which creates each view with `make_tab`/`make_view` and
  calls `open_path_at`'s normal loader (`load_file`) — no shortcut skips
  encoding detection, banners, `/nix/store` read-only or the unreadable-file
  notice. A root-owned unreadable file therefore restores with M1d's **Open as
  Administrator** banner and no password prompt; a `/nix/store` file restores
  read-only.
- **Projects and layout:** the project path opens only when it is still a
  directory; otherwise the sidebar stays empty. Sidebar visibility and width
  are restored per window without writing the global config. Groups, columns,
  hand widths and heights go through `Window::restored`; the focused view is
  made active again.
- **Cursor, selection and scroll:** `Tab` keeps `saved_cursor`,
  `saved_selection` and a pending scroll. A view with its own document takes
  its buffer cursor straight away; a shared document keeps the per-view places
  because GtkSourceView has one insert mark and one selection per buffer. Scroll
  positions apply when the scroller maps, so a hidden tile still opens at its
  saved place.
- **Crash recovery still runs.** After a session restore, M1c's recovered
  buffers open in the focused window. The session stored no text, so the
  recovered tab is the one with the edits; the session's empty Untitled tab
  stays for the layout.
- **Window title:** `update_title` appends the session name when it is not
  `Default`, e.g. `notes.md — Gimbal Text (Thesis)`.
- **Debug hook:** in debug builds only, a string `session-test` action accepts
  `save-as:Name`, `open:Name`, `rename:Name`, `delete:Name`, `save` and
  `manage`, for the live run where the dialogs cannot be driven.

### 4. Named sessions (`gt-core` commands and the picker)

Commands added to the registry:

- `session.save-as` (name) — copy the working session to a new name and switch
  name; an existing name is refused with a toast.
- `session.open` (name) — save-check every window with the M1e Save All /
  Discard All / Cancel dialog, close them without prompting again, and restore
  the other session. Cancel stops the switch and leaves every window open.
- `session.rename` (name [, from]) — rename the current session, or `from`
  when the picker names another one. See the deviation below.
- `session.delete` (name) — asks first and refuses the session in use.
- `session.manage` — opens the picker. No default shortcuts were added; Kyle
  binds them in M2e.

The picker (`gt-ui/src/session_picker.rs`) is an `adw::Dialog` filled with the
`gl-` look classes `.gl-session-*`: a list of name, file count and "last used"
with the current session marked, and **Open**, **Rename…**, **Delete…**,
**New Session…**. A single click selects; double-click or Enter opens
(`ListBox::set_activate_on_single_click(false)`). The name prompts are
`adw::AlertDialog`s. The ☰ menu has a **Session** section with the current
name, **Sessions…** and **Save Session As…**.

## Copied from Gimbal Files

Every ported section carries an origin line in its module header.

- `crates/gt-core/src/session.rs` ← gimbal-files `7a56702`
  `crates/fm-core/src/session.rs`: the file shape and `version`, the state
  directory rules, the positional groups/columns idea, the `{ bytes = [ … ] }`
  path form, the writers/readers (`document_for`, `window_table`,
  `group_table`, `tab_table`, `read_os`), `save`, `load`, `preserve_bad`, the
  empty-workspace rule and the temporary-file-plus-rename save.
- The differences are Gimbal Text's own: views with files, cursors,
  selections and scroll rather than folders and file selections; missing-file
  pruning in the module; hand split sizes; and the session name in the path.
- `crates/gt-core/src/workspace/mod.rs`'s `Window::restored` follows Gimbal
  Files' restore intent (fresh ids, positional references, validation) but is
  written for Gimbal Text's n-column `SplitLayout`.

## Decisions and deviations

1. **The session is a `Session` of its own, not a `Workspace::restore` data
   tree.** That keeps `gt-core` free of GTK and lets the UI make each document
   through its normal loader. `Window::restored` is the one place positional
   columns become live ids.
2. **`session.rename` has an optional second argument `from`.** The brief's
   `session.rename (name)` renames the session in use; the picker's
   **Rename…** must rename whichever row is selected, so the command accepts
   `from` and the picker sends it. Without `from` the command behaves exactly
   as the brief says.
3. **A missing file is pruned by the session module.** Only the two-column
   floor is repaired; the model's close-time rebalancing is not repeated,
   because the brief only asks that a one-tile split become a normal tab and
   that hand sizes survive. A column whose tiles changed falls back to
   `Default` height.
4. **No window geometry is stored.** The brief's list is the project, sidebar,
   groups, columns, sizes and views' files/cursors; window width and height
   were not in it. The window still uses its default size.
5. **One selection per shared buffer.** Two tiles of the same file share
   GtkSourceView's buffer, so its live cursor and selection belong to the
   focused tile; the other tile keeps its own saved places and restores them
   when focused. Single-view documents keep their live buffer place.
6. **Recovery after a restore.** An Untitled tab with text is not written into
   the session; M1c restores its text as a tab, while the session's empty
   Untitled tab keeps the layout. On a crash this can show both the empty
   placeholder and the recovered tab; that is the literal reading of decision
   2 ("left to recovery") and is called out for a hand test.
7. **Session names.** Names are validated as file names and are not allowed to
   contain `/`; save-as refuses an existing name rather than overwriting it.
8. **The dragged-tooltip carry-over was already fixed in M2c3; the deadline
   needed one more step.** A drag already calls `show_tooltips(false)`
   (`gt-ui/src/split.rs:466`), so nothing changed there. M2c3 raised `wait_for`
   to 20 s, but a `check.sh` run on this machine still timed out once at 21.5 s
   even though the condition comes true; the ceiling is now 60 s, with the
   condition unchanged (`gt-ui/src/split.rs:967-970`). **[read, observed]**
9. **The live run was Broadway.** `gtk4-broadwayd :8` names its socket
   `broadway9.socket` (`port + 1`, `gtk-4.22.4:gdk/broadway/broadwayd.c:580`),
   and GDK connects to the same name from `BROADWAY_DISPLAY=:8`
   (`gdkbroadway-server.c:120`). The app also needs the daemon's
   `XDG_RUNTIME_DIR` (`/run/user/1000` here), while config, state, data and
   cache stay in the scratch tree. An earlier attempt with `:9` failed with
   `Failed to open display` because it looked for `broadway10.socket`; M2c3's
   socket-family note did not apply once the display number matched. Both the
   app and Broadway were stopped by PID.

## API citations

- `gtk4-0.11.5:src/auto/text_buffer.rs:415,458,501,732,806` —
  `iter_at_line_offset`, `line_count`, `selection_bounds`, `place_cursor` and
  `select_range`, used for the per-view cursor and selection.
- `gtk4-0.11.5:src/auto/adjustment.rs:196,242,274` — `value`, `set_value` and
  `connect_value_changed`, used for the per-view scroll save/restore and its
  debounce.
- `gtk4-0.11.5:src/auto/list_box.rs:294,521` —
  `set_activate_on_single_click` and `connect_row_activated`, so the picker
  opens on a double click or Enter.
- `libadwaita-0.9.2:src/auto/dialog.rs:471,490,501,509,561` — `present`,
  `set_child`, `set_content_height`, `set_content_width` and `set_title`.
- `glib-0.22.11:src/source.rs:31` — `SourceId::remove` treats a missing source
  as a programmer error. The debounce therefore clears its stored id *inside*
  the one-shot callback before saving; otherwise a later schedule removed an
  already-fired source and panicked (found by the live run).
- `gio-0.22.11:src/auto/simple_action.rs:25` — a `SimpleAction` with
  `VariantTy::STRING`, used only by the debug `session-test` action.
- `gtk-4.22.4:gtk/gtktextbuffer.c` (through the bindings above) — one insert
  mark and one selection per buffer, the reason shared documents use per-view
  saved places.
- gimbal-files `7a56702` `crates/fm-core/src/session.rs:30-243,275-505,511-666`
  — the session document, path serialisation, save/load and `preserve_bad`.

## Verification

- **[observed]** `scripts/check.sh` twice, end to end: fmt, Clippy with
  `-D warnings`, tests, release build and `cargo deny`, both
  `all checks passed`.
- **[observed]** `cargo test --workspace`: 225 `gt-core`, 12
  `gt-save-root`, 141 `gt-ui`, 0 failed.
- **[observed]** The core tests cover the requested round trip, missing file,
  non-UTF-8 path, bad file, wrong version and empty workspace, plus column
  repair, one-tile splits, names, the picker list, relative times and
  `Window::restored`'s validation.

### The live run

**[observed]** Scratch tree `/tmp/gimbal-text-m2d-broadway/{config,state,data,
cache,project}`, four text files, `gtk4-broadwayd --port 8090 --address
127.0.0.1 :8`, the app with `GDK_BACKEND=broadway`, `BROADWAY_DISPLAY=:8`,
`GIMBAL_LOG=1`, `XDG_RUNTIME_DIR=/run/user/1000` and `XDG_CONFIG_HOME`,
`XDG_STATE_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME` under the scratch tree.
The debug `GIMBAL_TEXT_TEST_SPLIT=3` hook was on. Each app run and Broadway
were stopped by PID; no input was injected.

The app logged `display=GdkBroadwayDisplay`. **[observed]**

1. Opened the project and four files with the hook splitting the first three.
   The fourth became the fourth tile, so the split was two columns `[2, 2]`.
   The cursors came from `file:line` arguments:
   `[one.txt@2, three.txt@4, two.txt@3, four.txt@2]`.
2. Focused the right column and moved its tile right, giving three columns
   `[2, 1, 1]`.
3. Quit with `app-quit`. The quit saved:

```text
session: saved Default (1 windows, 4 views)
session: window 1 saved: columns [[2, 1, 1]], widths ["[Default, Default, Default]"], cursors [one.txt@2, three.txt@4, four.txt@2, two.txt@3]
```

4. Started again with no arguments. The restore read the same file:

```text
run: Gimbal Text 0.1.0; GTK 4.22.4; libadwaita 1.9.1; display=GdkBroadwayDisplay
session: window 1 restored: columns [[2, 1, 1]], widths ["[Default, Default, Default]"], cursors [one.txt@2, three.txt@4, four.txt@2, two.txt@3]
session: restored Default (1 windows, 4 views)
split: 3 columns [2, 1, 1], widths [576, 576, 576], heights [[300, 300], [616], [616]], gap 16 px, body 1792x632 of 607x632, scroll y=0
```

The columns, stored widths and every cursor line match. The visible 576 px
columns are the recomputed equal shares of the restored `Default` widths, as
M2c1 defined them.

Named sessions in the same restore run:

```text
session: saved Thesis (1 windows, 4 views)
session: switched to new session Thesis
session: switching to Default
session: window 1 restored: columns [[2, 1, 1]], widths ["[Default, Default, Default]"], cursors [one.txt@2, three.txt@4, four.txt@2, two.txt@3]
session: restored Default (1 windows, 4 views)
session: switching to Thesis
session: window 1 restored: columns [[2, 1, 1]], widths ["[Default, Default, Default]"], cursors [one.txt@2, three.txt@4, four.txt@2, two.txt@3]
session: restored Thesis (1 windows, 4 views)
```

Afterwards `sessions/Default.toml`, `sessions/Thesis.toml` and
`session-current` (containing `Thesis`) all exist. **[observed]**

## Needs a hand test

- Start with a session, quit, and start with no arguments on a real desktop:
  the three columns, both hand widths/heights from a drag, the focused tile,
  and every view's cursor, selection and scroll should return. Repeat at
  100 % and 200 % interface scale.
- Open a file and folder argument on a start with a session: the session
  restores first and the arguments open into its focused window.
- `--session Thesis`, `--new-window`, and a second launch while a window is
  running.
- The ☰ **Session** section: current name, **Sessions…**, **Save Session
  As…**, and the window title `… — Gimbal Text (Thesis)`.
- The picker itself: single click selects, double-click and Enter open,
  current session marked, file counts and "2 hours ago", Open / Rename… /
  Delete… / New Session…, and Escape.
- Rename and delete a session that is not open; delete the open session is
  refused; save-as with an existing name is refused.
- Cancel in a session switch's Save All dialog leaves every window open and
  the current session unchanged.
- A session with a missing file shows the toast and repairs its split; a
  missing project folder leaves the sidebar empty; a root-owned unreadable
  file shows the **Open as Administrator** banner with no password prompt; a
  `/nix/store` file is read-only.
- A crash with an Untitled tab that has text: recovery brings its text back
  and the session's empty Untitled placeholder is still there (see decision
  6). Confirm the layout is acceptable, or say whether the placeholder should
  be merged with the recovered tab.
- A shared document in two tiles: each tile's cursor and selection come back
  when it is focused; the live buffer keeps the focused tile's place.
- Logout with unsaved edits: the session saves silently and recovery keeps the
  edits.

## Outside my files

- `TESTING-BACKLOG.md` was not edited because the brief's Output list names only
  `crates/gt-core/**`, `crates/gt-ui/**` and this note; the hand-test list
  above is the material for it.
- A save failure or a save-dialog dismissal during a session switch stops the
  save chain without calling either completion, so `session_switching` stays
  set. The windows remain usable and Cancel is handled correctly; a later
  switch would need the save chain to report failure. This is the one edge
  this part does not close.
