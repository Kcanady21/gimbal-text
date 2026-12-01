# M1c — files, search and spell check

Date: 2026-11-30. Base: `main` at `6f22b9e` (M1b). Start was checked by reading
`.git/HEAD` and `.git/refs/heads/main` — no `git` command was run.

`scripts/check.sh` prints `all checks passed` (fmt, clippy `-D warnings`, tests,
release build, `cargo deny`). `cargo test --workspace` is **111 passed**:
58 `gt-core`, 53 `gt-ui`, 0 ignored.

## What landed

### Files
- `gtk::FileDialog` for Open and Save As; Ctrl+O, Ctrl+S, Ctrl+Shift+S.
- `gtk::RecentManager`: every successful load/save is added, and the ☰ menu
  lists the ten newest local entries (each dispatches `file.open-path`).
- Saving uses `sourceview5::FileSaver`, i.e. GIO's `g_file_replace_async`:
  local files are written to a temporary file and renamed into place. A live
  save of a `0640` file kept `0640`.
- A failed Open turns the temporary tab back into an untitled one; a failed
  reload keeps the buffer and shows a toast (or the deleted banner when the
  file is gone).
- `file.save-as`, `file.open-path`, `file.reload`, `file.keep-mine` and
  `file.dismiss-notice` are commands. Save As is also reachable from the
  deleted-file banner.

### Formats (GtkSourceView)
- `FileLoader` auto-detects the encoding and newline type; the status bar
  shows language, charset, line ending, line and column.
- FileLoader does **not** normalise CRLF/CR to LF: a loaded `\r\n` stays in
  the buffer. The buffer is normalised to `\n` after load (or after a manual
  encoding reopen), and `FileSaver` writes the chosen ending back. Live matrix:
  LF, CRLF, CR, no final newline, empty, and editorconfig overrides all round
  trip correctly.
- `implicit-trailing-newline` defaults to **TRUE**, so saving would add a
  newline to a file that had none. The load path reads the file's last byte
  (`format::file_has_final_newline`) before the loader runs and again after
  it; the snapshot records the flag. A live save of `one\ntwo` (no final
  newline) stayed without one.
- "Reopen with encoding" decodes the file with `glib::convert` from the chosen
  charset. `GtkSourceFileLoader`'s only encoding hook is
  `set_candidate_encodings`, which the 0.11.3 wrapper does not expose, and its
  heuristic candidates do not include every charset the menu lists. The
  decoded text keeps its line endings explicitly (`implicit-trailing-newline`
  is false), so the loader's strip/add rule is not applied twice.
- The line-ending submenu (`LF`, `CRLF`, `CR`) marks the current one and
  marks the buffer modified; the save uses it. An `.editorconfig`'s
  `end_of_line` wins again after a save, as it should.

### `.editorconfig`
- Pure-Rust `ec4rs` 1.2.0 (Apache-2.0), not `libeditorconfig`. 2.0 is still a
  release candidate, so 1.2 is pinned. `properties_of` handles the parent
  chain, `root = true`, globs and the `indent_size = tab` fallbacks.
- Read on load and on save-as; applied over the config:
  `indent_style`, `indent_size`, `tab_width`, `end_of_line`,
  `insert_final_newline`, `trim_trailing_whitespace`, `charset`.
- `charset` is used for **saving** (live: `charset = latin1` wrote
  `café` as `63 61 66 e9 0a`). Detection still decides how a file is read;
  use Reopen with Encoding when detection is wrong. `utf-8-bom` maps to
  UTF-8 and does not write a BOM (see limitations).
- `trim_trailing_whitespace` and `insert_final_newline` are applied to the
  buffer immediately before save (`prepare_for_save` in `gt-core`, tested).
  They do not change what a loaded file shows; the buffer shows the file's
  actual ending.

### Watching files
- One `gio::FileMonitor` per open path, recreated on save-as/reload.
- Unmodified buffer: reload, restoring line/column.
- Modified buffer: a window banner offers **Reload** / **Keep Mine**.
- Deleted: a banner offers **Save As…** / **Dismiss**; the buffer stays.
- A file that is absent when a monitor event arrives is treated as deleted
  before a load is attempted.
- Own saves set a suppression flag for 600 ms so the monitor does not reload
  straight after a save. Concurrent monitor events are ignored while a load
  is in flight.

### Search and replace
- `sourceview5::SearchContext` per tab, created lazily; settings are
  window-wide (`SearchPrefs`): regex, case, whole word, wrap on.
- Ctrl+F / Ctrl+H; Enter and Shift+Enter for next/previous; match count and
  "Invalid regular expression"; replace and replace all.
- The bar is Gimbal Files' `gl-field` look (CSS copied), with text toggles
  `Aa`, `ab`, `.*` and icon buttons.
- Replace One starts at the cursor/selection end and replaces the next match.
  Replace All turns wrap-around off for the loop (so it terminates), then
  restores it. The replacement text may contain regex backreferences.
- The three toggles dispatch `edit.find-regex`, `edit.find-case` and
  `edit.find-word`; the window flips the preference and syncs the button.
  The preferences are per window, not persisted.

### Spell check
- `libspelling` 0.5.0 (MIT) / `libspelling-sys` 0.5.0, matching gtk4 0.11 and
  sourceview5 0.11. One `TextBufferAdapter` per tab, created only while the
  file type has it on.
- Default: on for plain text/untitled and Markdown, off for code. A code type
  is checked in comments and strings through libspelling's `no-spell-check`
  styles.
- `[spelling_files]` stores a per-GtkSourceView-language id value: `"off"` or
  a libspelling code. `spelling_language` is the fallback, empty = provider
  default. An untitled buffer uses the `text` entry, so its menu toggle also
  applies to saved `.txt` files. Live: toggling twice on a Markdown file wrote
  `[spelling_files] markdown = "en_US"`.
- The ☰ menu has "Spell Check" (On/Off for the current type) and a scrolled
  language list; the current dictionary is dotted.
- Right-click calls `update_corrections()` at the click position and builds a
  `PopoverMenu` from the adapter's `menu_model()`. The adapter is inserted as
  the `spelling` action group on the view. With no corrections there is no
  popover (the brief only asks for suggestions).

### Crash recovery
- `gt-core/recovery.rs` is plain files: `$XDG_STATE_HOME/gimbal-text/recovery/
  <id>.txt` + `<id>.toml`. Writes are temp+rename; a scan without a sidecar
  still recovers the text; a broken sidecar falls back to defaults.
- Each tab snapshots two seconds after the last change (`timeout_add_local_once`,
  reset on each change). The sidecar holds path, charset, newline, cursor,
  `saved_at`, and `implicit_trailing_newline` (added because the text excludes
  that newline).
- The first window takes every recovered buffer as an unsaved tab with a
  "Recovered unsaved changes." banner. Saving or discarding deletes the
  snapshot; closing the window/logging out does not, so the next start restores
  it. A single unsaved tab still asks Save / Discard / Cancel on close.

### Status and chrome
- The bottom `gl-status` bar is now always visible: language · charset · line
  ending on the left, Vim command text in the middle, `Ln n, Col n` on the
  right. It updates on tab switch and cursor moves.
- A lightweight banner (Revealer + `gl-banner`) sits above the editor; notices
  are per tab, so switching tabs shows the right one.
- New CSS: `gl-field`, `gl-field-toggle`, `gl-search`, `gl-search-error`,
  `gl-banner`, `gl-banner-button`; every colour is a theme role or a function
  of one.

### M1b carry-over
- **`def:` styles** now mapped (all derived from the theme in `scheme.rs`):
  - preprocessor / statement → keyword (accent, bold)
  - builtin → function
  - identifier / operator → foreground
  - special-char / special-constant → constant
  - Markdown emphasis (italic), strong-emphasis (bold), link-text (accent),
    link-destination / inline-code / monospace (string), list-marker (accent,
    bold), blockquote-marker (comment)
  - `search-match` was added as accent-bg at 0.30 for the find context.
- Ids checked against the **installed** specs (they live in the library's
  GResource, not as `.lang` files on this host; extracted with
  `gresource extract` from `/usr/lib/x86_64-linux-gnu/libgtksourceview-5.so.0`):
  - def: `def:comment def:constant def:error def:identifier def:net-address
    def:number def:special-constant def:statement`
  - Rust: `boolean character c-like-comment comment error identifier keyword
    line-continue number preprocessor special-char string type`
  - Nix: `boolean builtin c-like-close-comment-outside-comment
    c-like-comment-multiline decimal escape float keyword net-address operator
    shell-like-comment special-char special-constant statement string
    underlined`
  - Markdown: `constant emphasis heading inline-code link-destination
    link-symbol link-text list-marker note preformatted-section preprocessor
    shebang special-char strong-emphasis thematic-break`
  - TOML: `boolean comment constant decimal error floating-point keyword
    line-continue special-char string type`
  - Python: `base-n-integer boolean builtin character complex decimal
    floating-point function identifier keyword line-continue operator
    preprocessor shebang shell-like-comment special-char special-constant
    string type`
  - Shell: `always-match base-n-integer comment decimal escape function
    hexadecimal in-comment keyword line-continue octal preprocessor shebang
    shell-like-comment special-char statement string type`
  - Not mapped because the brief did not list them: `def:net-address`,
    `def:underlined`, `def:note`, `def:preformatted-section`,
    `def:thematic-break`, `def:link-symbol`, `def:shebang`, `def:escape`.
    They inherit the text style.
- **Gutter:** the old rule selected `.gl-editor > gutter`, which never matches.
  The real path is `textview.gl-editor > border.left > gutter` and
  `textview.gl-editor > border.right > gutter` (the library's own CSS uses
  `textview border.left gutter`). CSS now clears the background on the
  textview, its `text`, both `border.*` nodes, both gutters, and the
  scroller/viewport. Live visual confirmation is still listed below.
- **theme.rs:** second line is now
  `// Copied from gimbal-files 7a56702 crates/fm-ui/src/look/theme.rs (modified: reload callback, noctalia_path)`.

## Decisions and deviations worth review

1. **`deny.toml` changed outside the brief's Output list.** `libspelling`
   directly wraps gtk4 and sourceview5, so the existing "only gt-ui may use
   GTK/GtkSourceView" wrapper lists would fail `cargo deny`. I added
   `libspelling` / `libspelling-sys` to those four wrapper lists. Nothing else
   in `deny.toml` changed. This is the only file outside the Output list.
2. **Dependencies:** `libspelling =0.5.0`, `libspelling-sys =0.5.0` (MIT;
   system requires libspelling-1 ≥ 0.1, host has 0.4.9) and
   `ec4rs =1.2.0` (Apache-2.0, pure Rust, no dependencies, `#![deny(unsafe_code)]`;
   2.0 is still an RC). `Cargo.lock` carries exactly these three additions.
3. **`State` now owns strong `Rc<EditorWindow>`s, not `Weak`.** The live run
   proved that M1b's window was dropped after `activate()`, so every command
   logged "no active window" even though the GTK window stayed on screen.
   Commands now work. This is a deliberate process-lifetime cycle
   (`State` ↔ windows); closed windows are filtered by `is_visible()`.
4. **`GtkSourceFileLoader` and `GtkSourceFileSaver` keep borrowed pointers to
   their `GtkSourceFile`.** `load_future`/`save_future` defer the C call until
   the future is polled, so the `GtkSourceFile` must be moved into the async
   block. Without that, the loader returns `G_IO_ERROR_INVALID_ARGUMENT
   ("Invalid argument")`, and the saver returns `FALSE` with no error — which
   the gtk-rs wrapper reports as `Ok(())`, silently writing nothing. Both are
   held now (`source_file`, `keep_source`).
5. **The buffer is normalised to LF and the real final newline is read from
   disk.** FileLoader keeps `\r\n` in the buffer, and its implicit-newline
   property defaults to true (which adds a newline). The normalisation and
   `format::file_has_final_newline` are what make "kept as found" true; the
   live matrix is above.
6. **Saving through `FileSaver`/`g_file_replace_async`** is the atomic
   temp+rename path; the mode test kept `0640`. `gtk_source_file_saver.c` also
   uses `g_file_replace_async` (observed in the installed library's strings).
7. **Reopen with encoding is `glib::convert`**, not FileLoader: the wrapper has
   no `set_candidate_encodings`, and FileLoader's candidates are heuristic.
   The manual path normalises newlines and sets `implicit_trailing_newline`
   from the bytes.
8. **`.editorconfig` charset affects saving, not loading.** The file was
   already decoded by detection; re-decoding on every open would need a
   second load. `utf-8-bom` currently saves as plain UTF-8, because GtkSourceFileSaver
   has no BOM flag.
9. **Trimming/final-newline uses `set_text`**, which clears the buffer's undo
   history. It only happens when a rule actually changes the text. A per-line
   delete loop would keep undo, but is noisier and slower; left for review.
10. **Search preferences are per window and not persisted.** The brief did not
    ask for persistence; the toggles are still commands.
11. **Close dialog:** `tab.close-discard` and `tab.save-and-close` exist as
    commands, but the `adw::AlertDialog` responses call the window methods
    directly. The dialog is a confirmation of the close, not a menu action;
    this keeps the captured tab pointer correct if the active index moved.
12. **Recovery snapshots are whole-buffer rewrites** every two seconds after
    the last edit (no diffs). Fine at M1 sizes; a huge buffer rewrites itself
    repeatedly.
13. The `Gdk-WARNING ... org.freedesktop.portal.Inhibit` line is environmental
    (the portal has no Inhibit interface), not this code.
14. **Vim mode and the new shortcuts:** Ctrl+H (replace) and Ctrl+G /
    Ctrl+Shift+G (next/previous match) are app accelerators, so they can win
    over Vim's own keys, like M1b's Ctrl+W and Ctrl+I. A user can rebind them
    in `[shortcuts]`; the M1b note set is updated by this paragraph.

## Live checks performed (scratch XDG dirs under `/tmp`, SIGTERM by PID)

- Startup with one recovery snapshot: "found 1 unsaved buffer(s)", tab opened,
  "recovered a buffer", scheme regenerated; no warnings from the new code.
- Save of the recovered buffer: file written, recovery folder empty.
- External change to an unmodified file: monitor reload; a later save
  preserved the file's one final newline.
- Newline matrix (all passed): LF+final, CRLF+final, LF without final, CR
  without final, empty, editorconfig LF+trim+no-final, editorconfig
  `insert_final_newline = true`, editorconfig trim-only keeping CRLF.
- `.editorconfig` `charset = latin1`: `café` written as `63 61 66 e9 0a`.
- Mode `0640` preserved through a save.
- Find commands and all three toggles ran without a panic; spell toggled off
  and on for Markdown, wrote `[spelling_files] markdown = "en_US"`.
- Delete → "deleted on disk"; dismiss; recreate → reload; save wrote the new
  content.
- Window lifetime bug reproduced and fixed (commands went from "no active
  window" to saving).

## Still needs a live check by Claude or Kyle

- Visual: gutter is as see-through as the text (the node paths above), the
  find bar's `gl-field` look, the banner, the always-on status bar, the new
  `def:` colours in Rust/Nix/Markdown/TOML/Python/shell, and the `search-match`
  highlight.
- The portal Open/Save dialogs; Recent Files rows; Ctrl+O/S/Shift+S.
- Type in Find: match count, Enter/Shift+Enter, regex error, Replace and
  Replace All; the toggles' visual state.
- Spell: squiggle on Misspelled words in text/Markdown and in code comments;
  right-click suggestions, Ignore, Add to dictionary; the language list and
  per-file persistence.
- Close a single unsaved tab: Save / Discard / Cancel. Log out with unsaved
  tabs: no prompt, next launch recovers.
- The 2-second recovery debounce by actually typing (the store itself is
  unit-tested; the live runs used hand-written snapshots).
- Reopen with Encoding on a Latin-1/UTF-16 file; switch line endings and save.
- A large file and a non-UTF-8 file through `FileLoader`.

## API citations

- `sourceview5-0.11.3:src/file_loader.rs:105` — `load_future` (deferred C call).
- `sourceview5-0.11.3:src/auto/file_saver.rs:37` — `with_target`;
  `:133` `set_encoding`; `:152` `set_newline_type`;
  `src/file_saver.rs:109` — `save_future`.
- `sourceview5-0.11.3:src/auto/search_context.rs:25` — `new`; `:158` `forward`;
  `:47` `backward`; `:345` `replace`; `:319` `occurrences_count`;
  `:326` `regex_error`.
- `sourceview5-0.11.3:src/auto/search_settings.rs:183`–`:240` — the five
  settings setters.
- `libspelling-0.5.0:src/auto/text_buffer_adapter.rs:25` — `new`; `:86`
  `menu_model`; `:124` `set_enabled`; `:135` `set_language`; `:145`
  `update_corrections`.
- `libspelling-0.5.0:src/auto/checker.rs:26` — `Checker::new`.
- `gtk4-0.11.5:src/auto/file_dialog.rs:100` — `open`; `:410` `save`.
- `gtk4-0.11.5:src/auto/recent_manager.rs:60` — `add_item`; `:71` `items`.
- `gio-0.22.10:src/auto/file.rs:1153` — `monitor_file`;
  `src/auto/file_monitor.rs:74` — `connect_changed`.
- `glib-0.22.11:src/convert.rs:57` — `convert` (manual encoding reopen).
- `ec4rs-1.2.0:src/lib.rs:60` — `properties_of`;
  `src/properties.rs:79` `get`; `:189` `use_fallbacks`.
- `/usr/share/gir-1.0/GtkSource-5.gir:1749` — `implicit-trailing-newline`
  defaults to TRUE and how FileLoader/FileSaver treat it.
- `/usr/share/gir-1.0/Gio-2.0.gir:53065` — `g_file_replace` writes a temp and
  atomically renames on local files.
- GtkSourceView 5.18 sources (read for the exact guards):
  `gtksourcefileloader.c` returns `G_IO_ERROR_INVALID_ARGUMENT` when
  `source_buffer`/`file`/`location` is NULL; `gtksourcefilesaver.c` returns
  `FALSE` with no error for the same case, and uses
  `g_file_replace_async`.

## r1 — keep undo on save, free closed windows

Date: 2026-11-30. Base: M1c's uncommitted working tree; the repo is still
`6f22b9e`. No git command was run. `scripts/check.sh` prints `all checks
passed`. `cargo test --workspace` is **119 passed** (63 `gt-core`, 56 `gt-ui`,
0 ignored), up from 111.

This section supersedes M1c decisions 3 (closed windows filtered by
`is_visible()`) and 9 (`set_text` on the save path).

### R1 — saving keeps undo history and scroll position

- **[read]** `gt_core::format::prepare_for_save` now returns `Vec<Edit>`:
  `Edit::Delete { offset, chars }` or `Edit::Insert { offset, text }`. Offsets
  count **characters**, the unit `GtkTextBuffer` uses, so the window never
  converts byte positions. An empty `Vec` means the buffer already matches.
  The old whole-string helpers (`trim_trailing_whitespace`,
  `ensure_final_newline`) are gone; their cases moved to the edit tests.
- **[read]** The window applies the edits **backwards** with `iter_at_offset`,
  `TextIter::forward_chars`, `TextBuffer::delete` and `TextBuffer::insert`,
  all inside one `begin_user_action` / `end_user_action`. `set_text` is no
  longer used on the save path. Applying backwards keeps every character
  offset valid against the text the user started the save with.
- **[read]** A save no longer copies the implicit-newline flag around a
  replacement (there is no replacement). The existing rule remains: when
  `insert_final_newline` is `Some`, the edit makes the ending explicit and the
  window sets `implicit_trailing_newline(false)`, so the saver writes it once.
- **[read]** `cursor_after_edits` is the pure cursor rule: a cursor inside
  removed whitespace clamps to the deletion start, a cursor after removed text
  shifts back, and a cursor at the final-newline insertion point stays before
  the inserted newline. The window calls `place_cursor` only when GTK's mark
  adjustment ended somewhere else. No `scroll_to_iter` / `scroll_to_mark` is
  called, so the viewport is untouched.
- **Unit tests** (`crates/gt-core/src/format.rs`), all apply the edits to a
  `String` through `apply_edits` and compare:
  - `a_save_only_changes_text_when_a_rule_asks_for_it` — the old `prepare_for_save` cases;
  - `a_save_describes_no_edits_when_nothing_changes` — `Vec::is_empty`, not a changed string;
  - `trimming_describes_the_spaces_and_tabs_before_each_ending` — LF, CRLF, lone CR, whitespace-only lines, no final newline;
  - `a_last_line_of_only_whitespace_is_trimmed`;
  - `the_final_newline_is_one_insert_or_delete_edit` — add, keep, remove one, remove several;
  - `trim_and_final_newline_edits_combine_in_one_save` — adjacent trim and newline edits, including CRLF;
  - `offsets_count_characters_not_bytes` — `"héllo  \nwörld\t\n"`, first edit is `offset: 5, chars: 2`;
  - `the_cursor_stays_out_of_removed_whitespace_and_keeps_its_place`.
- **[read]** Why this keeps undo: `gtk_text_buffer_set_text` begins an
  *irreversible* action (`gtk-4.22.4:gtk/gtktextbuffer.c:1232`, then deletes
  the whole buffer at `:1239`). `delete`/`insert` stay in the history, and one
  `begin_user_action` … `end_user_action` pair groups them into one step;
  GtkTextBuffer itself uses the same pattern (`:2182`–`:2281`).
- **Live check left to Claude:** with `trim_trailing_whitespace = true`, add
  trailing spaces on a middle line and on the last line, save, then one
  Ctrl+Z must bring the spaces back and earlier undo must still work. Also:
  the view must not jump; `insert_final_newline = true/false` must make one
  undo step; a save with nothing to trim must leave no undo step.

### R2 — closed windows leave `State.windows`

- **[read]** `EditorWindow::new` connects the window's `destroy` signal; the
  handler holds only `Weak<State>` and calls `State::unregister_window`, which
  removes the matching strong `Rc<EditorWindow>` and logs
  `window: closed (N open)`.
- **[read] Chose `destroy`, not `close-request`:** r1's only unsaved handling
  is per tab (`confirm_close` before `close_tab_now`), and the last-tab path
  calls `window.close()`. There is no window-level prompt that can still
  cancel; `destroy` runs exactly once the window is certainly going away, and
  it would still be correct if a window-level prompt were added later because
  a cancelled `close-request` never emits `destroy`. [inferred] Recovery
  snapshots are deliberately not deleted on window close, so removing the
  window object does not lose recovered text.
- **[read]** Dropped `window_list()`'s `is_visible()` filter. Every entry is
  now removed at `destroy`, and the app never hides a window without
  destroying it; the filter has no remaining job. `active_window()` still
  prefers the active window and falls back to the last one.
- **[read]** The add/remove rule is the pure `forget_where` helper in
  `app.rs`; tests `forgetting_a_window_removes_only_that_one`,
  `forgetting_a_window_twice_is_a_no_op`, and
  `forgetting_the_last_window_leaves_an_empty_list`.
- **Live check left to Claude:** open two windows, close one, run a command
  in the other; the log must say `window: closed (1 open)`, then
  `(0 open)` after the last one. The object being freed is not directly
  measurable from outside; the log and the removal test are the evidence.

### R3 — `deny.toml`

- **[read]** Added `libspelling` with `wrappers = ["gt-ui"]` and
  `libspelling-sys` with `wrappers = ["libspelling"]`, the same shape as the
  GtkSourceView rules. Only `gt-ui` may depend on them directly.
- **[observed]** `cargo deny check` ends `advisories ok, bans ok, licenses ok,
  sources ok`. Its three `license-not-encountered` warnings and the duplicate
  `system-deps` warning are unchanged and non-fatal.

### API citations for r1

- `gtk4-0.11.5:src/auto/text_buffer.rs:156` — `begin_user_action`; `:277`
  `end_user_action`; `:211` `delete`; `:444` `iter_at_offset`; `:575`
  `insert`; `:865` `cursor_position`; `:732` `place_cursor`.
- `gtk4-0.11.5:src/auto/text_iter.rs:303` — `forward_chars`.
- `gtk-4.22.4:gtk/gtktextbuffer.c:1232` — `set_text` begins an irreversible
  action; `:2182`/`:2281` — the library groups edits with
  `begin_user_action`/`end_user_action`.
- `/usr/share/gir-1.0/GtkSource-5.gir:1744` — an implicit trailing newline is
  not inserted into the buffer and FileSaver adds it on write.
- `gtk-4.22.4:gtk/gtktextview.c:9092` — `mark-set` handler only resets the IM
  context and accessibility state; `place_cursor` does not scroll.
