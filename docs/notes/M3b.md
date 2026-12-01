# M3b — completion, hover and signature help

Date: 2026-12-01. Base: `main` at `93a6079` (M3a), as the brief says. Only
`Cargo.toml`, `crates/gt-core/**`, `crates/gt-lsp-fake/**`, `crates/gt-ui/**`
and this note changed.

**No git command was run**, read-only or otherwise. Before the first edit the
tree was assumed clean at the stated commit; nothing here changes that.

Unless a line says **[observed]** or **[inferred]**, a statement about the code,
a crate or a specification is **[read]** from this repository, the pinned crate
sources named in the citations, or the brief.

## What landed

### 1. Capabilities and request plumbing (`gt-core`)

- `lsp/features.rs` reduces `ServerCapabilities` to `ServerFeatures`:
  whether completion, hover and signature help exist, whether
  `completionItem/resolve` exists, and the servers' trigger and retrigger
  characters. The manager keeps one per client and `Ready` carries it.
- `ServerEvent::Ready` now includes `features`; `ServerEvent::Response { client,
  id, result, error }` carries every UI request's answer.
- `LspManager::request` sends a JSON-RPC request with a client-chosen id and
  returns it. Ids start at 3; initialize is 1 and shutdown is 2, so a response
  is routed without a table. `cancel_request` (M3a) is used for every
  superseded completion and hover.
- The initialize capabilities now declare exactly M3b:
  - completion: `snippetSupport`, `documentationFormat` markdown/plaintext,
    `resolveSupport` for `documentation` and `detail`,
    `insertReplaceSupport`, `contextSupport`;
  - hover: `contentFormat` markdown/plaintext;
  - signature help: `documentationFormat`, `parameterInformation.labelOffsetSupport`,
    `activeParameterSupport`, `contextSupport`.
- `lsp/requests.rs` (pure, no GTK) parses completion lists (including
  `isIncomplete`), hover scalars/arrays/MarkupContent, signature help and
  documentation; splits a signature label around a parameter using UTF-16
  offsets; builds one item's edits; and strips snippet placeholders for the
  fallback. Tests cover ASCII, `café`, CJK and an emoji.
- `markdown_pango.rs` (pure) renders CommonMark to Pango markup with
  pulldown-cmark: paragraphs, emphasis/strong/strikethrough, inline code and
  code blocks in a monospace span, headings, lists, links (label plus URL,
  not clickable), block quotes and rules. Every literal run goes through
  `escape`; hostile `<b>`, `&`, `<script>` and unbalanced `<` are tested.

### 2. Completion (`gt-ui/src/completion.rs`)

- `LspCompletionProvider` is a `sourceview5::CompletionProvider` subclass on
  GtkSourceView's own completion framework, priority 100.
- `populate_future` awaits the JSON-RPC response on the GTK loop. Each new
  populate cancels the previous id with `$/cancelRequest`. Complete lists are
  filtered with `Completion::fuzzy_match` over `filterText` (else the label);
  incomplete lists are left whole so the server's next round wins. Results are
  ordered by `sortText`, then label.
- `is_trigger` returns true only for the server's trigger characters, and only
  while the trigger setting is `as-you-type`. Identifiers use the Editor
  page's pause (config `completion_delay`, default 150 ms) before
  `completion.show()`.
- Rows use `display`: an icon cell, the label, the detail in the Comment cell
  with `.gl-completion-detail` (dimmed by CSS), and the documentation in the
  Details cell. Selecting a row makes GtkSourceView ask for Details; the first
  ask sends `completionItem/resolve` (once per item) and the response is
  rendered as Markdown.
- Icons: a themed SVG glyph per kind is rasterised through gdk-pixbuf and set
  with `CompletionCell::set_paintable`, the same technique M3a uses for
  severity marks. The glyph colour is the theme accent; a failed raster falls
  back to a symbolic icon name.
- `activate` hands the item to the window's `accept_completion`:
  - `textEdit` (replace range) or `insertText`, plus every
    `additionalTextEdits`, all inside one `begin_user_action` /
    `end_user_action`;
  - additional edits after the main range are applied first, then those
    before it, each sorted backwards, so every UTF-16 range still names the
    same text;
  - a snippet (`insertTextFormat = 2`) is parsed with
    `Snippet::new_parsed` and pushed at the main position, so Tab/Shift+Tab
    move its placeholders; a parse failure inserts
    `strip_snippet_placeholders` text and logs it;
  - `command`s stay ignored (nothing sends them); a log line names the item.
- `CompletionWords` is a second provider at priority 0, registered on each
  document buffer, with its own `word_completion` setting (default on).
- Settings' Editor page gains **Completion** (Off / As You Type) and **Word
  Completion**. `block_interactive` is held while the trigger is Off, so even
  the word provider waits for `editor.complete`.

### 3. Hover (`gt-ui/src/hover.rs`, `window.rs`)

- A 500 ms pause with the pointer still on a word sends
  `textDocument/hover`; `lsp.hover` does the same at the cursor (no default
  shortcut). A newer request cancels the waiting one.
- The result is a `gl-hover` popover near the word, width-capped to 60
  characters of the editor text and height-capped to half the view, with a
  scroller. Markdown goes through `doc_markup` (gt-core's converter plus a
  hidden GtkSourceView buffer for code-block colours).
- It closes on typing, Escape, the view's vertical scroll, and when the pointer
  leaves the word and the popover (the popover's own motion controller keeps a
  pointer-inside flag, so moving into the documentation does not dismiss it).
- A diagnostic on the same word is shown first, then a rule, then the hover.
  While the popover is open the document's `hovering` flag makes M3a's
  `query-tooltip` handler return false, so only one tooltip is visible.

### 4. Signature help (`gt-ui/src/signature.rs`, `window.rs`)

- The buffer's `insert_text` signal looks at the server's trigger and
  retrigger characters; `,` and `(` request with
  `triggerKind = TriggerCharacter` and `isRetrigger` while open.
  `editor.signature-help` (Ctrl+Shift+Space) requests with `Invoked`.
- The `gl-signature` popover sits above the cursor line (`PositionType::Top`).
  The active parameter is bold, split with the server's UTF-16 label offsets
  (or a simple label's substring); the parameter documentation follows; the
  footer reads `1 of 3`.
- Up and Down cycle overloads while the popover is open and the completion
  list is not. Escape closes both popovers. `)` closes the signature; a cursor
  move outside the call (an unmatched `(` scan) closes it too.

### 5. Commands and defaults

| command | default | notes |
|---|---|---|
| `editor.complete` | Ctrl+Space | checked free in `DEFAULT_SHORTCUTS` |
| `editor.signature-help` | Ctrl+Shift+Space | |
| `editor.word-completion` | none | Settings switch's command |
| `editor.completion-trigger` | none | Settings' Off / As You Type |
| `lsp.hover` | none | as the brief says |

`editor.completion-trigger` has a required Choice argument, so it is
deliberately **not** bindable and has no row in the shortcuts editor;
`editor.word-completion` is bindable and has a row.

### 6. The fake server (`gt-lsp-fake`)

- Advertises completion (resolve + triggers `.`, `:`, `(`), hover and
  signature help (`(`, `,`; retrigger `,`).
- Completion returns four deterministic items: a function, a variable, a
  snippet, and an import item with an `additionalTextEdits` line.
  A word starting `in` returns `isIncomplete: true`.
- `completionItem/resolve` fills Markdown documentation and a detail.
- Hover returns Markdown containing `<b>hostile</b>`, `&` and `<script>`.
- Signature help returns two overloads and parameter offsets; the second
  overload's label has `你好` so the UTF-16 offset is exercised.
- The new integration test drives completion, resolve, hover, signature help
  and `$/cancelRequest` through the real client.

## Verified

- **[observed]** `scripts/check.sh` passes: fmt, clippy `-D warnings`, the
  workspace tests, the release build and `cargo deny check` (`licenses ok`,
  `all checks passed`). It was run twice; see the final counts below.
- **[observed]** Test counts after this part: **297 gt-core**, **12
  gt-save-root**, **183 gt-ui**, **1 fake unit**, **4 fake integration** =
  497 tests, 0 failed, 0 ignored.
- **[observed]** Broadway, fake server: `editor.complete` requested id 3 for
  `"f"`, the fake returned 4 items, the provider logged
  `4 suggestion(s), incomplete false`; `lsp.hover` requested id 4 and logged
  `hover: shown for "fake"`; `editor.signature-help` requested id 5 and logged
  `signature: shown 2 overload(s), parameter Some(0)`.
- **[observed]** Broadway, fake server, acceptance through the debug hook
  `GIMBAL_TEXT_TEST_COMPLETE=fake_import`: the log said
  `accepted "fake_import" (snippet false, 1 additional edit(s))`, and the
  saved file was

  ```rust
  use fake::Thing;
  fn main() {
      fake_import
  }
  ```

  so the auto-import and the main edit arrived together.
- **[observed]** Broadway, fake server, snippet hook: `accepted "fake_snippet"
  (snippet true, 0 additional edit(s))`, and the saved file held
  `fn name(arg: i32) {` with the placeholders' defaults, not `${1:name}`.
- **[observed]** Real `rust-analyzer` 1.95.0 (2026-04-14), scratch Cargo
  project:
  - completion after `String::` requested id 3 at line 4, character 23, and
    returned **63** suggestions (`incomplete true`), including `new`,
    `from_utf8`, `with_capacity`, `from_utf16_lossy`;
  - completion after a `Vec` value's `.` returned **245** suggestions
    (`incomplete true`), including `split_off`, `align_to`, `append`,
    `as_slice`-family names;
  - hover on `println!` at 4:10 returned content and logged
    `hover: shown for "println"`;
  - signature help inside `add(1, ` showed **1** overload with
    `parameter Some(1)`.
- **[observed]** Real marksman 2026-02-08 in a root with an empty `.git`
  (`mkdir`, no git command): completion after `[[` returned one item,
  `"Other"`, for `docs/other.md`.
- **[observed]** A first rust-analyzer hover request at the *start* of the
  word returned null; sending the word's last character fixed it (see
  Decisions). A first code-block highlight read the `foreground` property,
  which GtkTextTag does not expose readably; it uses `foreground_rgba`
  instead. Both were found in the live run and fixed before the final checks.
- **[observed]** All live runs used Broadway, scratch `XDG_*` homes under
  `/tmp/gimbal-text-*`, were under 10 seconds each, and were stopped by PID.
  No pointer, keyboard or compositor injection was used.

## Decisions and deviations

1. **The info pane is GtkSourceCompletion's Details cell.** GtkSourceView
   5.18 exposes no public `GtkSourceCompletionInfo` API in `sourceview5`
   0.11.3; `CompletionColumn::Details` is the documentation slot the widget
   renders, so resolve fills it. There is no separate detached pane to size.
2. **The 150 ms pause is config-only.** `completion_delay` (0–2000 ms) is in
   `config.toml` with the Settings' trigger switch on the Editor page; the
   brief's "setting in the Editor page" is the Off / As You Type row.
3. **`insertReplaceSupport` is answered with the replace range.** The client
   understands `InsertReplaceEdit`; M3b always takes the replace range and
   never the insert alternative.
4. **Hover asks at the word's last character.** A position before the word is
   whitespace to rust-analyzer and returns `null`; the popover still points at
   the whole word.
5. **A snippet's `command` is ignored.** No completion item's `command` is
   executed in M3b, as the brief says; a log line would be added when one is
   seen (the fake sends none).
6. **`editor.completion-trigger` is a Settings command, not a bindable one.**
   Its required Choice argument keeps it out of the shortcuts editor, matching
   M3a's `lsp.set-enabled` precedent.
7. **Kind icons are generated glyph SVGs**, each rasterised with the theme
   accent exactly as M3a's severity marks are. A font-less raster falls back
   to `text-x-generic-symbolic`.
8. **Hover's pointer-inside test is the popover's own motion controller.**
   GdkSurface's device query needs a device, and the popover controller is the
   accurate, GTK-owned answer.
9. **Any `)` closes signature help.** M3b does not parse the call's nesting
   to tell "past the call" from a nested `)`; the unmatched-`(` scan closes it
   when the cursor leaves the call.
10. **`GIMBAL_TEXT_TEST_COMPLETE=<label>`** is a `#[cfg(debug_assertions)]`
    hook for the Broadway run: when a completion list arrives, it accepts that
    label through the same `accept_completion` path. Release builds contain no
    branch that reads it.

## API citations

- `sourceview5-0.11.3:src/subclass/completion_provider.rs:61` —
  `populate_future`; `:1` — the interface trait. `src/auto/completion_context.rs:51`
  — `bounds`; `:143` — `view`; `:154` — `word`; `:177` — `set_proposals_for_provider`.
- `sourceview5-0.11.3:src/auto/completion.rs:34` — `add_provider`; `:77` —
  `remove_provider`; `:139/150` — `fuzzy_highlight` / `fuzzy_match`.
- `sourceview5-0.11.3:src/auto/completion_cell.rs:46` — `column`; `:86` —
  `set_markup`; `:97` — `set_paintable`; `:108` — `set_text`.
- `sourceview5-0.11.3:src/auto/completion_words.rs:24` — `new`; `:106` —
  `register`; `:118` — `unregister`; `:127` — `minimum_word_size`.
- `sourceview5-0.11.3:src/auto/snippet.rs:37` — `new_parsed`;
  `src/view.rs:17` — `ViewManualExt::push_snippet`; `src/prelude.rs:3` — the
  trait is in the prelude.
- `gtk4-0.11.5:src/auto/text_buffer.rs:156` — `begin_user_action`; `:211` —
  `delete`; `:277` — `end_user_action`; `:575` — `insert`; `:732` —
  `place_cursor`; `:858` — `undo`.
- `gtk4-0.11.5:src/auto/text_view.rs:711` — `iter_location`; `:758` —
  `line_yrange`; `src/auto/text_tag.rs:833` — `foreground_rgba` (the readable
  getter; `foreground` itself is write-only).
- `gdk4-0.11.5:src/auto/texture.rs:29` — `Texture::for_pixbuf` (deprecated in
  4.20 but the pinned binding still exposes it; the call carries an
  `#[allow(deprecated)]`).
- `gdk-pixbuf-0.22.11:src/auto/pixbuf_loader.rs:27` — `PixbufLoader::new`;
  `:112` — `set_size`; `:120` — `write`; `:69` — `close`; `:100` — `pixbuf`.
- `lsp-types-0.97.0:src/completion.rs:408` — `CompletionList`; `:419` —
  `CompletionItem`; `:261` — `CompletionTextEdit`; `:248` —
  `InsertReplaceEdit`; `src/hover.rs:99` — `Hover`; `src/signature_help.rs:150`
  — `SignatureHelp`; `:161` — `SignatureInformation`; `:184` —
  `ParameterInformation`; `:195` — `ParameterLabel`.
- `pulldown-cmark-0.13.6:src/lib.rs:154` — `Tag`; `:384` — `TagEnd`.
- `gt-core:crates/gt-core/src/lsp/features.rs` — the reduced capabilities;
  `lsp/requests.rs` — the result parsers and snippet fallback;
  `markdown_pango.rs` — the converter.
- `gt-ui:crates/gt-ui/src/completion.rs` — the provider and proposals;
  `hover.rs` / `signature.rs` — the popovers; `doc_markup.rs` — the
  Markdown→Pango bridge and code-block colours; `window.rs` — the requests,
  acceptance, controllers and settings hookup.

## Needs a hand test

- Completion as you type: pause 150 ms mid-word, a popup appears; continue
  typing and it narrows; Backspace and it widens; Escape closes it.
- Off: nothing opens while typing; Ctrl+Space still opens it.
- `triggerCharacters`: typing `.` and `(` after a server that lists them
  opens the list immediately.
- Each keystroke cancels the previous request (the log shows
  `$/cancelRequest`); an incomplete server list is asked again.
- Rows show the kind glyph, label and dimmed detail; selecting a row fills the
  documentation after `resolve`; Markdown lists and code blocks render; a
  hostile `<b>` from the server shows as text.
- Accepting with Enter and Tab inserts the item; one Ctrl+Z takes back the
  main edit and every auto-import; the detail pane closes.
- A snippet accepts with its placeholders; Tab and Shift+Tab move between
  them; Escape leaves the snippet; a deliberately broken snippet inserts its
  plain text and logs the failure.
- Word completion appears below the server's rows; its switch hides it.
- Hover: rest 500 ms on a word; the popover appears near it; a long result
  scrolls; it closes on typing, Escape, scroll, and moving to whitespace; it
  stays open while the pointer is over the text.
- A word with a diagnostic shows the message, a rule, then the hover; the
  squiggle tooltip does not also appear.
- `lsp.hover` at the cursor works with no shortcut.
- Signature help opens on `(` and `,`, bolds the active parameter, shows the
  parameter documentation and `1 of N`; Up/Down cycle; Escape and `)` close;
  moving out of the call closes it; with completion open the signature stays
  above the line and Up/Down go to the completion list.
- Settings: the trigger switch persists, Word Completion persists, both apply
  to already-open tabs.
- rust-analyzer and marksman hand checks from the brief (the agent's live
  logs are above; a person should confirm the popups look right).

## Outside my files

- `TESTING-BACKLOG.md` was not edited because the Output list does not name
  it; the list above is for Claude to copy.
- No ☰ menu entries were added for completion, hover or signature help; the
  commands exist, have defaults where the brief gives them, and are bindable
  through M2e. A menu group can follow in a later part if wanted.
- `completion_delay` has no Settings row; it is a config key with a safe
  default. Adding a numeric row means a new Settings control pattern, which
  the brief did not ask for.

## r1 — completion row text and empty LSP responses

- **[read]** `TypedText` displays the label with GtkSourceView's fuzzy-match
  highlighting. `Before` is empty, `After` displays the dimmed item detail,
  and `Comment` displays `labelDetails.description` when present. Exact
  duplicates across these cells are suppressed. For example, rust-analyzer
  sends `None` as both the label and the detail for that enum variant.
- **[read]** The empty response logs live in `window.rs`, where the hover and
  signature response handlers receive the result. They use the original
  request's zero-based line and UTF-16 column. Signature help logs both a
  null result and an empty signature list.
- **[observed]** The GTK regression test bound all six columns through
  `CompletionProvider::display`. It verified the label, dimmed detail and
  description, then reused the cells with proposals that repeated their label
  or detail and verified that old or duplicate text cleared.
- **[observed]** `scripts/check.sh` passed twice in a row on the finished code.
  Each run passed all 498 tests, plus formatting, Clippy, the release build
  and `cargo deny check`.
- **[observed]** On private Broadway, `editor.complete` at `v` in a scratch
  Cargo project returned 139 suggestions from rust-analyzer 1.95.0. The
  popup showed `None`, `Err`, `Ok` and `Some` once each, and `value` with
  its matched `v` highlighted and its `String` detail dimmed. The same run
  logged `signature: no signature at 4:5` and
  `hover: no hover content at 4:4`. The
  [Broadway screenshot](/tmp/gimbal-text-m3b-r1.svGYIS/final-live/completion.png)
  is available for Claude's visual review.
- **[read]** API references are `sourceview5-0.11.3:src/auto/completion.rs:139`
  for `fuzzy_highlight`, `src/auto/completion_context.rs:142` for `word`,
  `src/auto/completion_cell.rs:115` for `set_text_with_attributes` and
  `src/auto/completion_provider.rs:36` for `display`.
