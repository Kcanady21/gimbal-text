# M3a — the language-server client and diagnostics

Date: 2026-12-01. Base: `main` at `59cf991` (M2f), as the brief says. Only
`Cargo.toml`, `Cargo.lock`, `crates/gt-core/**`, `crates/gt-ui/**`,
`crates/gt-lsp-fake/**` (new) and this note changed.

**No git command changed anything.** One accidental read-only `git status` was
run while orienting in the repository before any edit; it reported a clean
tree and was not repeated. No staging, commit, branch or remote command was
run.

Unless a line says **[observed]** or **[inferred]**, a statement about the code,
a crate or a specification is **[read]** from this repository, the pinned crate
sources named in the citations, or the brief.

## What landed

### 1. The client (`gt-core/src/lsp/`, no GTK)

New modules:

- `frame.rs` — the JSON-RPC transport. `Content-Length` headers, case-
  insensitive header names, a 64 MiB cap, `read_message` and `write_message`.
  No async runtime.
- `position.rs` — character ↔ UTF-16 within a line.
- `sync.rs` — `TextEdit`, its LSP JSON shape, and `apply_edits` (the same edit
  list applied to a plain `String`; this is the incremental-sync test).
- `servers.rs` — the built-in table, `PATH` detection, root detection and the
  config override resolution.
- `client.rs` — one process, its reader/writer/stderr threads, the supervisor,
  the crash back-off, and `LspManager` for the UI.
- `mod.rs` — `file_uri` (percent-encoded `file://` paths) and `server_name`.

Lifecycle **[read, tested]**:

1. `initialize` with only M3a's capabilities: `general.positionEncodings =
   ["utf-16"]`, text-document synchronization (`didSave = true`), and the
   `workspace.configuration` / `workspaceFolders` the client truly answers.
2. `initialized` is sent when the initialize response arrives.
3. `didOpen` is sent only after `Ready`, so it follows `initialized`.
4. `shutdown` on the last document's `didClose`, on `lsp.stop`, on window close
   and on app quit; `exit` follows the shutdown response. The supervisor kills
   the child after 2 s if it has not exited.

Crashes **[read, tested]**:

- a crash restarts after 1 s, then 3 s, then 10 s;
- the third crash inside 5 minutes stops the restarts and emits `Crashed {
  gave_up: true }`; the window shows the toast
  `"<server> stopped working. Restart it from the menu."`;
- `lsp.restart` and Settings' Restart stop the old supervisor and start a new
  one, which resets the count.

Transport details:

- One reader thread and one writer thread per process, plus a stderr thread.
- All messages go to the GTK loop over `async-channel` as `ServerEvent`s. The
  manager and its tests never need GTK.
- Server requests answered: `workspace/configuration` (the configured
  `settings`, or `null`), `window/workDoneProgress/create` and
  `client/registerCapability` (both `null`). Unknown requests also get `null`.
- `$/cancelRequest` is exposed by `LspManager::cancel_request` for M3b; M3a's
  only requests are the client's own initialize/shutdown.
- `Content-Length` framing is written by hand; **no crate with its own async
  runtime** is used.
- `summarize` logs a message's method and id, never a whole didChange body.

### 2. The server table and config

Built-ins, started only when the program is on `PATH`:

| Language id | Command | Notes |
|---|---|---|
| `nix` | `nixd` | M3d supplies the `/etc/gimbal` settings; M3a leaves a placeholder and sends no invented options |
| `rust` | `rust-analyzer` | |
| `python` | `basedpyright-langserver --stdio`, else `pyright-langserver --stdio` | first found wins |
| `sh` | `bash-language-server start` | |
| `markdown` | `marksman server` | |
| `r` | `R --slave -e "languageserver::run()"` | |

The ids are the GtkSourceView ids named in the brief.

`config.toml`:

```toml
[lsp.rust]
command = ["rust-analyzer", "--stdio"]
enabled = true
settings = { check = { command = "clippy" } }
```

`Config.lsp` is parsed into `LspOverride { command, enabled, settings }`.
`settings` is converted from TOML to `serde_json::Value` and sent both as
`initializationOptions` and as the `workspace/configuration` result.
`config::write_lsp_enabled` writes only `lsp.<language>.enabled`, keeping every
comment, other key and inline table **[read, tested]**.

Roots: the window's project when the file is inside it; otherwise the nearest
parent with `Cargo.toml`, `flake.nix`, `pyproject.toml`, `.git`, or
`DESCRIPTION` (R only); otherwise the file's own folder. The root is sent as a
folder URI (trailing `/`) in both `rootUri` and `workspaceFolders`.

### 3. Document sync (`gt-ui`)

- One `Document` is one server document, and the manager keeps a per-URI
  reference count so two windows showing the same file share one `didOpen`.
  `didOpen` is sent after the first view's load and whenever a document's
  server reaches `Ready` (including after a crash restart); `didClose` is sent
  when the last window's last view closes.
- `insert-text` and `delete-range` are connected once per document, not once
  per view. Both signals fire **before** GTK changes the text
  (`gtk-4.22.4:gtk/gtktextbuffer.c:1314,2109`), so their iterators name the
  pre-edit positions.
  - An insertion sends a point range with the inserted text.
  - A deletion sends the range with an empty text. Reading the removed text
    from the still-present buffer would turn a deletion into a no-op
    replacement; the live run caught that and it is fixed.
  - Edits are batched for 30 ms, then sent as one `didChange` with the next
    version. A full-sync server gets the whole text instead, debounced 150 ms.
- `didSave` is sent after a successful save; the text is included only when the
  server's `save.includeText` is true.
- Untitled buffers are never sent. Files over 8 MiB are never sent. Read-only
  `/nix/store` files are sent `didOpen` for diagnostics, but no `didChange`
  or `didSave` (the editor is read-only there).
- Diagnostics are mapped to the buffer's current text through
  `diagnostics::map`; a publish with a version older than the last sent version
  is dropped, and a new publish replaces the file's previous set.

### 4. Diagnostics

- **Squiggles**: a `GtkTextTag` per diagnostic. A diagnostic spanning several
  lines underlines to the end of its first line; its Problems row opens at the
  first character. Error uses Pango's error
  underline, warning and information use a single underline, deprecated uses
  strikethrough. Hint and Unnecessary use Pango's low underline at 60 % alpha.
  Pango text tags have no dotted stroke; the low/faint line is the closest
  available tag rendering. Colours come from the theme's error, warning and
  accent roles, moved to WCAG AA against the editor's own background (the
  fixed reading-scheme base in M2u's modes).
- **Margin**: one GtkSourceView mark category per severity. The symbolic icons
  are embedded SVGs built with the theme colour and rasterised to the
  `GdkPixbuf` that `MarkAttributes` requires.
- **Tooltip**: the tag under the pointer carries the message, source and code.
- **Problems page**: the fourth segment, `Files | Search | Outline | Problems`.
  Outline is M3d's placeholder. Problems groups open files with diagnostics by
  path and count, then one row per diagnostic with its severity icon, 1-based
  line and the message folded/trimmed to 200 characters like M2b's search rows.
  Clicking a row opens the file and selects the range. The filter is
  `Errors | Warnings | All`.
- **Status bar**: `✕ N ⚠ M` for the window's open documents; clicking it opens
  Problems. The focused document's server state shows as `LS: starting`,
  `ready`, `stopped` or `crashed`, with the server's name as the tooltip.
- **Commands**: `lsp.next-diagnostic`, `lsp.previous-diagnostic` (no default
  shortcuts), `view.problems`, `lsp.restart`, `lsp.stop`, `lsp.show-log`,
  plus `lsp.set-enabled`, `lsp.restart-language` and `lsp.stop-language` for
  Settings. The ☰ menu's **Language Servers** group carries Problems, next and
  previous diagnostic, Restart, Stop and Show Log. `lsp.show-log` opens the log
  file as a tab at its last `lsp:` line.

### 5. Settings

The Editor page gains a **Language Servers** group. Each built-in shows its
label, the command that will run, `found` or `not found on PATH`, an on/off
switch and **Restart**. Editing a command or settings stays in `config.toml`,
with a note saying so. A switch calls `lsp.set-enabled`, which writes
`enabled` and applies immediately; Restart calls `lsp.restart-language`.

### 6. The fake server (`crates/gt-lsp-fake`)

A tiny binary-only crate (`serde_json` only):

- answers `initialize`, `initialized`, `shutdown` and `exit`;
- stores the document and applies the same UTF-16 ranges the client sends;
- publishes a diagnostic per line containing `ERR`, `WARN`, `HINT`,
  `UNNECESSARY` or `DEPRECATED`, with UTF-16 ranges;
- `--full-sync` advertises full sync;
- `--crash-after N` exits after N messages;
- `--log PATH` appends every received message and its document copy, and all
  of it also goes to stderr (which the client logs at `log_verbose`).

Its integration tests drive the real client, not a mock:

- `initialize_open_diagnostics_incremental_sync_and_shutdown` — handshake,
  UTF-16 diagnostics, incremental replay against the fake's own copy, and
  `didClose` → `Stopped`;
- `three_crashes_in_the_window_stop_the_restarts` — 1/3/10 back-off with a short
  test back-off, then give-up on the third crash;
- `a_full_sync_server_gets_the_whole_text`.

The gt-ui test `the_fake_server_draws_and_replaces_diagnostics` inserts the
fake into the Rust entry through `State::set_lsp_command_for_test`, opens a
UTF-16 file, checks the mapped error, edits it with real buffer operations,
checks the replacement warning, and closes the document. It never depends on
Kyle's `PATH` for the fake.

## New crates

| crate | version | licence | reason |
|---|---|---|---|
| `lsp-types` | `=0.97.0` | MIT | the protocol's Position, Range, Diagnostic, InitializeResult, ServerCapabilities and PublishDiagnosticsParams types; data only |
| `serde_json` | `=1.0.151` | MIT OR Apache-2.0 | builds/reads JSON-RPC envelopes and carries `settings` |
| `gdk-pixbuf` | `=0.22.11` | MIT | rasterises the embedded severity SVGs for GtkSourceView's `MarkAttributes`, whose API takes a `GdkPixbuf` rather than a paintable |

New transitive crates in `Cargo.lock`: `fluent-uri 0.1.4` (MIT, lsp-types'
URI), `serde_repr 0.1.21` (MIT/Apache-2.0), `zmij 1.0.23` (MIT/Apache-2.0) and
`bitflags 1.3.2` (MIT/Apache-2.0). `cargo deny check` reports `licenses ok`.
`deny.toml` needed no change.

## The UTF-16 rules

- LSP positions count UTF-16 code units; GtkTextIter counts Unicode characters.
- One character > U+FFFF (an emoji) is one character and two UTF-16 units.
- `char_to_utf16` sums 1 or 2 per character; `utf16_to_char` walks characters and
  returns the character index.
- A column inside a surrogate pair rounds **down** to the character that starts
  the pair; that is the only position GtkTextIter can name.
- A column past the line clamps to its end; a line past the text clamps to the
  last line in `diagnostics::map`.
- The tests cover ASCII, `café`, an emoji, CJK, a range after an emoji, an
  inverted range, a deletion across lines, and an edit at the end of a line.

## API citations

- `lsp-types-0.97.0:src/lib.rs:240` — `Position`; `:260` — `Range`; `:356` —
  `Diagnostic`; `:447` — `DiagnosticSeverity`; `:1612` —
  `InitializeResult`; `:1798` — `ServerCapabilities`; `:1741` —
  `TextDocumentSyncCapability`; `:2421` — `PublishDiagnosticsParams`.
- `lsp-types-0.97.0:src/uri.rs:6` — `Uri` is `fluent_uri` with string
  serialization; the client keeps its own percent-encoded `file_uri`.
- `async-channel-2.5.0:src/lib.rs:230` — `try_send`; `:324` — `send_blocking`;
  `:673` — `recv`.
- `gtk-4.22.4:gtk/gtktextbuffer.c:1314` — `insert-text` is emitted before the
  default handler inserts; `:2109` — `delete-range` likewise before deletion.
- `gtk4-0.11.5:src/auto/text_tag.rs:1257` — `TextTag::set_underline`;
  `:1267` — `set_underline_rgba`; `src/auto/text_view.rs:1240` —
  `TextView::window_to_buffer_coords`; `src/auto/widget.rs:1785` —
  `connect_query_tooltip`.
- `pango-0.22.9:src/auto/enums.rs:2706` — `Underline` (`Error`, `Low`,
  `Single`; this version has no `Warning`).
- `sourceview5-0.11.3:src/auto/buffer.rs:160` — `create_source_mark`; `:351` —
  `remove_source_marks`; `src/auto/view.rs:885` — `set_mark_attributes`;
  `src/auto/mark_attributes.rs:151` — `set_pixbuf`.
- `gdk-pixbuf-0.22.11:src/auto/pixbuf_loader.rs:27` — `PixbufLoader::new`;
  `:112` — `set_size`; `:120` — `write`; `:69` — `close`; `:100` — `pixbuf`.
- `gtk4-0.11.5:src/auto/image.rs:206` — `set_paintable`, used instead of the
  deprecated `set_from_pixbuf`.
- `gt-core:crates/gt-core/src/lsp/position.rs` — the pure conversions;
  `lsp/sync.rs` — `apply_edits`; `lsp/frame.rs` — the transport;
  `lsp/servers.rs` — the table and roots; `lsp/client.rs` — the supervisor.
- `gt-ui:crates/gt-ui/src/diagnostics.rs` — the LSP→buffer mapping and the
  severity icons; `window.rs` — sync, tags, marks, tooltip, status;
  `sidebar.rs` — the Problems tree; `settings.rs` — the Language Servers group.

## Verified

- **[observed]** `cargo fmt --all` and `scripts/check.sh` pass twice in a row.
  Final counts: **279 gt-core**, **12 gt-save-root**, **173 gt-ui**, **1 fake
  unit**, **3 fake integration** = 468 tests, 0 failed, 0 ignored. Clippy
  `-D warnings`, the release build and `cargo deny check` pass.
- **[observed]** The fake-server Broadway run (below) covers start, initialize,
  didOpen, one incremental didChange, diagnostics, a crash and its 1 s restart,
  a re-didOpen after the restart, the Problems page, didClose, shutdown and
  stopped.
- **[observed]** Real `rust-analyzer` (1.95.0 toolchain, 2026-12-01) on a
  scratch Cargo project with `let number: i32 = "not a number";` published two
  diagnostics about 1.5 s after didOpen:
  `/tmp/gimbal-text-m3a-real/project/src/main.rs:2 error: mismatched types`
  and `:2 hint: expected due to this`.
- **[observed]** Real `marksman` (2026-02-08, `~/.local/bin`) starts and
  initializes with `sync Full`. In the M3a scratch trees it warned
  `Workspace folder is bogus` and sent no `publishDiagnostics`. r1 found why:
  those roots had no `.git`, `.hg`, `.svn`, `.jj` or `.marksman.toml`, which
  marksman looks for before it indexes a folder. With an empty `.git`
  directory in the scratch project's root it publishes both broken-link
  diagnostics about 0.24 s after `didOpen` (see r1 below). The handshake was
  never the problem.

## Broadway live run

**[observed]** Started `gtk4-broadwayd --port 8090 --address 127.0.0.1 :8` and
the app with `GDK_BACKEND=broadway BROADWAY_DISPLAY=:8`, scratch
`XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` under
`/tmp/gimbal-text-m3a-run`, `GIMBAL_LOG=1`, and a scratch config:

```toml
restore_session = false
[lsp.rust]
command = ["…/target/debug/gt-lsp-fake", "--crash-after", "4"]
enabled = true
settings = { live = true }
```

The file had an `ERR` comment; the debug-only
`GIMBAL_TEXT_TEST_LSP_EDIT=" WARN inserted"` inserted a `WARN` line after
1.2 s, so a real incremental `didChange` reached the fake without input
injection. `view.problems` and `tab.close-discard` were dispatched with
`gapplication action`. Both processes were stopped by PID.

```text
lsp: gt-lsp-fake starting: .../gt-lsp-fake --crash-after 4 (root .../project)
lsp: send gt-lsp-fake: request initialize id 1
fake: reply {"id":1,...,"capabilities":{"positionEncoding":"utf-16",
  "textDocumentSync":{"change":2,"openClose":true,"save":{"includeText":true}}},...}
lsp: gt-lsp-fake ready: sync Incremental, include text on save: true
lsp: didOpen file:///.../project/main.rs (rust, 65 byte(s))
lsp: applied 1 of 1 diagnostic(s) (version Some(1))
problems: 1 row(s), filter All
...
file:///.../project/main.rs didChange v2 (1 incremental edit(s))
fake: doc file:///.../project/main.rs v2 "fn main() {\n WARN inserted    let bad = 1; // ERR here\n ... }"
fake: publish 2 diagnostic(s) ... v2
lsp: applied 2 of 2 diagnostic(s) (version Some(2))
problems: 2 row(s), filter All
lsp: gt-lsp-fake crashed; restarting in 1000 ms
lsp: gt-lsp-fake starting: .../gt-lsp-fake --crash-after 4 (root .../project)
lsp: gt-lsp-fake ready: sync Incremental, include text on save: true
lsp: didOpen file:///.../project/main.rs (rust, 79 byte(s))
lsp: applied 2 of 2 diagnostic(s) (version Some(1))
...
sidebar: page problems
lsp: didClose file:///.../project/main.rs
lsp: send gt-lsp-fake: request shutdown id 2
lsp: gt-lsp-fake stopped
```

The two-diagnostics count after the edit is the inserted `WARN` line plus the
existing `ERR` line. The shutdown and `stopped` lines are after the close
command; the fake's own `recv shutdown` line can be lost when the app exits
before the stderr thread drains, but the client wrote `shutdown id 2` and the
child exited, which is what produced `stopped`.

The real-server runs used the same scratch trees, were each under 9 s, and
were stopped by PID. No pointer, keyboard or compositor injection was used.

## Decisions and deviations

1. **Hint/Unnecessary are a low, faint underline, not a dotted one.** Pango
   text tags offer no dotted underline; `Underline::Low` at 60 % alpha is the
   closest tag rendering. Deprecated is strikethrough as the brief asks.
2. **`lsp.restart` and `lsp.stop` take no argument** (the focused document's
   server), so they are bindable and have installed actions. Settings needs a
   language, so it uses the extra `lsp.restart-language` and
   `lsp.stop-language` commands. `lsp.set-enabled` carries language + bool.
3. **The manager keeps a document's `didOpen` counted across a crash restart.**
   The replacement process must still receive `didOpen`; the manager therefore
   re-sends it on `Ready` even though the URI is already in its set. This was
   visible as a duplicate only when a session restore and a command-line open
   both opened the same file; the fresh live run has one `didOpen`.
4. **A close pauses 500 ms after sending `didClose`/`shutdown`.** Without it the
   app process could exit before the writer thread put the request on the pipe.
   The supervisor still kills a server that has not exited after 2 s; this
   pause only protects the graceful request at an immediate close.
5. **The client reuses the same client id across a crash restart** so the
   window's documents keep their server. `ensure` starts a fresh process for a
   `Stopped` or `Failed` key; a `Crashed` key waits for the supervisor's own
   back-off.
6. **Full-sync servers are detected from `TextDocumentSyncOptions.change` or
   `TextDocumentSyncKind`.** A missing sync capability means no changes are
   sent. The negotiated `save.includeText` controls the didSave payload.
7. **Files over 8 MiB are not sent, and `/nix/store` files are opened for
   diagnostics only.** Untitled buffers are never attached.
8. **The Problems page lists files that have diagnostics.** Servers only know
   open documents, so this is the project's open files with diagnostics. A
   project file that is not open cannot have a server diagnostic yet.
9. **`lsp.show-log` opens the log as a tab.** There is no separate log window;
   the tab starts at the last ` lsp: ` line and the user can scroll.
10. **The server's stderr is logged at `log_verbose`, labelled with its name.**
    `Traffic` summaries are also verbose, so a normal log stays readable.
11. **`GIMBAL_TEXT_TEST_LSP_EDIT`** is a `#[cfg(debug_assertions)]` hook for the
    Broadway run; it inserts one string on the second line 1.2 s after a load.
    Release builds contain no branch that reads it.
12. **One read-only `git status`** was run by mistake at the start (see the
    header). It changed nothing and was not repeated.

## Needs a hand test

- Squiggles: an error, warning, information and hint from a real server; the
  colours follow the theme and stay readable in Light on Gray and Dark on
  White; the hint is faint and deprecated is struck through.
- Hovering a squiggle shows the message, source and code; hovering elsewhere
  shows no tooltip.
- The margin icons appear at the right line, follow a theme change, and clear
  when a publish has no diagnostics. Hovering an icon shows the squiggle's
  tooltip; with one error and one warning on a line only the error icon is
  drawn. The column stays icon-wide even when the document has no marks.
- Problems: the fourth segment opens the grouped tree; counts match the files;
  the three filters show the right rows; clicking a row opens the file at the
  range and selects it; a file with no diagnostics is absent.
- The status bar's `✕ N ⚠ M` matches the tree and opens Problems on click; the
  focused document's `LS:` state and tooltip change through starting/ready/
  stopped/crashed.
- Settings: every built-in shows its command and found/not-found state; an
  off switch writes `enabled = false`; Restart resets a stopped server; editing
  the command in `config.toml` and restarting applies it.
- `lsp.next-diagnostic` / `previous` step and wrap, with no default shortcut;
  `lsp.show-log` opens at the last lsp line.
- A full-sync server (the fake with `--full-sync`) receives one whole-text
  change after a 150 ms pause.
- An untitled buffer, a file over 8 MiB, and a `/nix/store` file are not
  changed; the Nix-store file still gets `didOpen` diagnostics.
- A server crash restarts after 1 s, 3 s, 10 s; the third within five minutes
  shows the toast; Restart resets it.
- Window close and app quit send `didClose`, `shutdown` and `exit`; a server
  that ignores shutdown is killed after 2 s.

## Outside my files

- `TESTING-BACKLOG.md` was not edited because the Output list names only the
  files above; the hand-test list is here for Claude to copy.
- The marksman version installed on this machine needs a recognised workspace
  root (`.git`, `.hg`, `.svn`, `.jj` or `.marksman.toml`); without one it says
  `Workspace folder is bogus` and publishes nothing. A root with an empty
  `.git` directory works. This is corrected in r1 below; a newer marksman may
  relax the rule.
- `rust-analyzer` wrote its own target/cache paths under the scratch project
  and XDG cache; no user config was touched.

## r1 (2026-12-01): the margin marks

Only `crates/gt-ui/src/window.rs`, `crates/gt-ui/src/diagnostics.rs` and this
note changed. `look/**` needed no change: `TEXT_EDITOR` and `scaled` already
hold the size rule.

### What changed

1. `make_view` — the one factory for a first view, a second view of the same
   document and a restored view — now calls `view.set_show_line_marks(true)`
   (`sourceview5-0.11.3:src/auto/view.rs:904`). The mark categories and their
   `GtkSourceMark`s existed, but GtkSourceView draws the gutter's mark column
   only when this property is on.
2. `diagnostics::mark_icon_px(scale, editor_zoom)` is the icon edge:
   `scaled(TEXT_EDITOR * editor_zoom, scale)` (`look/tokens.rs`). It uses the
   same arithmetic as the `.gl-editor` font-size rule in `look/css.rs`, so the
   icon follows the editor text and `editor_zoom`, and rounds once to whole
   pixels. It replaces the old fixed `scaled(14.0, scale)`.
3. `diagnostics::most_severe_per_line` keeps one `UiDiagnostic` per line — the
   lowest `Severity`, whose derived order is `Error < Warning < Info < Hint`.
   The draw code creates one source mark per line in that severity's category.
   A tie keeps the first diagnostic, which also supplies the tooltip. The
   Problems page is unchanged and still lists every diagnostic.
4. Each severity's `MarkAttributes` connects `query-tooltip-text`
   (`sourceview5-0.11.3:src/auto/mark_attributes.rs:191`) and looks the mark's
   name up in the same `tooltips` map the squiggle tags use. Hovering a mark
   therefore shows the squiggle's message, source and code.
5. `the_gutter_draws_one_mark_per_diagnostic_line` (`#[gtk::test]` in
   `window.rs`) realises a view, draws one error and one warning on different
   lines, and asserts `shows_line_marks()`, a visible gutter, and one mark in
   each expected category with none in the other. The pure per-line rule has
   its own tests in `diagnostics.rs`, including the tie and every severity.

### Mark column width **[observed]**

A temporary GTK probe (removed after measuring) gave these gutter widths at
scale 1.00, with line numbers off and a 16 px icon:

| state | gutter width |
|---|---|
| `show-line-marks` off, no marks | 0 px |
| `show-line-marks` on, no marks | 18 px |
| `show-line-marks` on, one mark | 18 px |

GtkSourceView 5.18 does not collapse the mark column when the document has no
marks: it keeps the icon width plus its padding. Gimbal therefore keeps it at
the icon width, as the brief allows.

### Broadway, marksman **[observed]**

Scratch root `/tmp/gimbal-text-m3a-r1-run/proj` with an empty `.git` directory
(`mkdir`; no git command was run) and `docs/notes.md`:

```markdown
# Notes

See [[nowhere]].

See [the other](nope.md).
```

The app ran with `GDK_BACKEND=broadway`, private XDG homes and
`GIMBAL_LOG=1`, and was stopped by PID after 7 s. Its stderr
(`/tmp/gimbal-text-m3a-r1-run/app5.err`):

```text
lsp: marksman ready: sync Full, include text on save: false
lsp: didOpen file:///.../proj/docs/notes.md (markdown, 50 byte(s))
lsp: marksman published 2 diagnostic(s) for file:///.../proj/docs/notes.md (version None)
lsp: applied 2 of 2 diagnostic(s) (version None)
lsp: margin mark line 3: error
lsp: margin mark line 5: warning
problems: 2 row(s), filter All
```

With both links on line 3 instead, the same run logged only
`margin mark line 3: error` while Problems still showed 2 rows: that is the
most-severe-per-line rule working.

### The marksman paragraph, corrected

The r1 investigation ran a direct JSON-RPC probe (no Gimbal code) and the app's
own client against several scratch roots.

- **[observed]** marksman 2026-02-08 looks for `.git`, `.hg`, `.svn`, `.jj` or
  `.marksman.toml` in the workspace root (its file accesses under `strace`).
  Finding none, it logs `Workspace folder is bogus` and publishes no
  diagnostics, even for `[[nowhere]]`. A root with an empty `.git` directory
  is accepted and publishes both diagnostics.
- **[observed]** The earlier M3a "bogus" runs used scratch roots with no such
  marker, which is why they saw nothing. It was not a broken handshake and not
  the trailing `/`: the same client works once the root is a folder marksman
  recognises.
- **[inferred]** A user editing Markdown inside any git checkout (or a folder
  with `.marksman.toml`) gets marksman's diagnostics; a bare folder does not.

No git command was run in r1; the `.git` marker is an empty directory.

### Verified **[observed]**

`scripts/check.sh` passes twice in a row after the r1 change
(`/tmp/gimbal-text-m3a-r1-run/check-r1-1.log` and `check-r1-2.log`). Final
counts: **279 gt-core**, **12 gt-save-root**, **176 gt-ui**, **1 fake unit**,
**3 fake integration** = 471 tests, 0 failed, 0 ignored. Clippy
`-D warnings`, the release build and `cargo deny check` pass.

### Needs a hand test

- Claude should check the margin by eye in Broadway: two icons on the right
  lines for the two links, the error icon only when both links share a line,
  and the same tooltip on the icon as on the squiggle. No pointer injection was
  used by the agent.
