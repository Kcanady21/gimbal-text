# M2t — interface scale 200 % and an interface text size

Written 2026-12-01. Built on the working tree that already contains M2b's
sidebar and quick-open work. No file outside `crates/gt-core/**`,
`crates/gt-ui/**` and this note was changed.

## What was built

### 1. Interface scale 50–200 %

- `config::MAX_SCALE` is now `2.00`, matching Gimbal Files'
  `MAX_SCALE_HUNDREDTHS = 200`. `MIN_SCALE` stays `0.50`; the 0.05 step is
  unchanged in `app::SCALE_STEP`.
- The parser's warning now says `outside 0.5–2` for `scale`; the tests cover
  `2.0` as valid and `2.5` as out of range.
- The window's minimum content width is now
  `sidebar_layout::minimum_window_width(scale)`:
  the sidebar's minimum, its inset, a 320-design-pixel editor and the right
  inset. The default size still scales from `DEFAULT_W`/`DEFAULT_H`, as in
  Gimbal Files.
- The ☰ menu is wrapped in a `GtkScrolledWindow` capped to the window height
  minus `gap-m`, so at 2.00 (and 200 % text) it scrolls instead of growing past
  the screen. The same scroller allows horizontal scrolling in the narrowest
  window rather than clipping a row. Its labels and notes are ellipsized with
  a character cap, so a long recent path cannot widen the popover past the
  window by itself.
- Quick open's panel width is now `quick_panel_width(window, scale)`: `QUICK_W`
  at the scale, clamped to the window width minus a `gap-m` on each side. The
  window's `width` notify updates it live. The entry's `width_chars` is 12
  (was 32), so its own request cannot defeat the clamp, and the row labels
  have a character budget derived from the panel width and the current text
  size.

### 2. Interface text size

- New config key `ui_text_size`: `0.75–2.00`, default `1.00`; the commands
  round to 0.01 and step by 0.05 (`app::UI_TEXT_STEP`). It is written back with
  `config::write_ui_text_size`, preserving the rest of the file.
- `look::tokens::ui_text_px(token, scale, ui_text_size)` is the one arithmetic:
  `round(token × scale × ui_text_size)`, with the existing one-pixel floor.
  `TEXT_EDITOR` is not routed through it; `editor_size` still uses
  `TEXT_EDITOR × editor_zoom × scale`.
- The generated stylesheet now computes every UI font size with that helper:
  the window base, title, pill labels, menu rows, notes, accelerators, field
  labels and entries, banners, status labels, tree rows, search rows, quick
  rows, segments and toggles. Gaps, icons, radii, borders and outlines still
  use `scaled()` only.
- New commands, all without a default shortcut:
  `view.ui-text-larger`, `view.ui-text-smaller`, `view.ui-text-reset`.
  Every window restyles immediately because the one `Look` provider is
  reloaded; `State::set_ui_text_size` also refreshes the tab labels and
  remeasures the sidebar.
- The editor's `view.text-zoom-*` and `editor_zoom` are untouched.

### 3. The ☰ menu's three size rows

The View section now has, in order:

```
Interface Size   −  100 %  +
Interface Text   −  100 %  +
Editor Text      −  130 %  +
```

- Each −/+ dispatches `view.scale-down/up`, `view.ui-text-smaller/larger` or
  `view.text-zoom-out/in`. The menu does **not** pop down, so a size can be
  stepped several times.
- The percentage itself dispatches the matching `*-reset` command and its
  tooltip says “Reset Interface Size to 100 %”, etc.
- The value labels refresh after each dispatch, and the tooltip names the
  setting plainly. `SizeKind` in `header.rs` is the one place that maps a row
  to its three commands and its value.

### 4. Word wrap, easier to find

- The ☰ entry is now `Word Wrap: Automatic`, `Word Wrap: On` or
  `Word Wrap: Off`; clicking still cycles automatic → on → off. The shortcut
  hint comes from the same config lookup as every other row.
- `view.word-wrap` now has the default `Alt+Z`. No other default command owns
  `<Alt>z`; `config::tests::the_sidebar_shortcuts_are_free_and_unique` asserts
  the owner.
- **No GtkSourceView numbering behaviour was changed.** Wrapping is still
  `WrapMode::WordChar`, and line numbers are still GtkSourceView's own gutter.

## Every fixed size or fixed height changed

The rule was “design minimum at this scale, or one grown line of text,
whichever is taller” (`tokens::row_height`). The grown line is
`ceil(text_px × 1.35)`, so descenders have room.

| Where | Before | Now |
| --- | --- | --- |
| tab pill `.gl-pill` | `CONTROL_H − borders` at scale | `row_height(that, TEXT_CONTROL × text)` |
| tab title label | `max_width_chars(48)` | `css::tab_title_chars(scale, text)` (14 at 1/1, 7 at 2/2) |
| tab strip pitch | unchanged | unchanged; the label cap is what prevents overlap |
| menu row `.gl-menu-item` | `CONTROL_H` | `row_height(..., TEXT_ROW × text)` |
| whole ☰ menu | natural height, could exceed the screen | window height − `gap-m` per side |
| new size row `.gl-size-row` | — | the same menu-row height; compact −/value/+ buttons |
| field `.gl-field` | `pill_h` | `row_height(pill_h, TEXT_CONTROL × text)` |
| field toggle `.gl-field-toggle` | `ICON_HEADER_SMALL` | `row_height(..., TEXT_SMALL × text)` |
| banner button `.gl-banner-button` | `pill_h` | `row_height(pill_h, TEXT_ROW × text)` |
| sidebar's open button `.gl-sidebar-open` | `pill_h` | `row_height(pill_h, TEXT_ROW × text)` |
| segments `.gl-segment` | `TEXT_SMALL` at scale | `row_height(..., TEXT_SMALL × text)` |
| status bar `.gl-status` | `STATUS_H` | `row_height(STATUS_H, TEXT_SMALL × text)` |
| tree list row / `.gl-tree-row` | `DIR_ROW_H` | `row_height(DIR_ROW_H, TEXT_ITEM × text)` |
| quick list row / `.gl-quick-row` | `DIR_ROW_H` | the same grown tree row height |
| quick row labels | full text | panel-width character budget |
| quick panel width | `QUICK_W × scale` | `min(QUICK_W × scale, window − 2 × gap-m)` |
| quick entry | `width_chars(32)` | `width_chars(12)`, still hexpanding |
| window minimum width | implicit | `sidebar minimum + inset + editor minimum + inset` |
| header refresh | only on tabs/layout | also on a scale or UI-text change, to rebuild tab budgets |

Other fixed sizes were checked and left alone because they are non-text or
already natural-sized:

- `.gl-icon-button`, the window buttons, the close circle, the tab dot and
  the shield are icons: they keep their `ICON_*` sizes.
- `.gl-newtab`, `.gl-icon-slot`, `.gl-search-again` and the expander are
  icon-only.
- `.gl-menu-scroll` lists (encoding, spelling, schemes) keep their
  `MENU_MAX_H` caps; the outer menu now scrolls around them.
- The header's `HEADER_H`, the status bar's height and the sidebar's minimum
  width already scale with `scale`; at 2.00 the header is 192 design px and
  the sidebar minimum 600 design px.
- `SIDEBAR_MIN`, `QUICK_MAX_H`, `MENU_MAX_H` and `PILL_W` are design sizes, not
  text sizes; only their `scaled()` result is used.

## Verification

`./scripts/check.sh`, from the repo root with the pinned toolchain:

```
==> cargo fmt --all --check
==> cargo clippy --workspace --all-targets -- -D warnings
==> cargo test --workspace
==> cargo build --workspace --release
==> cargo deny check
all checks passed
```

`cargo test --workspace`: **254 passed, 0 failed** (141 `gt-core`, 12
`gt-save-root`, 101 `gt-ui`). **[observed]**

After r1 it is **261 passed** (141 `gt-core`, 12 `gt-save-root`, 108 `gt-ui`).

The new tests are:

- `config`: `ui_text_size` defaults, every-value parse, inclusive 0.75/2.0,
  out-of-range fallback and warning, write-back preserving comments, and the
  `Alt+Z` owner.
- `tokens`: `ui_text_px` at the four corner multipliers and `row_height`
  growing past the text for descenders.
- `css`: UI text doubles fonts while pill width and icons stay fixed;
  `tab_title_chars` shrinks a title as text grows; `quick_panel_width` clamps
  to the window; `menu_panel_height` never exceeds it.
- `css` (r1): the pill grows to 1.5×, the budget fits the real content width at
  the four corners, a title over budget ends in `…`, and `header_fits` counts
  the wider pill.
- `sidebar_layout`: `minimum_window_width` fits both panes at 0.5, 1.0, 2.0.
- `sidebar_layout` (r1): the panel minimum is the widest page plus its insets,
  a saved width never falls below it, and the title stacks only when the
  measured widths do not fit.
- `header`: the percentage labels read `100 %`, `200 %`, `75 %`, `130 %`.

### Live runs

Each run used a fresh `/tmp/gimbal-text-m2t-*` folder for
`XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `XDG_DATA_HOME`, a `config.toml` with
the corner's two values, and a one-line text file passed as the argument. No
`gimbal-text` instance was running before the runs (`pgrep -a gimbal-text`
was empty). Each ran for 4 s and was stopped by PID with SIGTERM. No pointer
or keyboard input was injected.

| scale | `ui_text_size` | Logged effective sizes | Result |
| --- | --- | --- | --- |
| 0.50 | 0.75 | `item 8 px, row 16 px` | config parsed, window opened |
| 0.50 | 2.00 | `item 22 px, row 30 px` | config parsed, window opened |
| 2.00 | 0.75 | `item 33 px, row 64 px` | config parsed, window opened |
| 2.00 | 2.00 | `item 88 px, row 119 px` | config parsed, window opened |

All four also logged `shortcut: view.word-wrap is <Alt>z` and
`window: opened a window at scale …`. Each run wrote its own `output.log` in
its scratch folder; the folders are temporary and the environment may remove
them afterwards. The 2.00/2.00 corner was run once more against the final
release build and logged `item 88 px, row 119 px` again. **[observed]**

The runs check the parser, the startup look arithmetic and that each corner
starts and exits cleanly. They cannot check a menu opening or a wrapped
gutter without input injection, so those are in the hand-test list below.

## Word-wrap line-number test

The brief asks for a UI test that wrapped rows are not numbered, with an
explicit escape if it cannot be tested cleanly. It cannot be tested cleanly
here:

- `GtkSourceView` draws line numbers itself; the numbering object is not
  exposed to Rust. The public gutter API is addressed by **buffer** line
  (`gtksourcegutterlines.h:43-45`), and `show-line-numbers` is a
  `GtkSourceView` setting independent of `wrap-mode`
  (`gtksourceview.h:110-113`). **[read]**
- A GTK widget test needs an initialized display and GTK's main loop on the
  main thread. `cargo test` runs tests on worker threads, and `check.sh` may
  run where no compositor is available. Adding such a test would either be
  flaky or panic on a headless gate.
- The behaviour was instead confirmed live in M1b and is on the hand-test
  list below for this part.

## API citations

- **[read]** `gtk4-0.11.5:src/auto/scrolled_window.rs:257`
  (`set_max_content_height`), `:322` (`set_propagate_natural_height`) and
  `:333` (`set_propagate_natural_width`): the ☰ menu's outer scroller.
- **[read]** `gtk4-0.11.5:src/auto/label.rs:350`
  (`set_max_width_chars`): the tab, menu and quick-open label caps.
- **[read]** `gtk4-0.11.5:src/auto/editable.rs:293`
  (`set_width_chars`): the quick-open entry's reduced character request.
- **[read]** `glib-0.22.11:src/object.rs:2199`
  (`connect_notify_local`): the window's `width` notify for the quick-open
  clamp.
- **[read]** `gtk4-0.11.5:src/auto/widget.rs:1382`
  (`set_size_request`): the window's minimum content width.
- **[read]** `/usr/include/gtksourceview-5/gtksourceview/gtksourcegutterlines.h:43-45`
  (`gtk_source_gutter_lines_get_iter_at_line`): gutter lines are buffer
  lines.
- **[read]** `/usr/include/gtksourceview-5/gtksourceview/gtksourceview.h:110-113`
  (`gtk_source_view_set_show_line_numbers` / `get_show_line_numbers`).

## r1 — the sidebar grows with the text; titles and pills keep their place

Date: 2026-12-01, after `M2t-review.md`, on the same uncommitted tree. **No git
command was run.** Only `crates/gt-ui/src/sidebar.rs`, `sidebar_layout.rs`,
`window.rs`, `header.rs`, `look/css.rs` and this note changed.
`scripts/check.sh` prints `all checks passed`; **261 tests** (141 `gt-core`,
12 `gt-save-root`, 108 `gt-ui`).

### 1. The panel's minimum follows the measured pages

- **`sidebar_layout::panel_insets(scale)`** is the panel's border and `gap-m`
  padding on both sides: `2 * (GAP_M + LINE_MID) * scale`.
- **`panel_minimum(scale, files, search, title)`** is
  `max(SIDEBAR_MIN * scale, widest measured page + panel_insets)`. The title
  row and its switch row are measured like a page, so a stacked switch cannot
  make the title row overflow either.
- **`Sidebar` measures in an idle after every scale, `ui_text_size`, page or
  project change.** `measure_pages` measures both stack pages (the stack is
  non-homogeneous but `measure` works on a hidden child) and both title rows,
  stores the result in `minimum`, sets the panel's width request, logs it, and
  asks the window to re-apply the paned position. Repeated requests are
  coalesced; a minimum is handed to the window once, so a Broadway server
  without a browser client cannot spin the idle loop.
- **The saved width is not rewritten.** `expanded_width(saved, scale,
  minimum)` shows `max(saved * scale, minimum)`; only a drag writes
  `sidebar_width`. A drag below the minimum snaps the paned back to the
  minimum and writes nothing, as in M2a.
- **The window's minimum** is
  `minimum_window_width(scale, sidebar_minimum)`, the same sidebar minimum
  plus its inset, `EDITOR_MIN_W` and the right inset. It is re-applied whenever
  the measurement changes.
- **The rule is logged** at `log_verbose`, before the per-page lines:
  `sidebar: minimum <n> (pages files <a>, search <b>, title <c>)`.

**Below 150 % text the panel width does not change.** At 100/100 the minimum is
still the design 300 and the saved panel is 348, exactly as before. At
1.00 / 1.50 the minimum is 333 but the saved panel is 348, so the panel width is
unchanged; only the title switch moves to its own row because the title row
genuinely cannot hold eight name characters, the switch and the slot.

### 2. The project name keeps its place

- **Measure, don't guess.** `Sidebar::should_stack_title` measures the first
  eight characters of the name with `title.create_pango_layout(sample)
  .pixel_size()`, the switch with `switch.measure`, and the collapse slot with
  `title_slot.measure`. The available room is the panel width less
  `panel_insets`.
- **`sidebar_layout::title_stacks(available, name, switch, slot, gap)`** is the
  pure decision: stack when the four widths plus the switch's `gap-s` margin do
  not fit.
- **The switch moves to a `switch_row` under the title** with
  `Box::insert_child_after`/`append` and a `gap-s` top margin, and moves back
  inline when the measured room returns. A width notify reschedules the
  decision, so resizing the window flips it both ways.
- **The name always gets its eight characters first.** The title keeps
  `hexpand` and `ellipsize(End)`, so it shows eight characters (or the whole
  shorter name) before it elides.

### 3. Tab pills grow with the text

- **`css::tab_pill_width(scale, ui_text_size)`** is
  `PILL_W * scale * clamp(ui_text_size, 1.0, 1.5)`. It never shrinks below the
  design pill, so text below 100 % keeps today's width; at 1.00 / 2.00 the pill
  is 405 px instead of 270, and it stops there.
- **The padding stays design-sized.** `tab_pill_content_width` subtracts the
  same `gap-m` padding and the border, never a text-multiplied one.
- **`tab_title_chars` uses that real content width** after the ✕ icon and its
  `gap-m` margin, divided by `0.55 em`. At the four corners the budgets are 18,
  12, 18 and 12 characters (see below); the label's `max_width_chars`
  ellipsizes inside the padding.
- **`css::tab_title(title, chars)`** truncates to `chars - 1` characters plus
  `…` before Pango sees it. An 8-character `wrap.txt` in a 7-character budget
  is exactly `wrap.t…`, with the ✕ and the outline untouched.
- **The strip and the fit rule follow the wider pill.** `Header::pitch`,
  `header_fits` and `update_layout` now take `ui_text_size`; without that the
  wider pills would overlap on the fixed strip or be counted as 270 px wide.
- **Tests:** `the_pill_grows_with_text_up_to_one_and_a_half_times`,
  `the_title_budget_fits_the_real_pill_at_the_four_corners`,
  `a_title_over_its_budget_ends_in_an_ellipsis`, and the updated
  `a_tab_title_shrinks_as_its_text_grows` and `header_fits_…`.

### 4. The ☰ size rows line up

`.gl-size-row` now has the same `gap-s` vertical padding and `gap-m` start
padding as `.gl-menu-item`, and the −/value/+ buttons are one
`.gl-size-group` at the right with a `gap-xl` left margin. The value stays the
reset button.

### Measurement logs

Native scratch runs (`/tmp/gimbal-text-m2t-r1`, separate scratch `XDG_*`,
`GIMBAL_LOG=1`, 3 s, stopped by PID). The `minimum` line is the stored panel
minimum; the page lines are the next allocation. At every corner every page's
`min` is at or below the panel. **[observed]**

```
# 1.00 / 1.00 (today's layout)
sidebar: minimum 300 (pages files 98, search 232, title 193)
sidebar: title min 193 nat 272 (panel 348, scale 1.00)
sidebar: page files min 98 nat 98 (panel 348, scale 1.00)
sidebar: page search min 232 nat 316 (panel 348, scale 1.00)

# 0.50 / 0.75
sidebar: minimum 150 (pages files 49, search 104, title 85)
sidebar: title min 85 nat 115 (panel 174, scale 0.50)
sidebar: page files min 49 nat 49 (panel 174, scale 0.50)
sidebar: page search min 104 nat 134 (panel 174, scale 0.50)

# 0.50 / 2.00 — the saved 348 design px is 174, below the 202 px minimum
sidebar: title stacked (panel 174, scale 0.50)
sidebar: minimum 202 (pages files 60, search 182, title 99)
sidebar: title min 99 nat 129 (panel 202, scale 0.50)
sidebar: page files min 60 nat 60 (panel 202, scale 0.50)
sidebar: page search min 182 nat 266 (panel 202, scale 0.50)

# 2.00 / 0.75
sidebar: minimum 600 (pages files 183, search 416, title 333)
sidebar: title min 333 nat 453 (panel 696, scale 2.00)
sidebar: page files min 183 nat 183 (panel 696, scale 2.00)
sidebar: page search min 416 nat 542 (panel 696, scale 2.00)

# 2.00 / 2.00 — the saved 348 design px is 696, below the 792 px minimum
sidebar: title stacked (panel 696, scale 2.00)
sidebar: minimum 792 (pages files 226, search 716, title 383)
sidebar: title min 383 nat 516 (panel 792, scale 2.00)
sidebar: page files min 226 nat 226 (panel 792, scale 2.00)
sidebar: page search min 716 nat 1046 (panel 792, scale 2.00)

# 1.00 / 1.50 — at the review's ~150 % boundary
sidebar: title stacked (panel 348, scale 1.00)
sidebar: minimum 333 (pages files 107, search 295, title 155)
sidebar: title min 155 nat 206 (panel 348, scale 1.00)
sidebar: page files min 107 nat 107 (panel 348, scale 1.00)
sidebar: page search min 295 nat 421 (panel 348, scale 1.00)
```

The four-corner pill arithmetic:

| scale | text | pill outer | title budget |
| --- | --- | --- | --- |
| 0.50 | 0.75 | 135 | 18 |
| 0.50 | 2.00 | 203 | 12 |
| 2.00 | 0.75 | 540 | 18 |
| 2.00 | 2.00 | 810 | 12 |

At 1.00 / 1.00 the pill is the unchanged 270 px and the budget the unchanged
14 characters. **[observed]** (The 2.00 / 0.75 budget stays 18 because the
pill also doubles with the scale while its text is 36 px; the text multiplier
grows the pill only up to 1.5×, so 2.00 / 2.00 drops to 12.)

### Broadway note

`gtk4-broadwayd` with no browser client never runs the frame clock, so a paned
position set after the first map is not allocated (the `position` property
changes, the child allocation does not). The panel logs above are therefore
from short native scratch runs, not Broadway. The app itself uses the same
allocation path on a real display. **[observed]**

### API citations

- **[read]** `gtk4-0.11.5:src/auto/widget.rs:1000` — `measure`.
- **[read]** `gtk4-0.11.5:src/auto/widget.rs:240` — `create_pango_layout`.
- **[read]** `gtk4-0.11.5:src/auto/box_.rs:362` — `insert_child_after`.
- **[read]** `pango-0.22.9:src/auto/layout.rs:273` — `pixel_size`.
- **[read]** `glib-0.22.11:src/object.rs:2199` — `connect_notify_local`, used
  for the sidebar's `width` notify (already used for quick open in M2t).
- **[read]** `gtk-4.22.4:gtk/gtkpaned.c:1140-1159` — a paned position set after
  the initial allocation is respected on the next size allocation; the
  Broadway note above is about the missing frame, not the paned.



## Needs a hand test

Claude's screenshots and clicks, please:

1. **Scale 2.00, text 1.00, normal window:** header, ☰, tab strip, new-tab
   and window buttons; open enough tabs to collapse to the overflow pill.
2. **Scale 0.50, text 0.75:** everything still legible and inside its pill,
   row and field; no cut-off descenders.
3. **Scale 2.00, text 2.00:** the sidebar's title/segments, a tree row, the
   search page (field + toggles + rows), quick open, the find bar, a banner,
   the status line, the close dialog and the ☰ menu. The menu should scroll
   inside the window; the quick-open panel should narrow to the window with
   its margins.
4. **Scale 0.50, text 2.00:** the opposite corner; text is larger than the
   scale, so rows and pills must be taller than their neighbours expect.
5. **Menu rows:** −/+ step each size, the value updates without the menu
   closing, and clicking the percentage resets that setting to 100 %.
6. **Alt+Z:** cycles the wrap state; the ☰ label changes to Automatic / On /
   Off; a long wrapped line has no numbers on its continuation rows.
7. **Live persistence:** change both new settings, quit, restart, and check
   that `config.toml` kept its comments and other keys.

### r1 additions

- **Sidebar at 0.50 / 2.00:** the Search page's outline, entry placeholder and
  refresh button all show; the panel is 202 px, not the saved 174, and nothing
  is clipped. The Files page and the title row fit too.
- **Sidebar at 2.00 / 2.00:** the panel is 792 px and the Search page's 716 px
  minimum fits with its outline; the refresh button is whole.
- **Title at 2.00 / 2.00 and 0.50 / 2.00:** the Files | Search switch is on its
  own row under the project name; the name shows at least eight characters.
  Widen the window or lower the text and it moves back beside the name.
- **Tabs at 2.00 / 2.00:** `wrap.txt` keeps a clear gap before the pill outline
  and the ✕; a longer name ends in `…` inside the padding. The three pills do
  not overlap on the strip.
- **Menu rows:** the three View size rows start at the same left padding as
  **Word Wrap** and the other rows, their labels line up, and the −/value/+
  group sits at the right with a clear gap from the label.
- **Saved width below the minimum:** with `sidebar_width = 300`, run at
  0.50 / 2.00; the panel shows at 202 and `config.toml` still says 300. Drag
  the divider wider; the new width is written.

## Deviation to record

Before reading `CLAUDE.md`'s “no git commands at all” rule I ran one read-only
`git log --oneline` to see which part the working tree followed. No other git
command ran, and nothing was staged, committed or changed by it. **[observed]**

## Outside this part's files

- M2e's Settings window should host these three rows eventually; the ☰ rows
  are the temporary home the brief asks for.
- The historical M1a note still says “scale (0.50–1.00)”. It is a record of
  that part, not current documentation, so it was left alone.
- No dependency was added.
