# M4d — block (column) selection

Date: 2026-12-02. Base: `main` at `d0bcd01` (M4c), as the brief says.
**Written by Claude** (Kyle: "Build M4d yourself"), not by a coding agent, so
no independent review has looked at it yet.

Claims are **[read]** (from this repo, the pinned crate sources, GTK's C
source in `../gimbal-refs/gtk-4.22.4/`, or the brief) unless marked
**[observed]** or **[inferred]**.

## What landed

### 1. The model (`gt-core/src/cursors.rs`, pure)
- **`BlockPoint { line, column }`** is a corner in display columns (tabs to
  the tab width, combining marks taking no column).
- **`block_selections(text, anchor, head, tab_width)`** gives one selection
  per line, top to bottom:
  - from the left column to the right, each stopping at its line's end, with
    no padding;
  - a line shorter than the left column gets a caret at its end;
  - each selection points anchor → head;
  - it also returns the head row's index, which becomes the primary.
- **Line starts are computed once,** so a block of 1,000 rows is one pass
  over the text.
- **A column inside a tab** sits at the tab's left edge, M4b's
  `offset_at_column` rule. So the row on a tab line starts at column 0 when
  the block's left edge falls inside the tab, and the selection's left edge
  looks ragged there. **[observed]** in the nested run. Selecting part of a
  tab isn't possible without splitting it into spaces, which Kyle ruled out
  (no padding).
- **A fix on the way:** `offset_at_column` could stop between a character
  and the combining marks after it (`e` + U+0301). A block edge there, or
  M4b's Shift+Alt+Up/Down, would then split the character. It now steps
  past them, with a test for each.
- **Also new:**
  - `block_point_at`, `block_point_offset`, `line_end_column`,
    `widest_line_end` and `line_count`;
  - `copy_rows`, the block copy that keeps empty rows;
  - `block_paste_plan`;
  - the click/drag decision: `block_gesture`, `passed_drag_threshold` (GTK's
    `gtk_drag_check_threshold_double` rule: more than the threshold on
    either axis) and `block_release`.

### 2. Block mode in the view
- **The toggle:** `editor.toggle-block-mode`, Ctrl+Shift+B.
  - **It's free:** it isn't in the app's defaults or M4a's Mango table (the
    test passes), and the view binds nothing on it. **[observed]** with the
    M4c probe: only `<Shift><Control>BackSpace`, no `b`.
  - Vim mode refuses it, and turning Vim on turns block mode off.
- **The state:** the view keeps `block: Option<(anchor, head)>`. The head
  keeps its column on a short line, so moving back onto a long line restores
  the width (tested).
- **`set_block`:**
  - puts the primary on the head row (`select_range`) and the other rows in
    the extras;
  - `set_extras` moves the marks that exist and creates or deletes only the
    difference, so growing a block one row at a time doesn't recreate a
    thousand marks.
- **Growing:** `move-cursor` with `extend_selection` in block mode (with a
  block, or with a lone primary) moves the head, and the handler stops the
  emission so GTK doesn't also extend the primary.

  | Keys | The head |
  |---|---|
  | Shift+Left/Right | ±1 column |
  | Shift+Ctrl+Left/Right | to the next word end / previous word start on the head line |
  | Shift+Up/Down, Shift+Ctrl+Up/Down | ±1 line |
  | Shift+Home/End | column 0 / the head line's end |
  | Shift+PageUp/Down | ± the visible lines |
  | Shift+Ctrl+Home/End | the first / last line |

  - **The column is capped** at the widest line end in the block, so
    Shift+Right past every line's end selects nothing new.
- **Plain movement** turns the block into ordinary cursors, which move as in
  M4c. Block mode stays on.
- **With free cursors and no block,** Shift+arrows extend each cursor (M4c)
  even in block mode; a block starts only from a single cursor.
- **Edits, paste, cut and Escape** turn the block into ordinary cursors
  (typing leaves a column of carets) or collapse it. Typing, Backspace,
  Delete and cut need no new code: each row is an M4c cursor.

### 3. The mouse
- **One `GestureDrag` on `GimbalView`,** in the capture phase, any button.
  `drag-begin` keeps only Shift+Alt+primary and a plain middle button
  (`block_gesture`); everything else is denied and goes to GTK.
- **Claiming at press** keeps GtkTextView from extending the selection, or
  from pasting the primary selection, which it does **on press**
  (`gtktextview.c:5864-5874`).
- **Vim mode:** the gesture denies these presses too, so GTK keeps its own
  Shift+click and middle-click.
- **Click or drag:** a drag starts once the pointer passes
  `gtk-dnd-drag-threshold`. Each motion then sets the head and scrolls the
  primary into view. A release without a drag is a click:
  - **Shift+Alt** adds or removes a cursor, as M4b did on press. The old
    press handler in the window now leaves Shift+Alt presses alone;
  - **middle** pastes the primary selection at the press point, as
    GtkTextView would have on press, following `gtk-enable-primary-paste`
    and the view's `editable`.
- **Columns from the pointer** use a cell of the view's font (the width of
  `"x"`), so a block can be wider than a short line.
  - **[inferred]** With a proportional font the columns are approximate.
  - With word wrap, a pointer on a wrapped continuation line counts columns
    from the paragraph's start.
- **Auto-scroll:** motion scrolls the head into view. With the pointer held
  still outside the view nothing scrolls further, because GtkTextView's own
  drag scroll belongs to its own gesture, which this one claims over.

### 4. Copy and paste with a block
- **Copy and cut of a block use `copy_rows`:** empty rows stay, so the
  clipboard has one line per row. A column of carets copies nothing.
- **The last block copy is kept app-wide** (`BLOCK_CLIPBOARD`). A paste at
  one cursor is a block paste only while the clipboard holds exactly that
  text. Otherwise it is the plain paste GtkTextView would have done
  (`delete_selection` + `insert_interactive_at_cursor`), and the flag is
  dropped.
- **A block paste** (`block_paste_plan`) puts row *i* at the cursor's column
  on line + *i*, at a short line's end, and as new lines past the last line,
  in one user action.
- **Pasting N lines into a block of N rows** spreads them (M4c).

### 5. The status bar
`cursor_status` shows:

| State | Status bar |
|---|---|
| block mode on | `Ln 3, Col 5 · block` |
| with a block | `Ln 4, Col 4 · block 4×4` (rows × columns) |
| block mode with free cursors | `Ln 3, Col 4 · block · 3 cursors` |

## Measurements
Release, `measure_multiple_cursors`, the 10,000-line file. **[observed]**

| What | Result | Target |
|---|---|---|
| a block grown down 1,000 lines, one Shift+Down each | mean 1.53 ms, slowest 2.19 ms per step | < 16 ms |

M4c's numbers are unchanged (typing at 1,000 cursors 7.3 ms; Down 11.5 ms;
culled carets 74 µs per frame).

## Checks
- **`scripts/check.sh`** passed twice in a row after the last source edit:
  385 gt-core and 240 gt-ui (6 ignored). **[observed]**
- **New gt-core tests:**
  - a block in all four directions;
  - short lines;
  - tabs at both edges;
  - combining marks;
  - one-line and zero-width blocks;
  - block points and line ends;
  - the block copy;
  - block paste (including past the last line and empty rows);
  - press → gesture;
  - the threshold and release;
  - Shift+Alt+Down after a combining mark.
- **New UI tests (`window/block_tests.rs`, through `move-cursor`, the toggle,
  the test clipboard and `text.undo`):**
  - a 3×3 block, typing and one undo;
  - a short line, unpadded;
  - the head's column across a short line;
  - tabs;
  - a zero-width block, growing left, and Shift+End;
  - plain movement turning the block into cursors, and Shift+Right on free
    cursors;
  - Escape and the toggle;
  - Vim mode;
  - block copy and cut;
  - block paste at one cursor and the plain fallback;
  - lines spread into a block.

## Live runs
- **Broadway, real keys** (scratch file with a short line and a tab,
  launched plainly). **[observed]**
  1. Click at 1:3, Ctrl+Shift+B, Shift+Down ×3, Shift+Right ×4: `block 1:3 to
     4:7`, and the status bar read `block 4×4`.
  2. `z` replaced every row:
     `alz= 1;` / `bez 22;` / `xz` (the short line, unpadded) / `zmma = 333;`
     (the tab row, from the tab's edge).
     - Broadway didn't deliver Shift+Z (a capital).
  3. Undo, then a new block from 1:3 to 4:6 (`block 4×3`). Copy through the
     context menu gave `copied 3 selection(s) as 4 line(s)`.
  4. Escape, a click at the end of line 5, and Paste gave
     `pasted a block of 4 row(s) at 5:14`: row 1 joined line 5, and the
     other three became new lines.
- **Nested Mango, with the Gimbal OS config at `e27f853` (Ctrl+middle
  maximizes):** a scratch `wmtest` with a `moddrag` command held the
  modifiers through a press, a 10-step move and a release. **[observed]**
  - **Shift+Alt drag:** `press button 1 state <Alt><Shift> at 1:3`, then
    `a ShiftAlt drag started a block`, then `dragged a block 1:3 to 4:6 (4
    cursors)`.
  - **Middle drag:** `dragged a block 2:2 to 5:5 (4 cursors)`, and the window
    did **not** maximize (`is_maximized: False`), so Mango lets the plain
    middle button through now.
  - **A middle click without a drag** pasted nothing. On this desktop
    `org.gnome.desktop.interface gtk-enable-primary-paste` is **false**, so
    GTK apps don't middle-click paste at all; Gimbal Text follows the
    setting and now logs `primary paste is off`.
  - **A Shift+Alt click** without a drag added a cursor on release.
  - **Mango's own modifier binds** ignore the virtual keyboard (M4b review),
    so the Shift+Alt part is proven on the app side only.

## Found on the way (not M4d's)
- **The editor's right-click menu in a plain-text file** shows only
  libspelling's two items (Check Spelling, Languages): no Cut, Copy or
  Paste. In a `.rs` file the full menu shows. **[observed]** Probably how
  the spelling menu is attached (M1 spell check); worth a look.
- **Copy and Cut in that menu are greyed** when a block's head row is a
  short line. GTK enables them from the primary's own selection, which is
  empty there. Ctrl+C / Ctrl+X still work, because their key bindings always
  emit the signals. A fix would be to keep the primary on a non-empty row,
  or to override the clipboard actions' enabled state.

## After the commit: read-only views
**[observed]** `delete_at_extras` wrote the buffer directly, with no
`is_editable` check. It handles Backspace at offset 0 and Delete at the end
while extra cursors exist (M4b). So in a read-only view (a `/nix/store`
file) that key deleted a character at every extra.
- **The fix:** the path now checks for itself.
- **The test:** `a_read_only_view_never_changes_through_the_extra_cursors`
  covers Backspace, paste and cut. Without the guard it fails with
  `abc\nbc\nbc`; with it, it passes.
- **The checks:** `check.sh` then passed twice in a row (runs 5 and 6).
  - **Run 4 failed two older tests:**
    `the_fake_server_draws_and_replaces_diagnostics` ("ERR start": the
    buffer wasn't loaded yet) and
    `nix_rows_show_their_own_part_and_filter_by_the_full_path` (settle timed
    out).
  - Neither uses cursors. That run took 25 s against the usual 17.
    **[inferred]** Load-timing flakes like M4b's gutter one.

## Needs a hand test
- **On the real desktop:**
  - Shift+Alt+drag and a middle-button drag through Mango;
  - Ctrl+middle-click still maximizes;
  - Ctrl+Shift+B, then Shift+arrows;
  - Ctrl+C / Ctrl+V of a block.
- **Middle-click paste with `gtk-enable-primary-paste` on,** if Kyle ever
  turns it on; it is off now.
- **A block with word wrap on, and with a proportional font.**
- **The ragged left edge** on a tab row, by eye: acceptable or not.
