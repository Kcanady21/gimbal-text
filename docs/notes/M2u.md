# M2u — Window opacity and high-contrast reading colours

## What changed

- **[read]** The `opacity` setting (0.50–1.00, default 0.85) now has a control.
  The ☰ View section has an **Opacity** row: a `gtk::Scale` from 50 % to 100 %
  in 5 % steps, drawing its value as a percentage. It sits below the Pane Gap
  row, inside a new small **Appearance** label that also groups the three size
  rows and Pane Gap.
- **[read]** Moving the scale previews the new translucency in every window at
  once through `Look::set_opacity`, which regenerates the one stylesheet and
  updates each window's blur value. The config is written once the movement
  settles (250 ms debounce), through `view.set-opacity`; the command itself
  always applies and persists.
- **[read]** The new commands are `view.set-opacity (value)` (a decimal
  0.50–1.00, rounded to 0.05), `view.opacity-up`, `view.opacity-down` and
  `view.opacity-reset` (to 0.85). None has a default shortcut.
- **[read]** At 100 % the blur effect stays attached but its region is
  removed by the existing `Blur` path (`opacity >= 0.9995`), so it costs
  nothing visible. This is the "skip it at 100 %" option, done inside the look
  module rather than around it.
- **[read]** `reading_colors` is a new setting with three values: `theme`
  (default), `gray` and `paper`. `theme` keeps today's generated `gimbal`
  scheme or the chosen `color_scheme`; `gray` and `paper` force the editor to
  a fixed high-contrast scheme and ignore `color_scheme` until it is back on
  `theme`.
- **[read]** `look/scheme.rs` now writes three schemes: `gimbal`,
  `gimbal-gray` and `gimbal-paper`. All three are filtered out of the scheme
  chooser. The reading schemes use the theme only for hue/saturation: every
  foreground is moved in HSL lightness until it reaches WCAG AA, and their
  base background/text are fixed tokens.
- **[read]** Reading colours change **only the editor**. The header, sidebar,
  menus and pane title bars keep following the theme. Every editor view gets
  `gl-reading-gray` or `gl-reading-paper`, which paints the view, its text
  area, both gutters and its scroller with the fixed, fully opaque background.
  The scheme's `text` style also carries that background, so the opacity bar
  never makes the reading page translucent. In a split, the scheme is applied
  to every tab and logged per view.
- **[read]** The ☰ View section has a **Reading Colours** row with three
  segmented toggles — **Theme**, **Light on Gray**, **Dark on White** — in the
  menu's existing segmented look, with the current choice marked. The commands
  are `view.reading-colors (value)` and the cycling
  `view.reading-colors-next`; neither has a default shortcut.
- **[read]** While a reading scheme is active, every manual Syntax Colours row
  (including Follow desktop) is shown but insensitive, with the tooltip
  "Reading colours are on". It becomes usable again on `theme`.
- **[read]** The pane title bar is slimmer. Its ✕ has a new
  `ICON_PANE_CLOSE` token (20 design px), the vertical padding is `GAP_S / 2`
  (4 px) above and below, and the bar's height is
  `max(allocated text line, ICON_PANE_CLOSE) + 2 × GAP_S / 2`. The header
  pills keep `ICON_TAB_CLOSE` (28 px).
- **[read]** The focused pane bar now has a clearly visible accent tint,
  `alpha(@accent_bg_color, 0.35)`, with the window foreground as its title
  colour. The close button is a true circle: a 20 px box with a 2 px outline
  and a 16 px glyph at 100 %, so it keeps a comfortable 20 px click target.
- **[read]** `tile_bar_height`, `stuck_geometry`, the minimum pane height, the
  drag pictures and the split tests all derive from that height; no separate
  "44 px" constant remains.

## Decisions

- **Saving after a drag, not per step.** The slider's `value-changed` previews
  live and starts a 250 ms one-shot. Only the last timer still sees its own
  value on the scale, so one command run writes the settled value. A keyboard
  step or a click on the trough behaves the same way. The command path itself
  remains the complete operation for scripts.
- **Opacity is rounded in one place.** `round_opacity` clamps to the config's
  range and rounds to 0.05 before either previewing or saving; the command's
  decimal range is the same 0.50–1.00, so a typed value gets the config's
  validation.
- **The reading schemes paint their own background.** Both the scheme's
  `text` style and a CSS rule set the fixed background. The scheme is what
  GtkSourceView uses for the text area; the CSS class also covers the
  scroller and the gutters, so no translucent strip remains. A fourth
  alternative — relying on the window's opacity — was rejected because the
  brief wants legibility.
- **AA with headroom.** Colours are adjusted to 4.6:1, not exactly 4.5:1, so
  rounding to 8-bit hex cannot leave a value at 4.49:1. The unit test parses
  the generated XML and asserts every literal foreground is at least 4.5:1
  against its scheme background.
- **The gray base is slightly darker than the brief's sample.** `#3b3b3b`
  cannot reach 12:1 against any text: even pure white gives 11.27:1. The fixed
  gray base is therefore `#353535` with white, which gives 12.27:1 and stays
  close to the requested mid-dark gray.
- **The reading fills are tints of the theme accent.** The current-line,
  selection and search fills mix the accent into the fixed background (10 %,
  30 % and 20 %). A blend is reduced if the scheme's own text would drop below
  AA on it. For example, the gray selection is `#6a4e44` and keeps white text
  at 7.54:1; the paper selection is `#f7dbd1` and keeps black text at 14.39:1.
  The reading schemes also set the selection and search-match **foreground**
  to the scheme's own text colour, so selected text cannot fall below AA
  against those tinted fills even when its syntax colour would.
- **The bar is 36 px at 100 %, not 28 px.** With 20 px interface text, Pango
  allocates a 28 px line; 28 + 2 × 4 = 36. The brief's "about 28 px" assumes
  a 20 px line, but the bar must still hold one `TEXT_ROW` line of 20 px text
  plus its padding. 36 px is 8 px slimmer than M2c3's 44 px and leaves the
  title room. The ✕'s 20 px box is smaller than the 28 px header close, but
  its outer circle is still 20 px across with a centred 16 px glyph.
- **Focused tint contrast.** `alpha(@accent_bg_color, 0.35)` composites over
  the tile's raised fill. The contrast test uses the fallback themes' window
  background as the nearest carried role and asserts the foreground stays at
  least 4.5:1 against the tint; both built-in variants pass.
- **`Look::new` takes `&Config`** rather than eight positional values. The
  clippy limit is seven arguments and the config already owns every value the
  look copies; this also keeps future settings from growing the signature.
- **The slider is shown with a value position on the right.** `GtkScale`'s
  own value label is the "showing its value as a percentage" requirement;
  `set_digits(0)` keeps it whole.

## Colours and contrast

The fixed bases are in `look/tokens.rs` with the design exception noted there:

| Scheme | Background | Text | Ratio |
|---|---|---|---|
| Gray | `#353535` | `#ffffff` | 12.27:1 |
| Paper | `#ffffff` | `#111111` | 18.88:1 |

The syntax hues come from this machine's Noctalia theme (`accent #e48867`);
the table is the generated XML's actual values. Every foreground is at least
4.5:1 against its own scheme's background.

| Role | Gray value | Gray ratio | Paper value | Paper ratio |
|---|---|---|---|---|
| Keyword / bracket match / heading | `#e48867` | 4.68:1 | `#c74e23` | 4.62:1 |
| Type | `#67e488` | 7.61:1 | `#188735` | 4.61:1 |
| Function | `#a991eb` | 4.64:1 | `#805ce2` | 4.62:1 |
| String / inline code | `#c3e467` | 8.54:1 | `#637e16` | 4.64:1 |
| Constant / number / boolean | `#e777c9` | 4.60:1 | `#d225a4` | 4.62:1 |
| Comment | `#a49d9b` | 4.60:1 | `#7c7371` | 4.62:1 |
| Line numbers / whitespace marks | `#a59d9b` | 4.61:1 | `#7a706d` | 4.81:1 |
| Error / bracket mismatch | `#fd7187` | 4.61:1 | `#eb0327` | 4.59:1 |
| Text | `#ffffff` | 12.27:1 | `#111111` | 18.88:1 |

| Fill | Gray | Text on fill | Paper | Text on fill |
|---|---|---|---|---|
| Current line | `#473d3a` | 10.52:1 | `#fcf3f0` | 17.28:1 |
| Selection | `#6a4e44` | 7.54:1 | `#f7dbd1` | 14.39:1 |
| Search match | `#58463f` | 8.89:1 | `#fae7e1` | 15.81:1 |

The pure functions and their tests live in `look/scheme.rs`:
`relative_luminance`, `contrast_ratio` and `with_contrast`. The last one keeps
hue and saturation and searches HSL lightness for the nearest passing value.
Known-pair tests include black on white = 21:1, a colour against itself = 1:1
and `#777777` on white = 4.478:1.

## Sources and GTK APIs

- **[read]** `gtk4-0.11.5:src/auto/scale.rs:57,450,458,464,508` —
  `Scale::with_range`, `set_digits`, `set_draw_value`,
  `set_format_value_func` (the `90 %` suffix) and `set_value_pos`;
  `range.rs:235` is `set_value`.
- **[read]** `gtk4-0.11.5:src/auto/toggle_button.rs:396` —
  `set_group`, which gives the three Reading Colours buttons their radio
  behaviour and marks the current one.
- **[read]** `sourceview5-0.11.3:src/auto/buffer.rs:414` —
  `set_style_scheme`; `style_scheme_manager.rs:49,57` — `force_rescan` and
  `scheme`; `style_scheme.rs:64` — `id`. These are the generated-file reload
  and per-buffer application path.
- **[read]** `libadwaita-0.9.2:src/auto/style_manager.rs:67` — `is_dark` for
  the built-in fallback and the generated variant metadata.
- **[read]** GTK CSS `alpha(@color, value)` is the documented GTK 4 colour
  function in the CSS overview (`docs.gtk.org/gtk4/css-overview.html`); the
  focused pane tint uses it, and the reading backgrounds use the fixed
  tokens' literal hex values.
- **[read]** WCAG 2.2's relative-luminance and contrast-ratio definitions are
  the arithmetic implemented in `scheme.rs`
  (`www.w3.org/TR/WCAG22/#dfn-relative-luminance` and
  `#dfn-contrast-ratio`).
- **[read]** GtkSourceView's style-scheme XML reference defines `<color>` and
  `<style>` and the `variant` metadata property
  (`gnome.pages.gitlab.gnome.org/gtksourceview/gtksourceview5/style-reference.html`).
- **[read]** The debug live run uses the project's own
  `GIMBAL_TEXT_TEST_SPLIT` hook and `gapplication action`; Broadway itself is
  `gtk4-broadwayd` (see Verification).

## Verification

- **[observed]** `cargo fmt --all --check`, Clippy with `-D warnings`, the
  workspace tests (210 core, 12 save helper, 139 UI), the release build and
  `cargo deny check` passed. Two final `scripts/check.sh` runs both ended
  `all checks passed`.
- **[observed]** New unit tests cover: opacity clamping/rounding; the decimal
  command range; all three reading-colour values; config parse/write with
  comments preserved; WCAG known pairs; hue-preserving adjustment; the 12:1
  bases; every literal foreground in both generated schemes; the fills'
  text contrast; the focused-bar tint; the 36 px bar arithmetic and its four
  corners; the reading CSS classes and the opacity slider CSS.
- **[observed]** The realised split test still passes with the new bar height:
  the stuck bar's allocation equals `tile_bar_height`, the rule sits directly
  under it, and all scroll/focus columns stay in view.

### Live run

**[observed]** A debug build ran on `gtk4-broadwayd` with four scratch XDG
roots under `/tmp/gimbal-text-m2u-live-20261201-1` and a two-pane split
(`main.rs` and `notes.md`, `GIMBAL_TEXT_TEST_SPLIT=2`). It was stopped by PID
with SIGTERM after each sequence. The GTK 3 `broadwayd` binary listens on an
abstract socket while GDK 4.22.4 connects to the path socket; `gtk4-broadwayd`
creates the path socket and is the working server. Both the server and GDK add
one to the display number: `gtk4-broadwayd :79` listens on
`broadway80.socket`, and `BROADWAY_DISPLAY=:79` connects to it. Actions were
driven through `gapplication action <app-id> view-opacity-up` and
`view-reading-colors-next`.

```text
opacity: 0.90: window background alpha(@window_bg_color, 0.90)
opacity: 0.95: window background alpha(@window_bg_color, 0.95)
opacity: 1.00: window background alpha(@window_bg_color, 1.00)
opacity: 0.95: window background alpha(@window_bg_color, 0.95)
opacity: 0.85: window background alpha(@window_bg_color, 0.85)
scheme: reading colours Gimbal Gray ("gray"): applied "gimbal-gray"
scheme: view 1 uses Some("gimbal-gray") (Gimbal Gray, gl-reading-gray)
scheme: view 2 uses Some("gimbal-gray") (Gimbal Gray, gl-reading-gray)
scheme: reading colours Gimbal Paper ("paper"): applied "gimbal-paper"
scheme: view 1 uses Some("gimbal-paper") (Gimbal Paper, gl-reading-paper)
scheme: view 2 uses Some("gimbal-paper") (Gimbal Paper, gl-reading-paper)
scheme: regenerated the theme scheme and applied Some("gimbal")
scheme: view 1 uses Some("gimbal") (Gimbal, translucent)
scheme: view 2 uses Some("gimbal") (Gimbal, translucent)
```

The saved config kept its comment and ended at `opacity = 0.85` and
`reading_colors = "theme"`:

```toml
# M2u live run: comments must survive the opacity writes.
scale = 1.0
ui_text_size = 1.0
opacity = 0.85
reading_colors = "theme"
color_scheme = "follow"
```

The generated reading schemes carry the opaque backgrounds the log describes:

```text
gimbal-gray.xml:  <style name="text" foreground="#ffffff" background="#353535"/>
gimbal-paper.xml: <style name="text" foreground="#111111" background="#ffffff"/>
```

The four M2t corners were launched separately and logged these pane bars (the
same two files and split in each): 0.50/0.75 → 16 px, 0.50/2.00 → 32 px,
2.00/0.75 → 58 px, 2.00/2.00 → 128 px. No panic, GTK critical or CSS error was
logged at any corner.

```text
split: pane bar 16 px; pill band removed: +13 px per pane
split: pane bar 32 px; pill band removed: +9 px per pane
split: pane bar 58 px; pill band removed: +58 px per pane
split: pane bar 128 px; pill band removed: +30 px per pane
```

## Needs a hand test

- **[inferred]** Look at the ☰ Appearance group at 100 %: the Opacity scale's
  accent fill and trough, its percentage label, and the three Reading Colours
  segments with the current one marked. Drag the scale and watch every window
  change live; release and check `opacity` is written once.
- **[inferred]** At 50/100/200 % scale and 75/200 % interface text, check the
  Appearance rows and the three segments grow without clipping, and the new
  **Appearance** label stays quiet next to the section heading.
- **[inferred]** With Light on Gray and Dark on White, check a Rust file and a
  Markdown file in a two-pane split: syntax colours, comments, line numbers,
  current line, selection, search matches and whitespace marks. Confirm the
  editor background is completely opaque at 50 % window opacity while the
  header, sidebar and pane bars stay translucent.
- **[inferred]** Confirm the manual Syntax Colours rows are insensitive and
  say "Reading colours are on", then return to Theme and check the previous
  scheme applies again.
- **[inferred]** Check the focused pane bar's accent tint against the
  unfocused bars on Kyle's theme, and the 20 px ✕'s click feel; try long file
  names and confirm they ellipsize before the ✕ at all four corners.
- **[inferred]** At 100 % opacity, confirm the window looks fully opaque and
  the blur effect leaving the surface causes no flicker.

## Outside the brief's file list

- **[read]** `crates/gt-ui/src/app.rs` — the opacity preview/apply path, the
  reading-colour setters and cycling, and the new dispatch arms. The brief's
  list omits it, but commands cannot exist without their dispatcher.
- **[read]** `crates/gt-ui/src/look/blur.rs` — `Blur::set_opacity` so the
  effect value follows a live opacity change. The rest of the opacity path is
  in the listed look files.
- **[read]** No other file changed. `split/geometry.rs` needed no edit: it
  already takes `bar_h` from `tile_bar_height`.

## r1 — the opacity slider saves again

- **[read]** **The bug:** `preview_opacity` put the dragged value into `Look`
  during the drag, and the debounced `set_opacity` then returned early on
  `(opacity - self.look.opacity()).abs() < f64::EPSILON` before
  `write_opacity`. The live run showed the windows following to 100 % while
  `config.toml` kept no `opacity` line. The up/down commands never preview, so
  they saved and the live run missed the path.
- **[read]** **The fix:** `set_opacity` now decides on two separate
  comparisons, in `opacity_change(requested, saved, shown)`:
  `save` against `self.config.borrow().opacity` and `show` against the look.
  The look and the windows are updated only when `show` is set, and
  `write_opacity` only when `save` is set. A request that matches both is
  still a no-op, so repeated settles do not rewrite the file.
- **[read]** **The other preview-then-commit controls were checked and are
  clean.** The Pane Gap row and the three size rows dispatch their commit
  commands on click with no preview, so their guard (applied state vs
  saved config) cannot drift. `set_split_gap` already compares with the
  config itself. Only `set_ui_text_size` and `set_editor_zoom` compare with
  the look while the config is the saved copy; that is correct today because
  nothing previews them, and it would need the same split if a preview were
  ever added — noted here rather than changed.
- **[read]** **The keyboard path is the same path.** `GtkScale`'s arrow keys
  emit `value-changed`, which runs the identical preview + 250 ms settle
  handler, so no separate sequence exists to test.
- **[observed]** Two unit tests cover the decision widget-free (the
  codebase's existing `preview_attributes_with` pattern):
  `a_previewed_opacity_is_saved_when_the_slider_settles` starts from a
  `config.toml` at 0.85, applies the preview to the shown value only, asserts
  `{ show: false, save: true }`, writes `opacity = 1.0` and reads the file
  back; `returning_the_slider_to_the_saved_opacity_skips_the_write` covers
  the no-write cases. The workspace now reports 141 UI tests.
- **[read]** **A debug hook drives the real preview path.** With
  `#[cfg(debug_assertions)]`, `GIMBAL_TEXT_TEST_OPACITY=<percent>` makes the
  header open its menu after 500 ms so the Opacity row exists, and that row
  calls its own `scale.set_value(percent)` 100 ms later — the same
  `value-changed` handler a drag or keyboard step runs. The release binary
  contains neither the variable nor the hook (`grep -a` finds 0 occurrences;
  the debug binary has 1).
- **[observed]** `scripts/check.sh` passed twice in a row the final time
  (210 core, 12 save helper, 141 UI; fmt, Clippy `-D warnings`, release build
  and `cargo deny check` all clean).

### r1 live run

**[observed]** A debug build ran on `gtk4-broadwayd :79` with one scratch
runtime dir shared by the daemon and the app (`XDG_RUNTIME_DIR` must match,
or GDK looks for `broadway80.socket` in the wrong place), a scratch
`XDG_CONFIG_HOME` holding `opacity = 0.85`, and
`GIMBAL_TEXT_TEST_OPACITY=100 GIMBAL_LOG=1`. The hook moved the row's scale
to 100 %, which previewed at 0.665 s; the debounced command ran at 0.916 s,
exactly 250 ms later, and wrote the file. No GTK warning, critical or CSS
error appeared.

```text
2026-12-01T11:54:59.352 [gimbal 0.060] config: scale 1.00, ui text 1.00, opacity 0.85, editor zoom 1.00, …
2026-12-01T11:54:59.957 [gimbal 0.665] opacity: 1.00: window background alpha(@window_bg_color, 1.00)
2026-12-01T11:55:00.208 [gimbal 0.916] command: Ui ran view.set-opacity (Set the window opacity.)
2026-12-01T11:55:00.208 [gimbal 0.916] opacity: 1.00
```

The config afterwards — the comment survived and the slider's value is no
longer lost:

```toml
# r1 live run: comments must survive.
scale = 1.0
opacity = 1.0
```

The earlier non-verbose run (`GIMBAL_TEXT_TEST_OPACITY=100`, no
`GIMBAL_LOG`) produced the same `opacity = 1.0` file and the same two
`opacity` log lines, so the fix does not depend on verbose logging.