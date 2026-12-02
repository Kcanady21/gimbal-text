# M4c — multiple cursors, complete

Date: 2026-12-02. Base: `main` at `179cbf9` (M4b), as the brief says.
**Written by Claude** (Kyle: "you can actually try this one yourself"), not by
a coding agent, so no independent review has looked at it yet.

Claims are **[read]** (from this repo, the pinned crate sources, GTK's C
source in `../gimbal-refs/gtk-4.22.4/`, or the brief) unless marked
**[observed]** or **[inferred]**.

## What landed

### 0. The Mango fixture
- `crates/gt-core/tests/fixtures/mango/config.conf` is gimbal-nix `e27f853`'s
  `desktop/mango/config.conf` byte for byte, after a new four-line origin
  header. Kyle's change: `CTRL,btn_middle` maximizes, so a plain middle click
  reaches apps. **[observed]** (`diff` of the body against
  `git show e27f853:desktop/mango/config.conf`: identical)
- `desktop_keys::ORIGIN` names `e27f8534…`, and `MOUSE_BINDS` has
  `("<Control>", "btn_middle", …)`. `the_built_in_table_is_the_fixture_at_that_commit`
  and `no_default_shortcut_is_a_mango_bind` pass. **[observed]**

### 1. Every movement key moves every cursor
- **How:** `GimbalView` connects GtkTextView's `move-cursor` keybinding signal
  (`gtktextview.c:1262`, `gtk4-0.11.5:src/auto/text_view.rs:1504`).
  - The handler runs before the class handler (RUN_LAST), so the extras move
    by the same step GTK is about to apply to the primary.
  - An `after` handler (`connect_local("move-cursor", true, …)`) merges once the
    primary has moved.
  - Keys are never decoded by hand. `key_plan` no longer collapses on movement
    (the `CollapseThenProceed` action is gone).
- **Each step copies `gtk_text_view_move_cursor` (`gtktextview.c:6602-6830`):**

  | Step | Keys | At each extra |
  |---|---|---|
  | `LogicalPositions`, `VisualPositions` | Left/Right | one position; without Shift a selection collapses to its end in the direction of travel and stops there |
  | `Words` | Ctrl+Left/Right | `forward_visible_word_ends` / `backward_visible_word_starts`, falling back to the line's end/start as GTK does |
  | `DisplayLines` | Up/Down | the display-line functions GTK uses (`gtktextview.c:10163-10258`), then the goal x kept per extra; can't move → line start (Up) / end (Down) |
  | `DisplayLineEnds` | Home/End | `forward_display_line_end` / `backward_display_line_start` |
  | `Paragraphs`, `ParagraphEnds` | Ctrl+Up/Down | GTK's own iterator steps |
  | `Pages`, `HorizontalPages`, `BufferEnds` | PageUp/Down, Ctrl+Home/End | collapse first, then GTK moves the primary (VS Code) |

- **Shift** extends each extra from its own anchor.
- **The goal x for Up/Down:** GTK moves an iterator to x with the private
  `gtk_text_layout_move_iter_to_x`. Looking up by (x, y) with
  `iter_at_location` failed in the UI tests: for a line the layout hasn't
  measured yet, `iter_location` reports y 0, so the lookup landed on another
  line. **[observed]** (a debug print showed the iterator at the start of
  line 5 reporting `y: 0`)
  - The fix asks only for x positions, which the layout computes on demand,
    with a binary search along the target display line (x only grows in
    left-to-right text).
  - Past the text it stops at the line's end (Kyle's "stop at line ends").
  - **[inferred]** right-to-left text would need the other order; the editor
    doesn't handle RTL elsewhere either.
- **Smart Home/End:** it is `Disabled` (GtkSourceView's default, and the app
  never sets it), so Home/End need no GtkSourceView step. A test asserts it.
  **[observed]**

### 2. Shift+Alt+Up/Down keep a goal column
- `CursorSet::line_caret_at(…, goal)` returns the column it used.
- The view keeps it for the run, and clears it on collapse, on any movement
  and after an edit.
- From 2:7 across a 4-character line, the next cursor lands at 4:7. A unit
  test and a UI test cover it.

### 3. Ctrl+D and Ctrl+Shift+L
- **The pure part (`gt-core`):** `word_at`, `find_matches`, `next_match`.
  - Word characters are letters, digits and `_`.
  - Matching is case-sensitive.
  - A whole-word match has no word character on either side.
  - `find_matches` counts characters in one pass over the byte matches.
- **`editor.add-next-match` (Ctrl+D):**
  - an empty primary selects the word under or just before it;
  - after that, each press adds the next match after the most recently added
    cursor, wrapping past the end of the file;
  - matching is whole-word while the primary is still exactly the word Ctrl+D
    selected, and plain substring for a selection made by hand;
  - "no more matches" is logged.
- **`editor.add-all-matches` (Ctrl+Shift+L):** every match, by the same rules,
  added in one batch with one merge.
- **A change to the merge rule:** two selections that only **touch** now stay
  separate (`selections_conflict`: an overlap, or touching with a caret
  involved).
  - Ctrl+Shift+L on `ab` in `abab` gives two cursors, as in VS Code. M4b's
    "touching merges" would have swallowed the second.
  - A caret at a selection's edge, and two carets on one offset, still merge.
  - The model and the view's marks use the same function.
- **The binding check:** `the_view_binds_none_of_the_m4c_keys_and_smart_home_is_off`
  walks the view's shortcut controllers, which hold GtkTextView's and
  GtkSourceView's class bindings. A probe listed 131 of them. None is
  `<Control>d`, `<Control>u` or `<Shift><Control>l`. **[observed]**
  - GtkSourceView 5.18's own extras are Alt+Up/Down and Alt+Left/Right
    (move-lines and move-words), Ctrl+Shift+A/X (change-number), Ctrl+% and
    Ctrl+Space.
  - M4a's desktop-keys test passes with the new defaults. **[observed]**

### 4. Removing a cursor
- **Ctrl+U** (`editor.remove-last-cursor`) pops the most recently added extra.
  The extras are kept in the order they were added, and merging keeps it.
- **Shift+Alt+click** inside a selected extra removes it.

### 5. Copy, cut and paste
- **Copy:** `copy-clipboard`, `cut-clipboard` and `paste-clipboard`
  (`gtktextview.c:1415-1458`) are handled only while there are extras, and
  the default is stopped only when the handler did the work.
  - Copy joins every non-empty selection in document order with `\n`
    (`copy_text`).
  - With no selection anywhere, GTK's own copy runs.
- **Cut** is the copy plus one deletion per selection, in one user action.
- **Paste** reads the clipboard asynchronously, then does every edit inside
  one `begin_user_action`/`end_user_action` in the callback, so it is one undo
  step.
  - `paste_pieces` gives one line per cursor when the line count (ignoring
    one trailing newline, CRLF too) equals the cursor count, and the whole
    text at each otherwise.
- **Middle click** (now delivered by Mango) collapses the extras before
  GtkTextView pastes the primary selection at the click.
- **The tests never touch the desktop clipboard:** they run on the shell's
  display, which is Kyle's session. Copy and paste go through the real
  signals into a `#[cfg(test)]` slot on the view.

### 6. The status bar
- It reads `Ln 3, Col 5 · 4 cursors` while there are extras
  (`cursor_status`), updated through `GimbalView::set_on_change` on add,
  remove, merge and collapse.
- **The count is the mark count** (`cursor_count`), not a rebuilt
  `CursorSet`. **[observed]** The first version rebuilt it, and since GTK
  notifies `cursor-position` on every replayed insert, typing at 1,000 cursors
  took **2.8 s**.
- Two fixes:
  - `CursorSet::with_extras` sorts once instead of on every add;
  - the status bar reads the merged marks directly.

### 7. Drawing
- Only extras whose range meets the visible lines (`visible_rect`,
  `line_at_y`) are drawn.
- The caret width is worked out once per frame and passed to the selection
  rectangles.
- The extras' selections are drawn while the view is unfocused. Their carets
  are hidden then, as GTK hides the primary's.
- The carets stay steady (M4 default).

## Measurements
Release, `cargo test --release -p gt-ui measure_multiple_cursors -- --ignored
--nocapture`, 10,000-line file. **[observed]**

| What | Result | Target | M4b |
|---|---|---|---|
| type, 100 cursors | 0.83 ms | < 16 ms | 0.78 ms |
| type, 1,000 cursors | 7.38 ms | < 50 ms | 8.00 ms |
| Backspace, 1,000 cursors | 9.27 ms | < 50 ms | 12.58 ms |
| Right, 1,000 cursors | 2.83 ms | < 16 ms | (collapsed) |
| Down, 1,000 cursors | 11.63 ms | < 16 ms | (collapsed) |
| carets drawn, 1,000 on lines 1–1,000 | 65 µs/frame | — | 8.80 ms |
| carets drawn, 1,000 spread over the file | 78 µs/frame | < 1 ms | — |
| Ctrl+Shift+L, 5,000 whole-word matches | 8.2 ms | < 100 ms | — |

## Checks
- **`scripts/check.sh`** passed twice in a row after the last source edit:
  373 gt-core, 229 gt-ui (6 ignored), 12 gt-save-root, 5 gt-lsp-fake.
  **[observed]**
- **One earlier run** failed `split_commands_scroll_the_focused_tile_into_view`
  ("split did not settle"). That's the load-sensitive test from M4a's review.
  **[observed]**
  - Right after, it failed 3 of 5 alone.
  - Then 5 of 5 passed on a scratch export of `179cbf9`, and 5 of 5 on this
    tree, followed by the two clean full runs above.
  - **[inferred]** The test opens a real window on the session's Mango, and
    its tiling at that moment decides whether the columns settle. M4c's code
    runs only with extra cursors, and this test has none.
- **New tests:**
  - **gt-core:**
    - goal column;
    - `word_at`;
    - `find_matches` (case, whole word, multi-byte, `_`);
    - `next_match` (taken, wrap, carets);
    - `copy_text`;
    - `paste_pieces`;
    - adjacent selections;
    - `with_extras`;
    - movement never arming.
  - **gt-ui (`window/cursor_tests.rs`, through the signals):**
    - Left/Right and Shift+Right;
    - Ctrl+Right;
    - Up/Down goal across short lines;
    - Home/End;
    - PageDown and Ctrl+Home collapse;
    - merge under movement;
    - Shift+Alt+Down goal;
    - Ctrl+D (word, whole word, typing);
    - Ctrl+D from a selection with wrap;
    - Ctrl+Shift+L with the status bar and Ctrl+U;
    - adjacent matches;
    - Ctrl+U order;
    - Shift+Alt+click inside a selection;
    - copy/cut/undo;
    - paste spread/whole/undo;
    - paste over selections;
    - the binding check.

## The Broadway run (real keys from the browser)
The repo's debug build ran plainly with scratch XDG folders under
`/tmp/gimbal-text-m4c`, and was stopped by PID. The scratch file had `foo` on
lines 2–5. **[observed]**

1. **Click in `foo`, then Ctrl+D ×3:**
   - `selected the word at 20..23`, then matches at 43..46 and 66..69;
   - the status bar read `Ln 2, Col 12 · 3 cursors`;
   - the extras' selections are drawn in the theme's selection colour.
2. **Ctrl+Shift+L:** the fourth `foo` (`3 extras`), and `4 cursors`.
3. **Shift+Right ×2:** every selection grew by two characters.
4. **Copy, End, Paste:**
   - **Ctrl+C and Ctrl+V never reached the page,** because the browser keeps
     them for its own clipboard. The editor's context menu emits the same
     signals.
   - Copy gave `copied 4 selection(s) as 4 line(s)`. End moved all four to
     their line ends. Paste gave `pasted at 4 cursors (one line each)`: each
     line got its own `let … = foo …` text.
5. **Ctrl+U:** the newest cursor (line 5) went, and the status bar read
   `3 cursors`.
6. **`z`:** a `z` at the three remaining cursors.
7. **Ctrl+Z:** all three `z`s went in one step, and the extras collapsed.
8. **No GTK criticals** in the log.

## Needs a hand test
- **On the real desktop:**
  - Ctrl+C / Ctrl+X / Ctrl+V with several selections (Broadway can't send
    them);
  - a plain middle click pastes the primary selection at the click, and
    collapses extras first;
  - Ctrl+middle-click maximizes.
- **Up/Down with word wrap on,** across wrapped lines, and with a
  proportional font set in Settings.
- **Ctrl+D and Ctrl+Shift+L on a large file,** including the scroll to each
  new match.
- **The extras' selections and carets by eye:** light and dark, 100 % and
  200 %, unfocused (selections stay, carets go).
- **The status bar count** in a split, following the focused pane.

## Left for later
- **Per-line auto-indent** and bracket pairs at every cursor (M4e, per the
  plan).
- **Copy with no selection at any cursor** keeps GTK's behaviour (nothing
  copied). VS Code copies whole lines; that could come later.
- **Right-to-left text** in Up/Down's goal x.
