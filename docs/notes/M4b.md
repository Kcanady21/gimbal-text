# M4b — the multiple-cursor spike

Date: 2026-12-01. Base: `main` at `b0ff033` (M4a), as the brief says.
**No git command was run**, read-only or otherwise.

Unless a line says **[observed]** or **[inferred]**, a statement about the
code, a crate or a specification is **[read]** from this repository, the
pinned crate sources named in the citations, GTK's C source in
`../gimbal-refs/gtk-4.22.4/`, or the brief.

`scripts/check.sh` prints `all checks passed` twice in a row. **[observed]**
After the r1 fixes below, `cargo test --workspace` is **365 gt-core** (up from
355 before r1), **12 gt-save-root**, **213 gt-ui** (up from 205 before r1; 6
ignored), **1 gt-lsp-fake unit** and **4 gt-lsp-fake integration** tests: 595,
none failed, 6 ignored. **[observed]**

## r1 (2026-12-02)

The r1 brief found every bug on a path the UI tests skipped: they called
`type_at_all_cursors`, `backspace_at_all_cursors` and `buffer.undo()` directly,
so `GimbalView`'s capture key controller was never exercised. The key decision
is now the pure `gt_core::cursors::key_plan`, and the controller only carries
out its answer.

### The key plan

`key_plan(key, modifiers, has_extras, primary_has_selection, at_start, at_end)`
returns `arm`, an `action`, and the `edit` the buffer signal handlers should
queue. The table is the contract the unit tests check:

| Key | Modifiers | arm | action | queued edit |
|---|---|---|---|---|
| printable character | none / Shift | yes | Proceed | Insert |
| Return | none / Shift | yes | Proceed | Insert |
| Tab | none | yes | Proceed | Insert |
| BackSpace | none / Shift | yes | Proceed; DeleteAtExtras(Before) at offset 0 | Delete Before, grapheme |
| Ctrl+BackSpace | Ctrl | yes | Proceed; DeleteAtExtras(Before) at offset 0 | Delete Before, word |
| Delete | none | yes | Proceed; DeleteAtExtras(After) at the end | Delete After, grapheme |
| Ctrl+Delete | Ctrl | yes | Proceed; DeleteAtExtras(After) at the end | Delete After, word |
| Ctrl+Z, Ctrl+Shift+Z, Ctrl+S, Ctrl+F | Ctrl, Ctrl+Shift | **no** | Proceed | none |
| Ctrl+Shift+BackSpace / Ctrl+Shift+Delete | Ctrl+Shift | **no** | Proceed | none (paragraph delete is not replayed) |
| Shift+Delete | Shift | **no** | Proceed | none (it is Cut, `gtktextview.c:1986`) |
| Up, Down, Left, Right, Home, End, PageUp, PageDown | none | no | CollapseThenProceed when extras exist | none |
| Control_L and other modifier keys alone, Escape, F-keys | any | no | Proceed | none |

- **Why arming is the bug:** `arm()` opens `begin_user_action`; GTK sets
  `can_undo` and `can_redo` false while `in_user` is true
  (`gtk-4.22.4/gtk/gtktexthistory.c:628`). Arming on every key made Ctrl+Z and
  Ctrl+Shift+Z no-ops whenever extras existed.
- **Input-method commits:** a commit is still armed because the key that
  triggers it is printable (or Return), and `key_plan` arms those. A preedit
  stays at the primary. This keeps the M4b rule that programmatic and
  language-server edits are not replayed.
- **Delete direction and unit:** the edit comes from the key, not from the
  primary's range (every real delete has `to > from`, which is why
  `record_delete` used to call everything `DeleteSelection`). At each extra,
  a selection is removed; a caret deletes a grapheme or, for Ctrl, a word via
  `GtkTextIter::backward_word_start`/`forward_word_end` — the same Pango word
  breaks GTK uses at the primary (`gtk-4.22.4/gtk/gtktextview.c:7171`).
- **Typing over a selected primary:** `record_delete` ignores the primary's
  selection deletion when the key inserts. The `Insert` replay removes each
  extra's own selection and inserts; a caret extra never loses the character
  before it. Overwrite mode still queues `Delete After, grapheme`.
- **Edges:** Backspace at offset 0 and Delete at the buffer end still have no
  primary edit to replay, so the controller deletes at the extras itself, now
  with the same word unit for Ctrl.

### Escape and the stuck completion flag

**What the extra `show` was.** The show that arrived without a hide was our
own debounced `completion.show()` from `typed_key`. It ran on every *key
release* and treated the `z` of Ctrl+Z as typing (`to_unicode()` returns `z`),
so after the `y` and Ctrl+Z in the review it scheduled a show 150 ms later.
`gtk_source_completion_show` emits `show` before the popup is made visible, and
a context with nothing to propose does not emit `hide`
(`gtk_source_completion_show` in the pinned 5.18 library; the popup is the
`GtkSourceCompletionList` child). Our flag was set on `show` and never cleared.
A probe on a Broadway run logged `completion.show()` as *show emitted=1,
hides=0*, with the child `GtkSourceCompletionList` carrying classes
`["background", "completion"]` and `visible=false`. **[observed]** That run
had no Broadway browser client, so it cannot separate "no proposals" from
"not mapped"; the review's browser run saw the same stuck flag. The signal
pairing is the finding: the show is emitted before, and independently of, the
popup becoming visible. **[read, observed, inferred]**

**The fix.** Escape no longer uses a flag. `completion_popup_visible` finds
the view child with the `completion` style class and returns its actual
`visible`; our own `gl-hover` and `gl-signature` popovers are children of the
same view and are ignored. `escape_action(completion_visible, extra_count)`
then decides: close the completion, collapse the extras, or do nothing.
`typed_key` also ignores Ctrl, Alt and Super, so Ctrl+Z does not schedule a
completion at all.

### The other fixes

- **Shift+Alt+click past a line's end:** `nearest_click_offset` uses
  `line_at_y`, clamps x to the line's end, and uses the buffer end below the
  last line. The pure `nearest_offset(text, line, column, tab_width)` is
  tested for both. Every button press now logs its nearest line and column,
  and a Shift+Alt+click claims the sequence before toggling, so GtkTextView
  never gets it to extend the primary selection.
- **Cursors that meet:** `merge_extras` drops the marks of an extra whose
  range touches the primary or an earlier extra. It runs after every add
  (`push_extra`) and after every replayed edit, so a later edit cannot happen
  twice at one offset. The two model tests (primary and extra meeting under
  Delete; two extras meeting under Backspace) check the raw mark count and the
  text after the next insert.

### Tests added for r1

- **gt-core (`cursors::tests`):** shortcuts (Ctrl+Z, Ctrl+Shift+Z, Ctrl+S,
  Ctrl+F, Control_L alone) do not arm; editing keys do; Shift+Delete and
  Ctrl+Shift+Delete/BackSpace do not; plain movement collapses only with
  extras; Backspace/Delete at an edge with both grapheme and word units;
  a selected primary is not routed early; Escape's three answers; the nearest
  offset past a line's end and below the last line.
- **gt-ui (`window::tests`):** the view's real `text.undo` action after typing
  at three cursors undoes one step and collapses; Delete goes forward at three
  carets; Delete at the primary's end still edits the extras; Ctrl+Backspace
  deletes a word at two carets; a cursor meeting the primary under Delete is
  merged and the next `z` is inserted once; two extras meeting under Backspace
  merge; typing over a primary selection leaves caret extras untouched; Escape
  with nothing open collapses after typing and undo; the completion visibility
  reader ignores `gl-hover` and follows the `completion` child.
- **Measurement:** `measure_multiple_cursors` is an `#[ignore]` test in
  `window::tests` again (see below).

### The r1 Broadway hook

`GIMBAL_TEXT_TEST_CURSORS=run` now does four cursors, type, Delete, the view's
`text.undo` action, adds a cursor back (undo collapsed the extras) and runs
Escape, logging the buffer, extras and actual completion visibility after each
step. The debug app ran plainly under Broadway on `:10`, with scratch
`XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `XDG_DATA_HOME` under
`/tmp/gimbal-text-r1-broadway`, and was stopped by PID with SIGTERM. **[observed]** The
four cursors start on lines 1–5 of the scratch `run.rs`:

```
cursors: test run: before "fn main() {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    let d = 4;\n}"
cursors: test run: four cursors added, extras=4, completion=false, text "fn main() {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    let d = 4;\n}"
cursors: test run: after typing x, extras=4, completion=false, text "xfn main() {\nx    let a = 1;\nx    let b = 2;\nx    let c = 3;\nx    let d = 4;\n}"
cursors: test run: after Delete, extras=4, completion=false, text "xn main() {\nx   let a = 1;\nx   let b = 2;\nx   let c = 3;\nx   let d = 4;\n}"
cursors: test run: text.undo action accepted=true, extras=0, completion=false, text "xfn main() {\nx    let a = 1;\nx    let b = 2;\nx    let c = 3;\nx    let d = 4;\n}"
cursors: test run: a cursor after undo, extras=1, completion=false, text "xfn main() {\nx    let a = 1;\nx    let b = 2;\nx    let c = 3;\nx    let d = 4;\n}"
cursors: test run: Escape collapsed=true, extras=0, text "xfn main() {\nx    let a = 1;\nx    let b = 2;\nx    let c = 3;\nx    let d = 4;\n}"
```

Delete removed the character after each `x` (the primary lost the `f`, the
extras an indent space), `text.undo` undid that one action and collapsed all
four extras, and Escape collapsed the one cursor added afterwards. The
completion popup was never visible at any step. Claude's real-key run remains
the last word on Ctrl+Z and Escape.

**Checks.** An intermediate full `scripts/check.sh` run timed out in
`the_fake_server_draws_and_replaces_diagnostics` (the fake server published
version 1 but the test's post-edit `settle` never saw version 2). The test
passed on its own and in the next two consecutive full runs, which both
printed `all checks passed`. It is an existing LSP-fake timing path, not one
this round changes. **[observed]**

**r2 (Claude, 2026-12-02).** The last r1 edit left one `clippy::nonminimal_bool`
on `key_plan`'s Backspace/Delete guard, so `check.sh` stopped at clippy. Claude
rewrote the guard as one negated `||` (the same truth table, by De Morgan),
with Kyle's go-ahead, and `check.sh` then passed twice in a row.

## What landed

### 1. The model (`gt-core/src/cursors.rs`)

- `Selection { anchor, head }` in character offsets; `start()`, `end()`,
  `is_empty()`, `normalized()`.
- `CursorSet` keeps its selections sorted, merges overlapping or
  endpoint-sharing ranges, and remembers the primary by value, so a merge
  that swallows it keeps the merged range primary. The merged range keeps the
  primary's direction (a reversed primary stays reversed). `add`,
  `add_primary`, `remove`, `remove_caret_at`, `collapse` and `set_primary`
  are the mutations.
- `line_caret(text, tab_width, down)` is Shift+Alt+Up/Down: the outermost
  selection in that direction, the same display column on the next line
  (tabs count to the next tab stop), stopping at a short line's end, and
  `None` on the first/last line.
- `insert_plan(text)` replaces every selection. `delete_plan(text, direction)`
  deletes every selection, or one grapheme before/after an empty one, and
  merges overlapping deletion ranges. `EditPlan::apply` is the test-facing
  application; the view applies the same edits through `GtkTextIter`s,
  back to front.
- `map_through(plan)` moves a set through an edit made elsewhere.
- 16 unit tests cover the primary surviving a merge, a removed primary
  promoting its neighbour, tabs and short lines above/below, first and last
  line, multi-byte and combining characters, Backspace at offset 0 and
  Delete at the end, overlapping deletes, and mapping through an insertion.

### 2. The view (`gt-ui/src/cursors.rs`)

- `GimbalView`, a `sourceview5::View` subclass with `TextViewImpl::
  snapshot_layer`. Every editor view is one: `EditorWindow::make_view` is the
  only constructor, and `make_tab`, second views, splits and session-restored
  views all go through it.
- The extra cursors are **buffer marks**, one anchor and one head per extra
  (they coincide for a caret), both with the default right gravity. The
  `CursorSet` is rebuilt from the buffer's primary plus the marks whenever it
  is needed.
- Drawing, in `snapshot_layer`:
  - extras' selections in the `BelowText` layer, in the style scheme's
    `selection` background; the fallback is the widget's theme colour at 30 %
    alpha;
  - extras' carets in the `AboveText` layer, in `WidgetExt::color()`, with
    the width Pango's `caret_pos` gives for the view's font — the same source
    GTK uses for the primary caret.
  - the carets are **steady**, not blinking. GTK exposes no blink phase or
    "cursor is currently visible" property; matching it would mean guessing
    the phase. The brief allows this if the notes say so. M4c should either
    animate from the same `gtk-cursor-blink-time` reset on every key, or ask
    whether steady is acceptable.
- Shift+Alt+Up/Down add a cursor; the primary stays put. Shift+Alt+click adds
  or removes a caret; a plain click collapses. Every button press logs
  `cursors: press button N state <Shift><Alt> at line:column`.
- Escape closes completion, hover and signature first (the existing
  controller keeps that order), then `escape_collapses` drops the extras.
- Plain arrows collapse to the primary and let GTK move it.
- Backspace at offset 0 and Delete at the buffer end have no primary buffer
  edit to replay, so the capture key controller deletes at the extras
  directly.
- Undo and redo collapse to the primary.
- Vim mode: every tab's `set_vim_mode(true)` collapses, and the add commands
  refuse and log while a tab has a Vim controller.

### 3. Commands

`editor.add-cursor-above`, `editor.add-cursor-below` and
`editor.collapse-cursors` are in `COMMANDS`, the dispatcher and the shortcut
editor's names. The defaults are `<Shift><Alt>Up` and `<Shift><Alt>Down`;
collapse has no default because an application-wide Escape accelerator would
run before dialogs and popovers. The desktop-key test still passes (no
default lands on a Mango binding). GtkSourceView 5.18 has a `move-lines`
signal on Alt+Up/Down (`/usr/include/gtksourceview-5/gtksourceview/gtksourceview.h:93`);
Shift+Alt+Up/Down is a different accelerator, so the new defaults override
none of GtkSourceView's bindings. **[read]**

### 4. The flaky gutter test

**[read, observed]** `window::tests::settle` checked its 10-second deadline
only *after* draining the main context, and returned silently on a timeout.
A load that was still queued at the deadline let the test continue with an
empty buffer. `draw_lsp_diagnostics` then put the error mark on line 1
(offset 0 exists in an empty buffer) and skipped the warning because
`iter_at_line(1)` was `None` — exactly "0 warning marks on line 2" while the
error assertion passed. That was the failure, not a server publishing an
empty list: this scratch file is plain text and has no server.

The fix is in `settle` and the test, not a retry:

- `settle` checks the deadline inside the drain loop too, and **panics** on a
  timeout instead of returning and letting a test assert against a half-built
  state.
- `the_gutter_draws_one_mark_per_diagnostic_line` waits for
  `tab.loaded.get() && tab.buffer.line_count() >= 2`, not just the path,
  before it sets diagnostics. The path is assigned part-way through
  `finish_load`; the text is the precondition the marks need.

## Approach A vs B

**Chosen: A, watching the buffer during the primary edit and replaying at the
extras — with the replay deferred to a zero-timeout idle.** B, taking the
keys and the input method's `commit` first, was rejected.

### A, as implemented

- A capture key controller opens one `begin_user_action` when the key arrives
  and the view has extras. GTK's own edit runs (its own nested user actions
  are fine), `insert-text`/`delete-range` queue the primary's operation, and a
  zero-timeout idle applies the same operations at the extras and closes the
  user action. One Ctrl+Z therefore undoes the whole burst: the three-cursor
  test asserts one undo restores all three `x`s. **[observed]**
- Doing the replay *inside* the signal was tried first and rejected: GTK
  documents that a buffer mutation invalidates outstanding iterators, and the
  default `insert-text` handler then used the invalidated iterator (a
  `Gtk-CRITICAL` and a non-unwinding panic in the test). Deferring the replay
  keeps the primary's iterator valid.
- **Auto-indent:** the primary's newline and the indenter's indentation are
  two `insert-text` events; both are queued and replayed, so every extra gets
  the same newline and indent. **The indent is the primary line's**, not each
  line's own; GtkSourceView's indenter runs once, from the primary. The
  headless test feeds the indenter's text (`"\n    "`) because GTK4 gives no
  way to press a key in a test; the real Return key is a hand test. Per-cursor
  indent is M4c/M4e work.
- **Brackets and quotes:** GtkSourceView's pair insertion is two buffer edits;
  they replay in order, so the opening and closing character both appear.
- **Overwrite:** GTK deletes the character then inserts; both are queued.
- **Input method:** the commit arrives as `insert-text` at the primary. The
  commit key (Space, Return, a printable key) is seen by the capture
  controller, so the action is already open and the commit is replayed at the
  extras. A preedit stays at the primary, as the brief asks. This is
  **[inferred]** from GTK's code and **must be hand-tested with IBus**; no
  injection is allowed, so it was not driven here.
- **One cursor:** with no extras `arm()` does nothing and the two signal
  handlers return after a cell/thread-local check. Completion with one cursor
  is untouched.

### B, why not

`GtkTextView`'s input-method commit does not go through the overridable
`insert_at_cursor` vfunc. `gtk_text_view_commit_handler` calls
`gtk_text_view_commit_text`, which writes the buffer directly
(`gtk-4.22.4/gtk/gtktextview.c:8849-8900`); the `insert-at-cursor` vfunc is
used by its own signal, not by the commit. Taking printable keys in capture
would therefore still miss input-method commits, and taking Return would mean
reimplementing GtkSourceView's indenter and bracket pairing at every cursor.
B was rejected on those two points, not on speed.

## Marks vs offsets

**Chosen: buffer marks.** The pure model still works in character offsets,
because that is the unit `GtkTextIter::offset()` uses and the unit the plans
need. The view converts marks to offsets when it builds a `CursorSet`.

- Edits in another view of the same document and language-server edits move
  the marks without any mapping pass. The second-view test shows each view
  owns its own extras.
- The marks follow undo and redo, and right gravity puts a cursor after text
  inserted at it, which is what the replay wants.
- The cost is that the model is a projection: `cursor_set()` reads
  `selection_bounds` and every mark each time (a Vec of at most the cursor
  count). That was cheap enough in the measurements.
- `GtkTextMark` has no `offset()` in GTK4; an offset comes from
  `buffer.iter_at_mark(&mark)` (`gtk4-0.11.5:src/auto/text_buffer.rs:430`).

## Measurements

Release build, scratch 10,000-line Rust file (`fn fNNNNN() { let x = N; }`),
through the re-run harness after r1 fixes 1–6. The numbers are the harness's,
not Broadway's: this run had no Broadway browser client. **[observed]** The
M4b spike's numbers are kept for comparison in brackets.

| Cursors | Typing one char | Backspace | Target |
|---|---|---|---|
| 100 | **0.78 ms** (was 0.94–1.72 ms) | **0.99 ms** (was 1.26 ms) | < 16 ms |
| 1,000 | **8.00 ms** (was 8.58–9.34 ms) | **12.58 ms** (was 9.65–10.66 ms) | < 50 ms |

Both targets are met. The 1,000-cursor edit is still dominated by the 999
replay edits. Backspace at 1,000 rose from 9.79 ms to 12.58 ms; the replay now
goes through `delete_unit` (which compares iter offsets because
`forward_cursor_position`'s return value means "moved and not at the end") and
merges after the edit. It remains under the 16 ms frame, but with less margin
than typing. **[observed, inferred]**

The harness printed:

```
MEASURE cursors=100 type=775.708µs backspace=993.211µs carets=81.198µs/frame
MEASURE cursors=1000 type=7.998675ms backspace=12.582863ms carets=8.795873ms/frame
```

The old run's lines were:

```
cursors: measure: 100 cursors, type 1.715569ms, backspace 1.299594ms
cursors: measure: 1000 cursors, type 9.19165ms, backspace 9.785147ms
MEASURE cursors=100 type=943.95µs backspace=1.261354ms carets=89.273µs/frame
MEASURE cursors=1000 type=8.647964ms backspace=10.627116ms carets=8.869591ms/frame
MEASURE one cursor plain=6.56µs subclass=43.191µs signal_plain=2.4µs signal_subclass=11.38µs
```

**Drawing**, measured by calling the view's `snapshot_layer` for the
`AboveText` layer 100 times with the extras present:

| Cursors | Added draw time per frame |
|---|---|
| 100 | **81 µs** (was 89 µs) |
| 1,000 | **8.80 ms** (was 8.87 ms) |

Broadway without a browser client does not drive frames, so these are the
cost of our drawing code, not total frame intervals. **[observed]** 8.9 ms of
a 16 ms frame is too much once the text itself is painted: M4c should cull
off-screen carets and cache each line's `iter_location`.

**One cursor:** the real key path calls GtkTextView's own insert; our
`insert-text` handler sees no extras and returns. A programmatic
`buffer.insert_at_cursor("x")` took **11.4 µs** with `GimbalView` against
**2.4 µs** with a plain `sourceview5::View` — about 9 µs, under 1 % of a
60 Hz frame, and invisible in use. The test helper's `arm`/`flush` path
(38–43 µs vs 6.6–11.2 µs) is not the key path and overstates it.

The measurement is back in the tree as the ignored test
`window::tests::measure_multiple_cursors`, so it can be re-run with `cargo
test --release -p gt-ui measure_multiple_cursors -- --ignored --nocapture`.
Its drawing helper calls the same `draw_inner` as `snapshot_layer`, without the
focus gate. The older `GIMBAL_TEXT_MEASURE=run` release hook was not restored.

## The Broadway run

Started `gtk4-broadwayd --port 8092 --address 127.0.0.1 :10`, the **debug**
app with `GDK_BACKEND=broadway BROADWAY_DISPLAY=:10 GIMBAL_LOG=1`,
`GIMBAL_TEXT_TEST_CURSORS=run`, and scratch `XDG_CONFIG_HOME`,
`XDG_STATE_HOME` and `XDG_DATA_HOME` under `/tmp/opencode/m4b-run`. The app
and Broadway were stopped by PID with SIGTERM within 3 seconds. Pointer and
keyboard injection is forbidden, so the debug hook in `maybe_test_cursors`
adds the four cursors and drives the same view API the key handlers call.
**[observed]**

```
cursors: test run: before "fn main() {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    let d = 4;\n    println!(\"{}\", a + b + c + d);\n}"
cursors: added a cursor below at offset 12 (1 extras)
cursors: added a cursor below at offset 27 (2 extras)
cursors: added a cursor below at offset 42 (3 extras)
cursors: added a cursor below at offset 57 (4 extras)
cursors: test run: four cursors added, extras=4, text "fn main() {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    let d = 4;\n    println!(\"{}\", a + b + c + d);\n}"
cursors: test run: after typing x "xfn main() {\nx    let a = 1;\nx    let b = 2;\nx    let c = 3;\nx    let d = 4;\n    println!(\"{}\", a + b + c + d);\n}"
cursors: test run: after Return "x\nfn main() {\nx\n    let a = 1;\nx\n    let b = 2;\nx\n    let c = 3;\nx\n    let d = 4;\n    println!(\"{}\", a + b + c + d);\n}"
cursors: test run: after Backspace "xfn main() {\nx    let a = 1;\nx    let b = 2;\nx    let c = 3;\nx    let d = 4;\n    println!(\"{}\", a + b + c + d);\n}"
cursors: collapsed to the primary (4 removed)
cursors: test run: after undo "x\nfn main() {\nx\n    let a = 1;\nx\n    let b = 2;\nx\n    let c = 3;\nx\n    let d = 4;\n    println!(\"{}\", a + b + c + d);\n}"
```

The four cursors are at the start of lines 2–5; typing puts `x` at all five;
Return inserts five newlines; Backspace removes them; one undo brings them
back and drops the extras. Broadway has no frame client here, so the carets
were not checked by eye in this run — that is on the hand-test list.

## API citations

- `gtk4-0.11.5:src/subclass/text_view.rs:60` — `TextViewImpl::snapshot_layer`;
  `:196` — `parent_snapshot_layer`.
- `gtk-4.22.4/gtk/gtktextview.c:6177-6192` — `draw_text` saves, translates by
  `-xoffset, -yoffset`, calls `snapshot_layer`, and restores. The layer
  therefore draws in **buffer coordinates**.
- `gtk-4.22.4/gtk/gtktextview.c:2600-2622` — `iter_location` also returns
  buffer coordinates; `:2624-2652` — `line_yrange` does too. Both are used
  unchanged.
- `gtk-4.22.4/gtk/gtkrenderlayout.c:280-360` —
  `gtk_css_style_snapshot_caret` gets the caret rectangle from
  `pango_layout_get_caret_pos` and paints it with `snapshot_insertion_cursor`;
  our `pango::Layout::caret_pos` is the same call
  (`pango-0.22.8:src/auto/layout.rs:73`), so the width follows the font.
- `gtk4-0.11.5:src/auto/widget.rs:380` — `WidgetExt::color()`, the theme text
  colour used for the extra carets.
- `sourceview5-0.11.3:src/auto/style_scheme.rs:89` and
  `src/auto/style.rs:40` — the style scheme's `selection` background.
- `gtk4-0.11.5:src/auto/text_buffer.rs:156,183,239,430` — `begin_user_action`,
  `create_mark`, `delete_mark`, `iter_at_mark`.
- `gtk4-0.11.5:src/auto/text_buffer.rs:1216,1278` — `redo`/`undo` signals, used
  to collapse.
- `gtk-4.22.4/gtk/gtktextview.c:8849-8900` — the IM commit handler and
  `commit_text`; `:10475` — the emoji path also writes the buffer directly.
  This is why approach B cannot see the commit through a vfunc.
- `/usr/include/gtksourceview-5/gtksourceview/gtksourceview.h:93` — the
  `move_lines` vfunc; the 5.18 signal is bound on Alt+Up/Down, not
  Shift+Alt+Up/Down.

## What M4c should do differently

1. **Cull and cache drawing.** 8.9 ms for 1,000 carets is the largest number
   in this part. Only draw cursors whose line intersects the visible
   `iter_location` rectangle, and cache the Pango caret width per frame (it
   is already once per frame, not once per cursor).
2. **Blinking.** Decide whether steady carets are acceptable; otherwise
   animate on `gtk-cursor-blink-time` and reset the phase on every key and
   cursor move.
3. **Per-cursor indentation.** The replay uses the primary's indentation. A
   Return in differently nested lines should compute each line's indent.
4. **Movement and selection keys.** Plain arrows collapse today; M4c moves
   every cursor. Ctrl+Left/Right, Home/End, PageUp/Down and Shift-selection
   need replay in the same queue.
5. **Copy, cut and paste per cursor; Ctrl+D and Ctrl+Shift+L; the status
   count; removing a cursor.** The model has `remove_caret_at` already.
6. **The completion list, snippets, find/replace, language-server edits and
   read-only files** are M4e. The replay gate (`armed` only during a key)
   deliberately keeps programmatic edits out; M4e must map server edits
   instead of replaying them, and `map_through` is the tested start.
7. **Keep the queue.** Multiple events per key (bracket pairs, multi-step
   indents) already work; paste and snippets will need multi-character
   `Insert` events and selection replacement in one action.

## Needs a hand test

On the real desktop:

- **Shift+Alt+click through nested Mango.** The log line is
  `cursors: press button 1 state <Shift><Alt> at LINE:COLUMN`; if Mango eats
  the press, the line never appears and Kyle needs a different modifier.
- **An input method such as IBus with a compose sequence.** The preedit must
  stay at the primary and the committed characters must land at all cursors.
- **Return on two cursors in an indented block.** GtkSourceView's indenter,
  then the replay; watch for the primary's indent being used on both lines
  (expected in the spike).
- **Bracket and quote pairs** at several cursors, and overwrite mode.
- **The carets and selections by eye** in light and dark, at 100 % and 200 %,
  including the theme's selection alpha.
- **Escape ordering:** completion, hover, signature and the find bar close
  before the cursors collapse.
- **A second view of the same document** keeps its own extras, and an edit in
  one moves the other's marks.
- **Ctrl+Z / Ctrl+Shift+Z** at several cursors; one undo step and collapse.
- **Shift+Alt+Up/Down** does not move lines (GtkSourceView's Alt+Up/Down)
  and does not reach a tile-move binding.
- **Vim mode** refuses new cursors, collapses on entry, and the status bar is
  unaffected.

## Outside my files

- `TESTING-BACKLOG.md` was not edited because the brief's Output list names
  only `crates/gt-core/**`, `crates/gt-ui/**` and this note; the hand-test
  list above is the material for it.
- The M3d outline test
  `window::outline::tests::a_ready_server_without_a_symbol_provider_keeps_the_fallback`
  now skips its completion-show section when the toplevel is not active.
  `gtk_source_completion_show` refuses without `gtk_widget_has_focus`, and a
  headless session with no window manager has no active window; with a
  window manager the section still runs. This is inside `crates/gt-ui/**`,
  but it is a test change M3d's owner should know about.
