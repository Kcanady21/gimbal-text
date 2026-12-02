# M4e — the rest of the editor with several cursors

Date: 2026-12-02. Base: `main` at `5e6d325`, as the brief says.
**Written by Claude** (Kyle: "Build M4e yourself"), not by a coding agent, so
no independent review has looked at it yet.

Claims are **[read]** (from this repo, the pinned crate sources, GTK's C
source in `../gimbal-refs/gtk-4.22.4/`, or the brief) unless marked
**[observed]** or **[inferred]**.

## 0. The two problems found in M4d
1. **The plain-text right-click menu.**
   - **The cause:** the window's capture-phase button-3 gesture
     (`spelling_menu`) claimed the press and popped up a `PopoverMenu` built
     from libspelling's model alone. That replaced GtkTextView's menu in
     every spell-checked document.
   - **It also moved the cursor** to the click first, so even a selection
     lost Copy.
   - **The fix:**
     - the spelling model is GtkTextView's `extra-menu` (`set_extra_menu`,
       set and cleared with the adapter), as libspelling intends;
     - the gesture no longer claims, so GtkTextView shows its own menu with
       the spelling section added;
     - it moves the cursor only for a click outside every selection, with a
       single cursor.
   - **[observed]** in Broadway: a `.txt` file's menu now has Cut, Copy,
     Paste, Delete, Undo, Redo, Select All, Insert Emoji, then Check Spelling
     and Languages.
   - **A test** checks that the extra menu is the adapter's model.
2. **Copy and Cut greyed in a block.**
   - **The cause:** GtkTextView enables `clipboard.copy`/`clipboard.cut` from
     the primary's own selection when it pops the menu up
     (`gtktextview.c:9317-9342`, called at `:9442`).
   - **The fix:** an idle after the right-click press calls
     `GimbalView::enable_clipboard_actions_for_extras`. With extras and any
     selected cursor, it enables Copy, and Cut when the view is editable
     (`gtk4-0.11.5:src/auto/widget.rs:71`, `action_set_enabled`). The menu
     items follow their actions' enabled state, so the open menu updates.
   - **The other option rejected:** moving the primary to a non-empty row.
     It would put the status bar and the scroll target on another line than
     the block's head.
   - **Tested:** the helper returns true in that case, false for a column of
     carets and for one cursor, and the action then copies the rows.
   - **[observed]** Activating a disabled action through
     `activate_action` still runs it, so the test can't see "disabled". The
     greyed state is for Kyle's hand test.

## 1. Completion
- **`accept_completion`** runs the item inside `GimbalView::without_replay`,
  so the replay recorder stays out. It then gives the main edit to every
  extra with `apply_completion_at_extras`, in the same user action, so it is
  one undo step.
  - **At each extra:** the primary's typed prefix (`main_start..cursor`) and
    any text after it (`cursor..main_end`) are replaced where that exact
    text is there; elsewhere the text is inserted at the cursor
    (`gt_core::cursors::completion_span`). The count without the prefix is
    logged.
  - **Additional edits** (auto-imports) are applied once.
  - Because this doesn't depend on a key, it also covers accepting with the
    mouse.
- **A snippet item with extras** collapses to the primary first (logged).
- **Word completions** (GtkSourceView's words provider) go through the
  recorder.
  - A delete that ends at the cursor while an insert key is handled is now
    `DeleteBeforeText(typed)`. At an extra it deletes the same text before
    the caret only if it is there.
  - Before, every such delete was treated as overwrite mode's delete-after,
    so an accepted word made garbage at the extras.
- **Tests:**
  - three cursors with an import edit;
  - a mismatched prefix;
  - one undo;
  - a snippet item;
  - the word path.

## 2. Snippets typed by trigger + Tab
`GimbalView` overrides `ViewImpl::push_snippet`
(`sourceview5-0.11.3:src/subclass/view.rs:33`). Every expansion, by trigger or
by a completion, goes through it, so the extras collapse first (logged). It
is tested through `View::push_snippet`.
- `move_lines` and `move_words` are overridden the same way. They move the
  primary's lines or words only, and Mango takes their Alt keys anyway.

## 3. Return keeps each line's own indent
- **`KeyEdit::Insert` has a `newline` flag,** set for Return.
- **The recorder** turns the primary's `"\n"` (with or without the indent in
  the same insert) into `PendingEdit::Newline`, and drops the indenter's
  separate whitespace insert that follows.
- **At each extra,** `Newline` inserts `"\n"` plus that extra's own line's
  leading whitespace (`gt_core::cursors::line_indent`) when auto-indent is
  on. That is what GtkSourceView's default indenter does for the primary.
  - **Why not the indenter itself:** `Indenter::indent` isn't bound in
    `sourceview5-0.11.3` (`src/auto/indenter.rs:24`, commented out as
    unimplemented), and the app never sets a custom indenter.
- **Tests:** four spaces, a tab and column 0; auto-indent off; one undo.
- **[observed]** in Broadway: Return at the ends of `    one`, `\ttwo` and
  `three` gave new lines with four spaces, a tab and nothing.

## 4. Bracket pairs
Nothing to do. Gimbal Text doesn't close brackets, and GtkSourceView 5 doesn't
either. Bracket matching follows the primary.

## 5. Language-server edits
- **Rename and code actions:**
  - the workspace-edit path calls `after_external_edit` after applying a
    tab's edits;
  - the marks moved with the edits, so cursors that met merge;
  - a caret inside a renamed name ends up after the new name (right
    gravity).
- **Format Document and format on save** collapse when the request is
  sent, and again when the reply applies (cursors added in between).
- **The test (`code_actions/tests.rs`):** a rename keeps two extras and moves
  the one inside `add` to after `plus`; formatting collapses.
- **Replace in files** (`apply_replace_edits`) also calls
  `after_external_edit`.

## 6. Find and replace
- **`edit.find-select-all`, Alt+Return** (free in both Mango configs, and
  M4a's guard passes):
  - a selection on every match by the find bar's options;
  - the primary is the first match at or after the cursor;
  - the editor gets the focus **first**, because the view puts its saved
    place back when it gains focus (M2c1), which undid the selection in the
    first version of the test. **[observed]**
- **Find next/previous and Replace** collapse first.
- **Replace All was not one undo step:** each `SearchContext::replace` is its
  own user action. It is now wrapped in one, so one undo restores every
  match (tested).
- **[observed]** in Broadway: Ctrl+F, `e`, Alt+Return gave `select all: 6
  cursors` and `· 6 cursors`, and typing `z` replaced all six.

## 7. Vim mode
All the ways to add cursors refuse while Vim mode is on, one test for all:
- Shift+Alt+Up/Down;
- Ctrl+D, Ctrl+Shift+L;
- Ctrl+Shift+B;
- find select-all.

The Shift+Alt and middle drags are denied by `cursors_allowed` (M4d), so GTK
keeps its own clicks.

## 8. Read-only files
- **The paths that write the buffer directly** now all check `is_editable`:
  - the edge delete (`5e6d325`);
  - paste (`paste_at_all_cursors`);
  - cut;
  - `apply_completion_at_extras`;
  - `accept_completion`.
- **Test helpers:** the ones that stand in for GtkTextView's own user edits
  refuse in a read-only view as GtkTextView does.
- **The test:** a completion, the extras' completion, a paste and a Delete in
  a read-only view change nothing, and the cursors stay (for copying).

## 9. Sessions and second views
- **Sessions:** a session saved with extras in two views restores with one
  cursor (sessions save the primary).
- **A second view's extras** move with the first view's typing and never
  replay it.
  - The views share the buffer's insert mark, which the load leaves at the
    end. A test that adds a caret there gets "the primary is already here",
    which is how M2c1's shared insert mark works.

## Checks
- **`scripts/check.sh`** passed twice in a row after the last source edit
  (runs 10 and 11): 387 gt-core and 255 gt-ui (6 ignored). **[observed]**
- **The flaky test:** several earlier runs failed
  `fake_formatting_uses_the_selection_and_the_save_deadline` (M3c).
  **[observed]**
  - It also fails alone on a scratch export of `5e6d325` with its own
    `gt-lsp-fake`: 1 of 6.
  - **Two ways it fails:** no format request is sent at all, or the slow
    format saves `lat` instead of `late`.
  - It is timing-sensitive before M4e and left as a follow-up.
  - **A first base comparison was invalid:** the scratch build had no
    `gt-lsp-fake`, so its fake-server tests returned early. That is why that
    suite took 7 s instead of 17.
- **Other load flakes** seen in slow (25 s) runs:
  `the_fake_server_draws_and_replaces_diagnostics` and the outline settle
  (M4d notes).
- **My new rename/format test** failed once under load. Re-opening `main.rs`
  through `open_path` could hand back a fresh load without the unsaved
  rename; it now switches to the existing tab.

## Broadway run (real keys)
See sections 0, 3 and 6. **[observed]**
- **The word completion popup** showed `printablz` at the primary with 3
  cursors.
- **Accepting from the keyboard** couldn't be driven under Broadway:
  - Return went to the editor (no row selected);
  - Down moved the cursors instead of the popup's selection, with one cursor
    too, so that is Broadway, not M4e.
  - The word path is covered by a test, and the real-desktop check is a hand
    test.

## Needs a hand test
- **On the real desktop:**
  - accept a word and a language-server completion at three cursors
    (keyboard and mouse);
  - the right-click menu in a `.txt` and a `.md` file (spelling section at
    the bottom, Cut/Copy/Paste present);
  - Copy enabled in the menu with a block whose head row is short.
- **A snippet trigger + Tab** with extras (collapses).
- **Rename (F2) with extra cursors** in a real server (rust-analyzer).
- **Alt+Return in the find bar,** through Mango.

## After M4e: the flaky formatting test was a real reload bug
**[observed]** `fake_formatting_uses_the_selection_and_the_save_deadline` (M3c)
failed in about one full-suite run in five, in two ways.

**First mode: no format request was sent.** The new "format not sent" log line
said `loading true`: the tab was loading again when Format ran.

**Second mode: the slow-format save mangled the end of the text.** It wrote
`lat` in one run and `late\n\n` in another. An edit tracer showed no code
path making that edit: it was an async reload streaming into the buffer
while the test typed.

**The cause, the same in both:**
- **The setup:** the test writes `main.rs`, `slow.rs` and `.editorconfig` into
  a project the sidebar already watches, then opens the files.
- **Stale events:** GLib shares one inotify watch per folder, so each new file
  monitor still received Created, Changed and ChangesDoneHint for those
  earlier writes.
- **A reload for nothing:** the handler saw a clean tab and reloaded it.
- **The same after a save:** the "changes done" hint for the tab's own save
  can arrive after the save's 600 ms mute.

The diagnostics test's flake (`the_fake_server_draws_and_replaces_diagnostics`,
"ignored a concurrent load") is the same reload.

**The fix (`window.rs`):**
- each tab records its file's `DiskStamp` (modification time in ns, size)
  when it loads or saves;
- the monitor goes through the pure `monitor_action`: an event for a file
  whose stamp hasn't changed is ignored (logged verbose); otherwise it asks
  (a modified tab) or reloads, as before.

This is a real app fix, not just a test fix: a file opened right after another
program wrote it reloaded for nothing, and a reload running while the user
types could mangle the end of the text.

**Measured:**

| Where | Before | After |
|---|---|---|
| Full suite on a private display | failed 1 in 5 runs | 0 in 10 runs (3–6 stale events ignored per run) |
| The test alone, on Kyle's desktop | failed 4 in 40 runs | — |
| The test alone, on a private display | — | 0 in 60 runs |

The desktop failures also had his typing landing in the test windows.

**Since `28537a0`,** `check.sh` runs the tests on a private display
(`scripts/headless.sh`).

**Tests:** `monitor_action`'s cases, and a UI test that the load records the
stamp and a real change on disk still reloads.

`format_document` now logs why a request isn't sent (no server, not open,
loading, not allowed, or no formatting capability).
