# M2b — quick open and find in files

Date: 2026-12-01. Base: `main` at `2fce7b6` (M2a), as the brief says. **No git
command was run.** Replace in files (M2b2) is not here; M2b only searches and
opens.

Unless a line is marked **[observed]** or **[inferred]**, a statement about the
code, a crate or a specification is **[read]** from this repository, the pinned
crate sources named in the citations, or the brief.

`scripts/check.sh` prints `all checks passed` (fmt, clippy `-D warnings`, tests,
release build, `cargo deny`). `cargo test --workspace` is **240 passed**: 136
`gt-core`, 12 `gt-save-root`, 92 `gt-ui`, 0 ignored. (M2a was 206; M2b adds 31
`gt-core` tests and 3 `gt-ui` tests.)

After r1 it is **247 passed**: 141 `gt-core`, 12 `gt-save-root`, 94 `gt-ui`,
0 ignored. After r2 it is **261 passed**: 141 `gt-core`, 12 `gt-save-root`,
108 `gt-ui`.

## What landed

### 1. One walker (`gt-core`)

`crates/gt-core/src/walk.rs`:

- `Walk::spawn(root, WalkOptions) -> Walk` runs `ignore`'s `WalkBuilder` on a
  `gt-walk-*` thread and sends `WalkEvent::Batch(Vec<PathBuf>)` every 512 paths,
  then `WalkEvent::Done(WalkReport)`.
- The same rules as M2a's tree: `hidden(false)` (dotfiles in),
  `follow_links(false)`, `parents(false)` (root-down `.gitignore` only),
  `require_git(false)` (rules apply outside a git repository, as `Ignorer`
  does), nested `.gitignore`, the global excludes and `.git/info/exclude`.
  `.git` is always pruned by `filter_entry`.
- `show_ignored` turns `git_ignore`, `git_global` and `git_exclude` off; the
  tree's Show Ignored Files then walks the ignored entries too. Ripgrep's own
  `.ignore` files are always off: the tree reads `.gitignore` only, and the
  walker must agree with it.
- The cap is `MAX_FILES = 200_000`; the report carries `truncated`, and the
  popup shows “The list stops at 200,000 files.”
- Symlinks are **not listed at all**, not just not followed. A symlinked folder
  could otherwise appear as a file that cannot open; the tree still follows
  symlinked folders lazily, one click at a time.
- `cancel()` (and `Drop`) stops the thread at the next entry; `walk_with` is
  the loop the tests drive without a channel, and `builder` is shared with
  find in files.

`crates/gt-core/src/ignored.rs` gains `with_global_for_test` (test-only) so the
walker/`Ignorer` agreement test never reads the developer's own global ignore
file.

### 2. Quick open

`crates/gt-core/src/quick_open.rs`:

- `rank(query, &[Candidate], limit) -> Vec<Ranked>` wraps `nucleo-matcher`:
  `Pattern::parse`, `score`, then `indices` for the returned rows only.
  `rank_paths` is the same matcher over `&[String]` with open-tab and recent
  sets, so the UI does not build 100,000 `Candidate`s per keystroke.
- Order: fuzzy score (plus a small +20 open-tab / +10 recent boost), then a
  file-name hit over a folder-only hit, then shorter path, then
  `project::compare_names`.
- `Ranked` carries `positions` (character indices), `name_start`, `name()` and
  `folder()` for the popup.
- `split_query` reuses `cli::split_position` (now `pub`): `name:42` and
  `name:42:7` are the command line's rules, not a second parser.

`crates/gt-ui/src/quick_open.rs`:

- A centred panel (token width 720 design px) in an overlay over the body, on
  a translucent backdrop; the backdrop's click closes it, Escape closes it,
  Up/Down move, Enter opens.
- A `gtk::ListView` over a `gio::ListStore` of rows: name, then the folder
  dimmed, with matched characters bold through a `pango::AttrList`.
- Empty query: open tabs in tab order, then recent files inside the project
  (deduplicated).
- No project: tabs and recents only, plus “Open a folder to search all its
  files.”
- The file list is kept for the window. It is cleared on a project change, a
  Show Ignored Files change, every tree monitor event, and re-walked when it is
  older than 30 s. Walk batches extend the list and re-rank at most every 80 ms.
- Ranking runs on a short-lived `gt-rank` thread after a 30 ms typing pause; a
  generation number discards a late result. Logs:
  `quick-open: walked N file(s)` and
  `quick-open: ranked N path(s) for "q" in X ms (Y shown)`.

### 3. Find in files

`crates/gt-core/src/search.rs`:

- `spawn(root, query, SearchOptions, overrides) -> Search` runs a `gt-search`
  thread, walks the project with the shared `walk::builder`, and uses
  `grep-searcher` + `grep-regex`.
- `SearchOptions { regex, case_sensitive, whole_word, show_ignored }`; the
  default is the find bar's: case-insensitive, literal, whole word off.
- `BinaryDetection::quit(0)`, files over 16 MiB skipped, unreadable files
  counted. `MAX_MATCHES = 10_000`; `SearchReport` carries `truncated`,
  `cancelled`, `walk_truncated` (the walker's 200,000-file cap) and the three
  skip counts.
- Each `SearchEvent::File(FileMatches)` carries the relative path and one
  `Match` per occurrence: 1-based line, the line text, and character offsets
  (`start`, `end`) for GtkTextIter and Pango.
- `overrides: HashMap<PathBuf, String>` is searched instead of disk for those
  paths; leftovers after the walk (ignored or new files inside the project)
  are searched from their buffer text too. A modified tab outside the project
  is not part of a project search.
- Cancellation is checked per file and inside the sink; a new query drops the
  old handle, which cancels it.

`crates/gt-ui/src/sidebar.rs`:

- The title row gains a **Files | Search** pair of `gl-segment` toggle buttons;
  the panel keeps its frame, outline, collapse animation and width.
- The Search page has the query entry, three toggles (match case, whole word,
  regex), a summary line with **Search again**, an error line under the field,
  and a `gtk::ListView` over a `gtk::TreeListModel` (file rows auto-expanded,
  one row per match with “line: text” and the match bold + accent).
- Typing waits 250 ms; Enter searches at once; `search.find-in-files` fills the
  field from a one-line selection, expands the sidebar if collapsed, and
  switches pages.
- File rows toggle on activation; a match row opens (or raises) the file and
  selects the match. The file-row right-click menu reuses `tree.open`,
  `tree.copy-path` and `tree.show-in-files`.
- `search.next-result` / `search.previous-result` step the flat match list in
  order and wrap; the tree selection follows.
- Results never update live. The summary says “Searching…”, then
  “142 matches in 18 files”, plus “stopped at 10,000 matches” and skipped
  counts. The log line is
  `search: 142 matches in 18 files in 85 ms`.
- Without a project the page says “Open a folder to search it.” with
  **Open Folder…**.

### 4. Carried over

1. **Several files at start-up.** `Tab::loading`/`loaded` are now part of the
   pristine test through `untitled_is_pristine` (`window.rs`), so a tab with a
   load in flight cannot be reused. **[observed]** `gimbal-text a.txt b.txt`
   logs two tabs and two `file: loaded` lines (below).
2. **Monitors after a parent collapses.** `Sidebar::set_folder_expanded` is the
   one place for expand/collapse bookkeeping. Collapsing removes the folder and
   every expanded folder below it from `expanded` and drops their monitors;
   their stores stay, so re-expanding merges.
3. **Reveal on an off-screen row.** `reveal_step` calls `set_folder_expanded`
   after `set_expanded`, so the watch, the `expanded` set, the `fresh` marker
   and the re-read happen even when the row was never bound. It is safe twice.

## Decisions and deviations

1. **`.git` is always skipped, including with Show Ignored Files.** The brief
   says “`.git` is always skipped”; the tree still shows it dimmed with
   `show_ignored`, which M2a chose from “shows everything”. Quick open and
   search never list the repository metadata.
2. **Symlinks are skipped entirely.** The brief requires `follow_links(false)`;
   leaving the link itself in the list would offer a folder as an unopenable
   file. The tree keeps its lazy symlink behaviour.
3. **The walker cap lives in `gt-core`; the UI says so.** `WalkReport::truncated`
   is shown as a line in the popup and logged; find in files stops after the
   same 200,000 walked files, and its summary says so. Separately, it caps
   matches at 10,000.
4. **Quick open's list is per window, not global.** Each window has its own
   `QuickOpen`, so a second window does not share a stale list.
5. **The empty query lists tabs before recents.** Recents are filtered to the
   project when one is open. Without a project, both are absolute paths.
6. **Ranking is a thread per query, not a pool.** After the 30 ms pause, one
   short-lived `gt-rank` thread computes the top 200; a generation and a cancel
   flag discard late results. At 50,000 paths the worst measured query was
   25 ms (below); nothing runs on the main loop.
7. **Find in files runs on a thread too.** The walk, the searcher and the
   channel are independent of GTK, and `async-channel` wakes the main loop.
8. **One row per match, not one per line.** A line with three hits is three
   rows, which is what next/previous steps through and what selects exactly one
   range. The file row still shows the file's total count.
9. **The search page's toggles are in-memory and separate.** `SearchOptions` is
   never written to `config.toml`; the find bar's `SearchPrefs` is untouched.
   Both default to case-insensitive, literal, whole word off.
10. **The match accent is read with `style_context().lookup_color`.**
    `style_context` and `lookup_color` are deprecated since GTK 4.10, but Pango
    attributes cannot name a CSS colour; the call is wrapped in
    `#[allow(deprecated)]` and reads the live theme's `accent_color`. A theme
    change is picked up on the next row bind, not live for rows already bound.
11. **Search again re-dispatches `search.find-in-files`.** No new command was
    invented: the button and Enter both end in the same `run_search`.
12. **A file row has no expander arrow.** Activation (double-click or Enter)
    toggles it, as the brief says; the tree's own expander is unchanged. An
    arrow is a one-line follow-up if it is wanted.
13. **The search summary calls `1 match` / `1 file` singular** and uses “·”
    before the cap and skip notes.
14. **`grep-matcher` is a direct dependency** only for the `Matcher` trait
    (`find_iter`), not for a second engine. `grep-searcher` 0.1.18 and
    `grep-regex` 0.1.15 need Rust 1.96, so 0.1.17/0.1.14 are pinned; both
    accept `grep-matcher ^0.1.8`, and 0.1.10 needs 1.96, so 0.1.9 is pinned.
15. **`SourceId::remove` is only called on a source that has not fired.** The
    first live run hit a panic in `glib::source::SourceId::remove` when a
    closed popup tried to remove an already-fired timeout. Each timeout now
    clears its own `RefCell` slot before doing its work; the stored source is
    then only removed while still pending.

## New crates

| crate | version | licence | reason |
|---|---|---|---|
| `async-channel` | `=2.5.0` | MIT OR Apache-2.0 | wakes the GTK main loop from the walker, search and ranking threads; `glib::MainContext::channel` is gone in glib 0.22 |
| `nucleo-matcher` | `=0.3.1` | MPL-2.0 | Helix's fuzzy matcher: score + matched character positions; `MPL-2.0` added to `deny.toml`'s allow list |
| `grep-searcher` | `=0.1.17` | Unlicense OR MIT | ripgrep's line searcher: binary detection, sinks, memory maps |
| `grep-regex` | `=0.1.14` | Unlicense OR MIT | Rust `regex` syntax through the same matcher family as `ignore` |
| `grep-matcher` | `=0.1.9` | Unlicense OR MIT | the `Matcher` trait (`find_iter`) that `grep-regex` implements |

Transitive additions (`encoding_rs`, `encoding_rs_io`, `memmap2`,
`unicode-segmentation`, `futures-core`, `event-listener*`, `concurrent-queue`,
`pin-project-lite`, `parking`, `rustversion`, `scopeguard`) pass
`cargo deny check`; `MPL-2.0` is the only new *licence*.

## API citations

- `ignore-0.4.33:src/walk.rs:552` — `WalkBuilder::new`; `:593` — `build`;
  `:756` — `follow_links`; `:874` — `hidden`; `:885` — `parents`; `:896` —
  `ignore`; `:910` — `git_global`; `:921` — `git_ignore`; `:932` —
  `git_exclude`; `:946` — `require_git`; `:1046` — `filter_entry`.
- `nucleo-matcher-0.3.1:src/lib.rs:174` — `Matcher::new`;
  `src/pattern.rs:443` — `Pattern::parse`; `:487` — `score`; `:517` —
  `indices`.
- `grep-searcher-0.1.17:src/searcher/mod.rs:79` — `BinaryDetection::quit`;
  `:643` — `search_path`; `:727` — `search_reader`;
  `src/sink.rs:124` — `Sink::matched`; `:216` — `Sink::finish`;
  `:359` — `SinkFinish::binary_byte_offset`.
- `grep-regex-0.1.14:src/matcher.rs:36` — `RegexMatcherBuilder::new`;
  `:45` — `build`; `:103` — `case_insensitive`; `:343` — `word`;
  `:351` — `fixed_strings`.
- `grep-matcher-0.1.9:src/lib.rs:69` — `Match`; `:94` — `Match::start`;
  `:629` — `Matcher::find_iter`.
- `async-channel-2.5.0:src/lib.rs:324` — `send_blocking`; `:673` — `recv`.
- `glib-0.22.11:src/source.rs:31` — `SourceId::remove` (panics on an
  already-fired source; see decision 15).
- `gtk4-0.11.5:src/auto/tree_list_model.rs:24` — `TreeListModel::new`
  (`autoexpand` in the second/third arguments); `src/auto/list_view.rs:135` —
  `scroll_to`.
- `pango-0.22.9:src/attr_int.rs:128` — `AttrInt::new_weight`;
  `src/attr_color.rs:20` — `AttrColor::new_foreground`;
  `src/attr_list.rs:32` — `AttrList::insert`.
- `gtk4-0.11.5:src/auto/style_context.rs:159` — `lookup_color` (deprecated
  since 4.10, still the only code-side theme lookup).
- `gt-core:crates/gt-core/src/walk.rs:59` — `Walk::spawn`; `:102` —
  `builder`; `:123` — `walk_with`; `:132` — `walk_with_limit`.
- `gt-core:crates/gt-core/src/quick_open.rs:81` — `rank`; `:94` —
  `rank_paths`; `:202` — `split_query`.
- `gt-core:crates/gt-core/src/search.rs:113` — `spawn`; `:142` —
  `search_with`; `:373` — the `Collector` sink.
- `gt-core:crates/gt-core/src/cli.rs:170` — `split_position` (now `pub`).
- `gt-ui:crates/gt-ui/src/quick_open.rs:386` — `start_walk`; `:511` —
  `rank_now`; `:595` — `show_paths`.
- `gt-ui:crates/gt-ui/src/sidebar.rs:606` — `apply_page`; `:623` —
  `set_page`; `:650` — `find_in_files`; `:683` — `run_search`; `:794` —
  `finish_search`; `:850` — `build_search_factory`; `:991` — `search_step`;
  `:1916` — `set_folder_expanded`.
- `gt-ui:crates/gt-ui/src/window.rs:1062` — `files_changed`; `:1072` —
  `find_in_files`; `:1533` — `open_match_at`; `:3508` —
  `untitled_is_pristine`.

## Verified

- **[observed]** `./scripts/check.sh` → `all checks passed`; 136 + 12 + 92 =
  240 tests passed. `cargo deny` reports the new MPL-2.0 allowance as used.
- **[observed]** a scratch launch on `/tmp/gimbal-text-m2b/project` with
  scratch `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `XDG_DATA_HOME`,
  `GIMBAL_LOG=1`, stopped by PID after at most 5 s, driving only app actions:
  - `gimbal-text a.txt b.txt`: two tabs and two `file: loaded` lines, so the
    M1 start-up bug is fixed (carry-over 1). **[observed]**
  - `search-quick-open` walked the 7-file project, logged
    `walked 6 file(s)`, and a second invocation logged `closed` without a
    panic (after the `SourceId` fix). **[observed]**
  - `search-find-in-files` logged `sidebar: page search`; with no selection
    and an empty field it did not search, as designed. **[observed]**
  - `view.show-ignored` logged `ignored files are shown`; the next
    `search-quick-open` walked again and found 4 files instead of 3
    (`a.log` included). **[observed]**
  - writing `new.txt` in the project made the next `search-quick-open` walk
    again and find 5 files; the tree monitor invalidated the quick-open list.
    **[observed]**
  - `project.reveal-active-file` on `src/deep/b.txt` logged one `read` for
    each of `src` and `src/deep`, `watching 3 folder(s)`, then
    `revealed …/src/deep/b.txt`; no folder was read twice (carry-over 3).
    **[observed]**
- **[observed]** find in files on `/tmp/gimbal-text-m2b/project` (a temporary
  local test hook set the entry text; it was removed before this return):
  `search: 3 matches in 2 files in 1 ms`, then `search.next-result` opened
  `a.txt:1` and `search.previous-result` wrapped to `src/b.txt:1`. The search
  page, result tree, summary and next/previous commands all ran without a
  panic. **[observed]** These lines are **the model, not the screen**: the
  summary and the hits were right, but r2 below shows that the rows' widgets
  were never bound with text.
- **[observed]** every scratch launch used only `/tmp/gimbal-text-*`, a
  scratch XDG tree, ran for at most 10 s and was stopped by its PID. No
  pointer, keyboard or compositor injection was used.
- **[inferred]** the typing, clicking, toggle and selection paths below were
  not exercised because coding agents may not inject input; the engine and
  every pure piece have unit tests.

## Timing on a large scratch tree

**[observed]** A generated tree at `/tmp/gimbal-text-m2b/big`: 500 folders ×
100 files, plus one `zebra.txt` per folder, **50,500 files** in total. Timed
with a scratch release-mode harness (not committed) that links `gt-core`:

| operation | first result | complete |
|---|---|---|
| walk, 50,500 paths | 1.0 ms (first batch) | **30.5 ms** |
| rank `zeb`, 50,500 candidates | — | **1 ms** (200 shown) |
| rank `dir4/fi` | — | **25 ms** |
| rank empty query (not used by the popup) | — | 75 ms |
| search `zebra` (500 files) | 0.4 ms (first file) | **164 ms** |
| search `needle` (10,000 cap) | 0.4 ms | **43 ms**, `truncated: true` |

**[observed]** The debug-build app on the same tree logged
`quick-open: walking …` at 1.486 s and `quick-open: walked 50500 file(s)` at
1.541 s: **about 55 ms** to fill the list, in a debug build.

**[inferred]** Typing stays smooth: ranking never touches the main loop, the
worst measured 50,000-path query is 25 ms on a `gt-rank` thread, batches
re-rank at most every 80 ms, and the popup only shows the top 200. The log
line `quick-open: ranked N path(s) … in X ms` is the number to check on the
machine.

## r1 — the panel width, highlight offsets, long lines

Date: 2026-12-01, after `M2b-review.md`. The M2b working tree was kept; **no git
command was run**, and only the files the brief lists changed. `scripts/check.sh`
prints `all checks passed`; **247 tests** (141 `gt-core`, 12 `gt-save-root`, 94
`gt-ui`).

### 1. The panel fits its width (`sidebar.rs`, `look/css.rs`)

- **`Sidebar::new`.** The outer `gtk::Stack` and the inner search stack are
  `hhomogeneous(false)` with `interpolate_size(true)`. GTK then measures only
  the visible page (`gtkstack.c:gtk_stack_measure`), so the hidden page cannot
  set the panel's width. **[read]**
- **The Search field.** The entry keeps `hexpand(true)` and now has
  `width_chars(4)` and `max_width_chars(10)`. Its minimum is four characters
  instead of sixteen, and hexpand still gives it the spare width in a wider
  panel. **[read]**
- **The toggles.** `Aa`, `ab` and `.*` stay as labels, but `.gl-field-toggle`
  is now an icon-sized 24 px square (design token `ICON_HEADER_SMALL`) with a
  `gap-s` left margin; the old 44 px pill was what pushed the row past 300.
  **[read]**
- **Search again.** It is `view-refresh-symbolic` in a new `.gl-search-again`
  24 px icon button with the same tooltip and an accessible label. The summary
  label still expands and ellipsizes. **[read]**
- **The title row stays one row.** The project name ellipsizes first and takes
  the spare width, the `Files | Search` switch keeps its natural size, and
  `gl-icon-slot` reserves the collapse button's 48 px square with nothing under
  it. I kept the switch beside the title because the measured title-row
  minimum stays below the 262 px content box at 300; it did not need its own
  row. The entry and toggles also fit beside each other at 300, so the toggles
  stayed on the field's row. **[observed]**
- **Measuring.** `Sidebar::measure_pages` runs after the next layout from
  `set_scale`, `set_page` and `set_project`, and logs on `log_verbose`
  (`GIMBAL_LOG=1`): `sidebar: page <files|search> min <n> nat <n> (panel <px>,
  scale <x>)`. The panel is the overlay's width, the full 348 px, not the
  panel's 310 px content box. **[observed]**

Live scratch run (`/tmp/gimbal-text-m2br1`, scratch `XDG_*`, stopped by PID):

```
# saved width 348, scale 1.00
sidebar: title min 193 nat 272 (panel 348, scale 1.00)
sidebar: page files min 98 nat 98 (panel 348, scale 1.00)
sidebar: page search min 232 nat 316 (panel 348, scale 1.00)

# saved width 300, scale 1.00
sidebar: title min 193 nat 272 (panel 300, scale 1.00)
sidebar: page files min 98 nat 98 (panel 300, scale 1.00)
sidebar: page search min 232 nat 316 (panel 300, scale 1.00)

# saved width 348, scale 1.50
sidebar: title min 289 nat 409 (panel 522, scale 1.50)
sidebar: page files min 145 nat 145 (panel 522, scale 1.50)
sidebar: page search min 349 nat 475 (panel 522, scale 1.50)
```

Every minimum is below its panel width (and below the content box: 310 at 348,
262 at 300, 465 at 522); the title row's 193 px minimum at scale 1.0 is the
common row that could have overflowed before. The Search page's natural width is 316 at scale 1.0,
so at 300 the entry and toggles shrink; the minimum, not the natural width, is
what decides whether anything is clipped. **[observed]**

**Scale 1.5 is outside the product setting.** `gt-core`'s `MAX_SCALE` is 1.00
(`crates/gt-core/src/config.rs:14`), so a config of `scale = 1.5` is clamped
with a warning and cannot produce the brief's 1.5 run. For the measurement I
temporarily raised only that constant to 1.50, built, ran with `scale = 1.5`,
then put `1.00` back before `scripts/check.sh`; the final tree is unchanged. If
1.5 should be a supported scale, `MAX_SCALE` needs a real change outside this
brief.

### 2. Highlight ranges in bytes (`sidebar.rs`, `quick_open.rs`)

- **One helper.** `gt_core::search::char_range_to_bytes(text, start, end)`
  clamps both ends to the text and walks `char_indices`, so a character is
  never split. It is used by both attribute builders; character offsets stay
  in `Match`, `SearchRow`, `SearchHit` and the `GtkTextIter` calls. **[read]**
- **`sidebar::match_attributes`.** It now takes the whole `{line}: {text}`
  label text and character offsets into it; the widget-free half,
  `match_attributes_with`, does the conversion, then Pango gets byte indices.
  The `line: ` prefix arithmetic and the long-line window are both in character
  space before the conversion. **[read]**
- **`quick_open::bold_attributes`.** It still merges adjacent character
  positions, then converts each merged range to bytes before
  `set_start_index`/`set_end_index`. **[read]**
- **Tests.** `search::char_ranges_become_byte_ranges_at_multibyte_characters`
  covers ASCII, `café needle`, an emoji, CJK, a match at the end and clamping.
  `sidebar::match_attributes_use_byte_offsets_after_a_non_ascii_prefix` covers
  the `line: ` prefix with `café` inside the text.
  `quick_open::bold_ranges_use_byte_offsets_after_a_multibyte_prefix` covers a
  non-ASCII folder/name prefix. **[observed]**

### 3. Show the match on long lines (`gt-core/src/search.rs`, `sidebar.rs`)

- **`search::shown_line(text, start, end)`** is pure: it drops the leading
  indentation, shows a short line whole, and for a long line starts
  `SHOWN_BEFORE` (24) characters before the match with a leading `…` and stops
  at `SHOWN_MAX` (200) characters. It returns the showable text and adjusted
  character offsets; a character is never split. `tooltip_line` cuts at
  `TOOLTIP_MAX` (1,000) characters. **[read]**
- **`sidebar::build_search_factory`** binds the trimmed text, calls
  `match_attributes` with the adjusted offsets, and puts `tooltip_line` on the
  row. `SearchRow::Match` and `SearchHit` keep the original `Match` offsets, so
  `activate_search` and `search.next-result` still open the original range.
  **[read]**
- **Tests.** `a_short_line_is_shown_whole`,
  `a_deeply_indented_line_loses_its_indentation`,
  `a_match_far_along_a_long_line_gets_a_window_around_it`,
  `a_tooltip_line_stops_at_a_thousand_characters`. **[observed]**
- **Live run.** The scratch project had `src/accented.txt` with `café needle`
  and `src/long.txt` with `a` × 5,000 + `needle` + `b` × 4,994. The rows logged
  (byte ranges are inside `"line: text"`, so they are what Pango receives):

```
search: row src/long.txt:1 chars 5000..5006 bytes 30..36 shown "…aaaaaaaaaaaaaaaaaaaaaaaaneedlebbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
search: row src/accented.txt:1 chars 5..11 bytes 9..15 shown "café needle"
search: 2 matches in 2 files in 1 ms
```

  The long row starts with `…` and has 24 `a`s before `needle`; the accented
  row's `needle` starts at byte 9, after `café`'s two-byte `é`, not at
  character 8. **[observed]** These `search: row` lines come from
  `add_file_matches`, when a row enters the model, **not from the screen**;
  r2 adds `search: bound` at the factory's bind.

### 4. The wrong hand-test line

Carry-over 2's line in the list below now says `deep` comes back **collapsed**.
`TreeListModel` frees a row's children when it collapses; the folder's watch
was dropped with them, so the code is right. **[read]**

### Debug-only query hook

`Sidebar::schedule_test_query` is compiled only under `cfg(debug_assertions)`.
Fifty milliseconds after a project is set it reads `GIMBAL_TEXT_TEST_QUERY`,
switches to Search, fills the field and runs the search. A release build
contains no branch that reads the variable. The live run above used it because
coding agents may not inject keyboard input. **[read]**

### r1 API citation

- `gtk4-0.11.5:src/auto/stack.rs:186` — `set_hhomogeneous`; `:194` —
  `set_interpolate_size`; `src/auto/widget.rs:1000` — `measure`.
- `gtk-4.22.4:gtk/gtkstack.c:2836` — non-homogeneous stacks measure only the
  visible child.

## r2 — the search rows are drawn

Date: 2026-12-01, after `M2b-review.md`. The M2b-r1 working tree was kept; **no
git command was run**. Only `crates/gt-ui/src/sidebar.rs`,
`crates/gt-ui/src/quick_open.rs` and this note changed. `scripts/check.sh` prints
`all checks passed`; **261 tests** (141 `gt-core`, 12 `gt-save-root`, 108
`gt-ui`).

### The cause

`search_list`'s model is a `gtk::TreeListModel` created with `passthrough =
false`, so `list_item.item()` is a **`gtk::TreeListRow`**, not the
`glib::BoxedAnyObject` that holds a `SearchRow`. `build_search_factory`'s bind
called `search_row_of(&item)` on the wrapper; it returned `None`, bind returned
early and every label stayed empty. The right-click handler made the same
mistake, so the file-row menu never opened. `activate_search` was already right
because it calls `tree_row.item()` first. **[read]**

### Fixes

1. **Unwrap the `TreeListRow`.** The bind and the right-click handler both
   downcast `list_item.item()` to `gtk::TreeListRow`, then call `item()` before
   `search_row_of`. The factory now follows M2a's tree factory exactly.
2. **Indent match rows.** `SearchRow::Match` carries the file's `relative`
   path (also used by the new bind log). Bind sets the row box's
   `margin_start` to `tree_row.depth() * scaled(GAP_M, scale)`, so a match sits
   under its file row at the same depth step as the project tree.
3. **A UI test that reads bound widgets.** `sidebar::tests::
   search_rows_bind_their_labels_and_match_attributes` builds a `Sidebar`, adds
   two `FileMatches` (one with `café needle`), shows the results page, puts the
   overlay in a realised `gtk::Window`, runs the main loop until the list binds,
   then walks the widget tree for `gl-search-line` labels. It asserts:
   - `src/notes.md`, then `1: café needle`, then `a.txt`, then `2: needle`;
   - the second label's weight attribute covers bytes **9..15** of the whole
     `1: café needle` text (three for `1: ` and six for `café `, whose `é` is two
     bytes).

   The test uses `#[gtk::test]`, which runs GTK tests on its main thread. On
   this machine a display is present; if a gate has no display, GTK's own test
   harness stops at initialisation rather than silently skipping.
4. **Log at bind.** Bind now writes, at `log_verbose`:
   `search: bound <relative>` for a file row and
   `search: bound <relative>:<line> "<shown>"` for a match row.
5. **Quick open, checked the same way.**
   `quick_open::tests::quick_open_binds_ranked_rows_and_their_bold_ranges`
   ranks `src/café.rs`, `src/main.rs` and `docs/maintenance.md` for `cafe`,
   binds the real factory in a realised window, finds the `café.rs` name label,
   and asserts its bold attribute covers bytes **0..5** (four characters, five
   bytes because of `é`). The folder label `src` is bound too. Quick open's
   plain `ListStore` was already right; the test is the guard the brief asked
   for.

### Live run

A scratch native run on `/tmp/gimbal-text-m2t-r1/project` (the same scratch
project as the r1 below; separate `XDG_*` tree, `GIMBAL_LOG=1`,
`GIMBAL_TEXT_TEST_QUERY=needle`, stopped by PID after 3 s) logged one `bound`
line for every row on screen:

```
search: bound a.txt
search: bound a.txt:1 "needle in another file"
search: bound src/notes.md
search: bound src/notes.md:1 "café needle here"
```

The file rows show their relative path and count `1`; the match rows show
`1: needle in another file` and `1: café needle here`, with `needle` bold and
accented. **[observed]**

Broadway was used for the earlier r1 look checks, but a Broadway server with no
browser client never runs the frame clock, so a paned position set after the
first map is not allocated. The r2 bind lines above, and the panel measurements
in the M2t r1 note, therefore come from short native scratch runs (scratch
`XDG_*`, no input injection, stopped by PID).



## Needs a hand test

Copy these into `TESTING-BACKLOG.md`:

- **Ctrl+P:** type `main`, see `src/main.rs` above `docs/maintenance.md`, with
  the matched letters bold and the folder dimmed; Up/Down wraps, Enter opens, a
  single click opens the clicked row, and Escape or a click outside closes.
- **Quick open line suffix:** `main.rs:42` and `main.rs:42:7` open at that
  line/column; a real file whose name contains `:12` is not split.
- **Empty quick open:** open tabs first, then recent files inside the project;
  no duplicates.
- **No project:** Ctrl+P lists tabs and recents and shows “Open a folder to
  search all its files.”
- **Quick-open list:** a create/delete/rename in the tree clears and re-walks
  it; Show Ignored Files re-walks it; 30 s later the next open walks again;
  with more than 200,000 files the “stops at 200,000” line appears and a search
  says it stopped after 200,000 files.
- **Ctrl+Shift+F:** the sidebar expands if collapsed, the Files | Search
  switch shows Search, and a selected word fills the field.
- **Search typing:** pause 250 ms or press Enter; “Searching…” becomes the
  count; file rows are expanded with counts; a match row is “line: text” with
  the hit bold and accented.
- **Toggles:** match case, whole word and regex behave independently of the
  find bar; an unsupported pattern such as `(?=x)` shows the error under the
  field; the field's tooltip says Rust syntax.
- **Selecting a match:** a single click opens the file (or its tab), scrolls to
  the line and selects exactly the match; a single click on a file row toggles
  it.
- **Right-click a file row:** Open, Copy Path, Show in Files.
- **F8 / Shift+F8:** step through every match across files in order and wrap;
  the tree row follows.
- **Modified tab:** change a file without saving; find in files finds the
  buffer's text and the old disk text is absent; the line and highlighting
  match the tab.
- **Search again:** results do not update on their own after an external
  change; the button (or Enter) re-runs.
- **Skips:** a binary file and a file over 16 MiB are absent and counted; a
  10,000-match search says it was cut short.
- **Carry-over 1:** `gimbal-text a.txt b.txt` makes two tabs; Gimbal Files'
  Open With on several files opens them all.
- **Carry-over 2:** expand `src/deep`, collapse `src`, and watch the log drop
  the watches for both (`watching N folder(s)`), then re-expand `src`: it
  re-reads cheaply and `deep` comes back **collapsed**, because
  `TreeListModel` frees a row's children when it collapses and its watch was
  dropped.
- **Carry-over 3:** with the tree scrolled away and `src` collapsed,
  Reveal Active File on `src/deep/b.txt` expands it and scrolls to it.
- **Theme change:** with results on screen, change the accent colour; the next
  bind uses the new accent (rows already bound keep the old one).

### r1 additions

- **Panel width:** at the default width, at 300 and (if the product scale ever
  allows it) at 1.5, the panel's outline shows on all four sides on both pages;
  nothing is cut off at the right.
- **Title row:** the collapse button sits in its reserved slot with an empty
  area under it, never on top of `Files`; shrinking the window ellipsizes the
  project name before the switch or the slot.
- **Search field at 300:** the entry shrinks, the three compact toggles and the
  `view-refresh-symbolic` **Search again** button stay inside the panel; the
  summary ellipsizes.
- **Accented highlighting:** search `needle` over a file containing
  `café needle`; exactly `needle` is bold and accented, and quick open shows
  the matched letters of a path like `café/main.rs` in the right place.
- **Long line:** search `needle` in a 10,000-character line; the row shows a
  leading `…`, about 24 characters before the match, and the original
  `line:column` still opens at the match. Hovering the row shows the untrimmed
  line, cut at 1,000 characters.
- **Emoji and CJK:** a match after an emoji or CJK text is accented exactly;
  no half-character glyph gets a different weight.

### r2 additions

- **Rows are drawn:** run a search; every file row shows its relative path and
  count, and every match row shows `line: text`. A row is never blank. The log
  has one `search: bound …` line per file row and per match row on screen.
- **Indentation:** a match row is indented under its file row; a file row starts
  at the panel's left edge.
- **Right-click a file row:** Open, Copy Path and Show in Files appear; before
  r2 nothing happened because the handler read the `TreeListRow` wrapper.
- **Quick open bold:** type `cafe`; `café.rs` is listed with the four matched
  characters bold, and its `src` folder is dimmed.

## Files

- `Cargo.toml`, `Cargo.lock`
- `deny.toml` (`MPL-2.0` only)
- `crates/gt-core/Cargo.toml`
- `crates/gt-core/src/lib.rs`
- `crates/gt-core/src/walk.rs` (new)
- `crates/gt-core/src/quick_open.rs` (new)
- `crates/gt-core/src/search.rs` (new)
- `crates/gt-core/src/ignored.rs` (test helper only)
- `crates/gt-core/src/cli.rs` (`split_position` made `pub`)
- `crates/gt-core/src/command.rs`
- `crates/gt-core/src/config.rs`
- `crates/gt-ui/Cargo.toml`
- `crates/gt-ui/src/main.rs`
- `crates/gt-ui/src/quick_open.rs` (new)
- `crates/gt-ui/src/sidebar.rs`
- `crates/gt-ui/src/window.rs`
- `crates/gt-ui/src/app.rs`
- `crates/gt-ui/src/look/tokens.rs`
- `crates/gt-ui/src/look/css.rs`
- `docs/notes/M2b.md` (this file)

`TESTING-BACKLOG.md` was not edited; the hand-test list above is for Claude to
copy. Nothing outside this list was changed.
