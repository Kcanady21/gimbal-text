# M2f — the Markdown preview (WebKitGTK 6)

Date: 2026-12-01. Base: `main` at `582c0ce` (M2e), taken from the brief. **No
git command was run**, read-only or otherwise; the reviewer checks the
starting commit. Only the files in the brief's Output list changed, plus
`crates/gt-ui/src/main.rs` (the new module) and `crates/gt-ui/src/look/mod.rs`
(the look's CSS and font accessors), both under `crates/gt-ui/**`.

Unless a line says **[observed]** or **[inferred]**, a statement about the
code, a crate or a specification is **[read]** from this repository, the
pinned crate sources named in the citations, the brief, or the installed
WebKitGTK GIR.

`scripts/check.sh` passed **twice in a row**, ending `all checks passed` both
times. `cargo test --workspace` is **425 passed**: 248 `gt-core`, 12
`gt-save-root`, 165 `gt-ui`. `scripts/test-deb.sh` passes, and the `.deb`'s
`Depends` line contains `libwebkitgtk-6.0-4 (>= 2.39.90)`. **[observed]**

## What landed

### 1. Dependencies

Pinned in `[workspace.dependencies]`, with `=x.y.z`:

| Crate | Version | Licence | Why |
|---|---|---|---|
| `webkit6` | `=0.6.1` | MIT | gtk-rs's WebKitGTK 6 bindings. Its own `Cargo.toml` requires `gtk4 ^0.11`, `gdk4 ^0.11`, `glib/gio ^0.22`, the workspace's exact pair; `v2_52` selects the installed WebKit 2.52.6. |
| `pulldown-cmark` | `=0.13.6` | MIT | CommonMark plus GFM tables, strikethrough, task lists and footnotes, with source offsets. Built with `default-features = false, features = ["html"]`: the example binary's `getopts` is not wanted. |
| `ammonia` | `=4.2.5` | MIT OR Apache-2.0 | An allow-list HTML sanitiser on `html5ever`. |

- `webkit6` is in `gt-ui` only. `pulldown-cmark` and `ammonia` are in
  `gt-core` (no GTK).
- `deny.toml` needed **no new licence names**: MIT, Apache-2.0 and the rest of
  the existing allow list already cover these three and their transitive
  crates (`web_atoms` is Apache-2.0/MIT, `html5ever` MIT/Apache-2.0,
  `cssparser` MPL-2.0, and so on). The only `deny.toml` changes are the
  wrapper rules:
  - `webkit6` may be depended on only by `gt-ui`;
  - `webkit6-sys` only by `webkit6`;
  - `webkit6` is added to the direct-parent lists of `gtk4` and `gdk4`;
  - `webkit6-sys` is added to those of `gtk4-sys` and `gdk4-sys`.

  `cargo deny check` prints the same two pre-existing "license was not
  encountered" warnings (CDLA-Permissive-2.0 and bzip2-1.0.6) and
  `advisories ok, bans ok, licenses ok, sources ok`. **[observed]**

### 2. Rendering (`gt-core/src/markdown.rs`)

`render(text, base_dir, theme)` and `render_with(text, base_dir, theme,
highlighter)` build the page:

- `Parser::new_ext` with `ENABLE_TABLES | ENABLE_STRIKETHROUGH |
  ENABLE_TASKLISTS | ENABLE_FOOTNOTES`; `into_offset_iter()` gives every
  event's byte range.
- A `LineIndex` turns the range's start into a one-based line. Block starts
  get `data-line="N"`: `p`, `h1`–`h6`, `blockquote`, `ul`/`ol`, `li`, `table`,
  and `<hr>`. Headings also get a GitHub-style `id` (`slugify`, duplicate
  headings get `-2`, `-3`, …), so `#anchor` links work without heading
  attributes in the Markdown.
- Code blocks are emitted as `<pre data-line="N"><code
  class="language-X">escaped text</code></pre>`; an indented block has no
  class. Task markers become `<span class="task-box[ checked]">`, not
  `<input>`, so the sanitiser never has to allow a form control.
- The sanitised page is wrapped in a full document with the fixed
  [`CSP`](crate::markdown::CSP) and the look module's `<style>`.
- `remote_images(text)` lists HTTP(S) image URLs; the preview logs each one so
  the live run shows the block.

**Heading anchors.** `insert_line_attributes` writes a marker comment before
each block tag and turns it into an attribute after `push_html`. This keeps
pulldown-cmark's own HTML writer (footnotes, tables, nested lists) rather than
reimplementing it; the marker sits before whitespace/newlines the writer emits,
so the insertion is stable. **[read, tested]**

**Code highlighting and sanitising order.** The app's syntax spans are
inserted **after** `ammonia`, using the code block's `data-gimbal-code`
number. A `<span style="color:…">` from GtkSourceView therefore survives,
while a document's own `style` attribute is dropped. This is the one place
the brief's "drop style attributes" and "emit coloured spans" meet.

### 3. CSP and sanitiser

The page's `<meta http-equiv="Content-Security-Policy">` is:

```
default-src 'none'; img-src file: data:; style-src 'unsafe-inline';
script-src 'none'; connect-src 'none'; frame-src 'none'; object-src 'none';
media-src 'none'; font-src 'none'; form-action 'none'; base-uri 'none'
```

So the page runs no script, opens no network connection, frames nothing and
submits nothing. `style-src 'unsafe-inline'` is needed for the app's one
`<style>` element and for the app-generated code spans.

`ammonia::Builder` keeps its ordinary formatting allow list and adds
`details`, `summary` and `section`; generic attributes `data-line`,
`data-gimbal-code`, `class` and `id`; URL schemes `http`, `https`, `mailto`,
`file`, `data`; and no `rel` on links. Scripts, `iframe`, `object`, `embed`,
forms and `style` attributes are not in the allow list and are removed, as are
`on*` handlers. The attribute filter removes an `img src` unless it is:

- `data:image/…`; or
- a relative path that normalises inside the document's folder; or
- a `file:` path that normalises inside the document's folder.

A remote image loses its `src`, so only its alt text remains. This is stronger
than CSP alone, which cannot express "inside this folder". **[read, tested]**

### 4. The preview tile (`gt-ui/src/preview.rs`)

- **A new tile kind.** Previews live in a window-owned
  `previews: Vec<Rc<PreviewTile>>`, keyed by the same `TabId` counter as
  editor views. This keeps `Tab` (a GtkSourceView buffer and view) unchanged
  and still lets the workspace model, split layout and sessions treat a
  preview as an ordinary tile.
- **The tile:** M2c3's title bar, with `Preview: notes.md` and the file's path
  as its tooltip. Its content is a `webkit6::WebView` inside a
  `ScrolledWindow` with `Never` policies; WebKit owns the page scroll.
- **`markdown.preview`** (default `Ctrl+Shift+M`, previously free) toggles the
  preview for the focused Markdown view. The model's new
  `Window::add_tile_beside(group, tab, anchor)` puts the preview in a new
  column immediately right of the document's column; a single-tab group
  therefore becomes the two-column split. Running the command again, closing
  the preview tile, or closing the document removes it. It is offered in ☰
  and the tile menu only for Markdown (`language_id == "markdown"`) or while
  a preview is focused.
- **The document keeps the focus** when the preview opens, so typing and
  scroll sync continue.
- **Live update:** the source buffer's `changed` signal starts a 200 ms
  one-shot; the page is re-rendered and reloaded. The render is
  **1.3–5.2 ms** in the live runs, so it stays on the main thread; no worker
  thread was needed. Each render logs `preview: rendered N bytes in X ms (…,
  M code block(s), scheme …)`.
- **Scroll position across reloads:** `window.scrollY` is read before
  `load_html`, stored, and restored on `load-changed(Finished)`.
- **Scroll sync:** the editor scroller's `vadjustment` starts a 40 ms one-shot.
  `TextView::line_at_y(adjustment)` gives the top visible line; the app calls
  `evaluate_javascript` to pick the nearest `[data-line]` and
  `scrollIntoView({block:'start'})`. It logs the editor line and the chosen
  target line.
- **Links:**
  - a fragment on the same page/folder is allowed in place;
  - a relative `.md`/`.markdown` file opens through the window's normal
    `open_path`, as a tile;
  - `http(s)` and `mailto` go through `gtk::UriLauncher`;
  - every other navigation is `ignore()`d in `decide-policy`, including
    non-navigation policy decisions. The initial `load_html` is allowed while
    the tile's `loading` flag is set.
- **WebKit settings:** `enable-javascript=true` and
  `enable-javascript-markup=false` (the documented split: the app can
  evaluate, page markup cannot run its own script); no WebGL, media, WebRTC,
  HTML5 database/local storage or page cache; `developer-extras` only in debug
  builds; an ephemeral `NetworkSession` (no cookies or cache on disk).
- **Sessions:** `TabState` has a `TabKind` (`editor` default, `preview`).
  A preview writes `kind = "preview"`, its document's path and its document's
  cursor line/column. On restore, editors are made first, then previews bind
  to the already-created document; the saved line is used for the first
  scroll sync. A preview whose document is absent is restored as an editor
  and logged.

### 5. The preview's look (`look/preview.rs`)

- `Look::preview_theme()` reads the same live `noctalia.css` roles as the
  syntax scheme and generates the page's CSS. Reading colours (`gray`,
  `paper`) replace the page background/text with M2u's fixed, opaque tokens;
  otherwise the theme's own `bg`/`fg`/`accent` are used.
- Body font: the interface family (config override, else GTK's
  `gtk-font-name`), at `TEXT_EDITOR × editor_zoom × scale`. Code: the editor's
  monospace family at the same size. Tables, quotes, rules, task boxes,
  inline code and headings use the theme's derived outline/raised/accent
  colours, not literals.
- Code block colours come from GtkSourceView: each block is put in a hidden
  `sourceview5::Buffer` with its language and the current scheme, highlighted
  with `ensure_highlight`, and every run's `TextTag`s are turned into
  `<span style="color:…;font-weight:…">`. Unknown languages stay plain. The
  cache key is `(text, language id, scheme id)`.
- The page re-renders on a theme or scheme change, a reading-colour change,
  and interface text, editor zoom, scale or font changes. `Look` gained small
  accessors (`scale`, `preview_theme`, `interface_family`, `mono_family`);
  nothing outside `look` builds CSS.

### 6. Shortcut keycaps (M2e carry-over)

`shortcuts.rs` now wraps each `chip_parts()` label in its own
`gl-shortcut-key` box. `look/css.rs` gives it `padding`, a `line-thin` outline
in the outline colour, `radius`, and `gap-s / 2` between keys, so `CtrlShiftR`
reads as three separate keycaps. **[read, tested]**

## Decisions and deviations

1. **`render_with` takes a highlighter callback; `render` keeps the brief's
   three arguments.** The callback returns the inner HTML for one code block,
   or `None` for plain text.
2. **App code spans are added after sanitising.** Inserting them before would
   let ammonia strip their `style` attributes; inserting them after keeps
   document `style` out and app colour in.
3. **Heading ids are generated**, not only taken from `{#id}` syntax, so
   ordinary `[link](#title)` works.
4. **Remote images are stripped of `src`, not merely CSP-blocked.** That makes
   the alt fallback deterministic and gives the live run a line to log.
5. **The preview is a parallel tile registry, not a `Tab` variant.** It shares
   the `TabId` space and the workspace/session model, while every existing
   editor path keeps its concrete `Tab`. A focused preview maps
   `current_tab()` back to its source document (status, find, save).
6. **`tab.close` closes the focused tile.** With a preview focused it removes
   the preview; with an editor focused it behaves as before.
7. **No worker thread.** The measured render is 1.3–5.2 ms for these
   documents; the brief makes the thread conditional on speed.
8. **No fixed colours or sizes in the page.** Colours are theme-derived (or
   M2u's fixed reading tokens), and the page size comes from
   `TEXT_EDITOR × editor_zoom × scale`.
9. **The Nix change is source only.** `pkgs.webkitgtk_6_0` was added to
   `buildInputs`; no Nix build or NixOS rebuild was run here (see hand tests).

## API citations

- **[read]** `webkit6-0.6.1:src/auto/web_view.rs:1213` — `load_html`;
  `:590` — `evaluate_javascript`; `:1768` — `connect_decide_policy`;
  `:1896` — `connect_load_changed`.
- **[read]** `webkit6-0.6.1:src/auto/settings.rs:966` —
  `set_enable_javascript`; `:974` — `set_enable_javascript_markup`; `:985`
  media, `:1118` WebGL, `:888` developer extras.
- **[read]** `webkit6-0.6.1:src/auto/network_session.rs:40` —
  `NetworkSession::new_ephemeral`.
- **[read]** `webkit6-0.6.1:src/auto/navigation_action.rs:57` —
  `NavigationAction::request`; `:48` — `navigation_type`.
  `policy_decision.rs:31,39` — `ignore` and `use_`.
- **[read]** `/usr/share/gir-1.0/WebKit-6.0.gir:25417` — the
  `evaluate_javascript` contract: it does nothing when `enable-javascript` is
  false; `enable-javascript-markup` is the documented way to stop page content
  from running its own script while the app still evaluates. **[observed]**
  The live run's `scroll sync: editor line 1, preview target 1` under
  `script-src 'none'` confirms CSP does not block the app's evaluation.
- **[read]** `gtk4-0.11.5:src/auto/uri_launcher.rs:24,56` —
  `UriLauncher::new` and `launch`.
- **[read]** `gtk4-0.11.5:src/auto/adjustment.rs:273` —
  `connect_value_changed`; `text_view.rs:742` — `line_at_y`.
- **[read]** `sourceview5-0.11.3:src/auto/buffer.rs:182` —
  `ensure_highlight`; `gtk4-0.11.5:src/auto/text_iter.rs:615` — `tags`;
  `text_tag.rs:834` — `foreground_rgba`, `:1294` — `weight`.
- **[read]** `pulldown-cmark-0.13.6:src/parse.rs:1473` —
  `into_offset_iter`; `src/html.rs:550` — `push_html`.
- **[read]** `ammonia-4.2.5:src/lib.rs:548` — `add_tags`; `:1274` —
  `url_schemes`; `:1383` — `attribute_filter`; `:1841` — `clean`.

## Verification

- **[observed]** `scripts/check.sh` twice in a row: fmt, Clippy with
  `-D warnings`, the workspace tests above, the release build and
  `cargo deny`; both ended `all checks passed`.
- **[observed]** New unit tests cover:
  - Markdown: headings/lists/tables/task lists/strikethrough/footnotes;
    relative versus remote/escaping images; `<script>`, `onclick`, iframe and
    `style` removal; links including `javascript:`; one-based `data-line`
    values; unique heading ids; code escaping and language class; the CSP;
    app highlighting surviving sanitising; `file:` images inside and outside
    the folder; `remote_images`.
  - Workspace: `add_tile_beside` on a single tab and on an existing split.
  - Session: a preview's `kind`, document, cursor line and scroll round trip.
  - Preview CSS: theme colours and fonts, reading colours, scale/zoom, and a
    font family that cannot break out of the rule.
- **[observed]** `scripts/test-deb.sh` passes, including reproducibility; the
  control file names `libwebkitgtk-6.0-4`.

### Live run (Broadway, debug build)

Scratch tree `/tmp/gimbal-text-m2f-final`, `gtk4-broadwayd --port 8100
--address 127.0.0.1 :15`, scratch `XDG_CONFIG_HOME`, `XDG_STATE_HOME`,
`XDG_DATA_HOME`, `XDG_CACHE_HOME` and `XDG_RUNTIME_DIR`, and a `notes.md` with
a heading, a table, task lists, a Rust code block, a relative PNG and a remote
PNG. The app and Broadway were stopped by PID with SIGTERM; no pointer or
keyboard input was injected. `markdown.preview`, `file.reload` and the second
toggle were sent with `gapplication action`. **[observed]**

```text
preview: remote image blocked: https://example.com/nope.png
preview: rendered 3639 bytes in 4.2 ms (21 lines, 1 code block(s), scheme Some("gimbal"))
preview: opened notes.md in a new column after column 1
split: tile bar "notes.md"
split: tile bar "Preview: notes.md"
preview: images: loaded:images/dot.png, blocked:alt-only
preview: scroll sync: editor line 1, preview target 1
split: 2 columns [1, 1], widths [576, 576], heights [[616], [616]], gap 16 px, body 1200x632 of 607x632, scroll y=0

command: Hotkey ran file.reload
preview: remote image blocked: https://example.com/nope.png
preview: rendered 3706 bytes in 1.3 ms (23 lines, 1 code block(s), scheme Some("gimbal"))
preview: images: loaded:images/dot.png, blocked:alt-only
preview: scroll sync: editor line 1, preview target 1

command: Hotkey ran markdown.preview
preview: closed Preview: notes.md
```

The reload happened 200 ms after `file.reload` (`7.034` → `7.234`). A second
run in `/tmp/gimbal-text-m2f-session` saved a session with
`kind = "preview"` and restored the same two-column layout and preview; the
restore log is `preview: rendered … (7 lines, 1 code block(s))` followed by
`split: 2 columns [1, 1]`. **[observed]**

## Needs a hand test

- **[inferred]** Look at a real Markdown document in the preview at 100 % and
  200 %: headings, table borders, task boxes, block quote, rule, inline code
  and a Rust code block; compare the code colours with the editor's.
- **[inferred]** Change the theme, interface font, editor font, text size,
  editor zoom, interface scale, and Light on Gray / Dark on White; the page
  should follow at once, stay opaque in the reading colours, and keep its
  scroll position.
- **[inferred]** Type in the document and watch the preview update after about
  200 ms; scroll the editor and watch the nearest block come to the top.
  Repeat with a document whose blocks are far apart and one with a very long
  paragraph.
- **[inferred]** Click an in-page `#anchor`, a relative `.md` link and an
  `http(s)`/`mailto` link; the first stays in the preview, the second opens a
  Gimbal Text tile, the last goes to the desktop handler. Try a relative
  `file:` image, an `images/…` image, a remote image (alt text only) and an
  image in `../` (blocked).
- **[inferred]** Toggle the preview from ☰, the tile menu and `Ctrl+Shift+M`;
  check it is absent for non-Markdown files. Close the preview from its ✕;
  close its document and confirm the preview leaves with it.
- **[inferred]** Move, resize and focus the preview in a split; at a narrow
  width confirm the body scrolls sideways and the title bar ellipsizes.
- **[inferred]** Quit and restart: the preview's `kind`, column, document and
  scroll should return. Try a session whose previewed file was deleted.
- **[inferred]** Put a `<script>` and an `onclick` in the Markdown and confirm
  neither runs (the sanitiser removes them before WebKit sees them).
- **[inferred]** Check the new keycaps in Settings at 100 % and 200 %:
  `CtrlShiftR` must read as three separate outlined keys with `gap-s / 2`
  between them, like `adw::ShortcutLabel`.
- **[inferred]** Build the flake in the Nix VM; `pkgs.webkitgtk_6_0` is added
  to `buildInputs` but no Nix build was run here.

## Outside the brief's file list

- `crates/gt-ui/src/main.rs` gained `mod preview;`; `look/mod.rs` gained the
  preview theme and font/scale accessors. Both are under `crates/gt-ui/**`.
- `scripts/test-deb.sh` was not edited. It already checks the package's
  `Depends` line; the new `libwebkitgtk-6.0-4` entry arrives through
  `dpkg-shlibdeps`.
- `SCOPE.md` was not edited. Its stack line should add **WebKitGTK 6** (about
  80 MB on Ubuntu) as the Markdown preview's renderer, per Kyle's Dec 1
  decision.
