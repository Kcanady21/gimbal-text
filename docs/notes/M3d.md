# M3d — Outline and nixd

## Outline

- **[read]** Outline occupies the third sidebar segment. Its GTK tree expands the first two branching levels, shows kind glyphs and dimmed details, and displays the source above the rows. The case-insensitive name filter keeps and opens the ancestors of each match. A file with no symbols shows “No outline for this file.”
- **[read]** A server request names the focused document and follows its pending buffer synchronization. Edits cancel the in-flight request immediately and schedule a replacement after 500 ms. Switching documents, hiding Outline, or changing the serving client discards the old request. The server result replaces any fallback once it arrives for the current buffer revision.
- **[read]** Hierarchical replies preserve the server tree. For flat replies, matching `containerName` values provide display hints. A candidate whose range encloses the child wins over proximity. Cycles and chains beyond 64 levels are broken into roots. Flat replies supply only a location range, so that range also provides the jump target.
- **[read]** A 150 ms cursor debounce selects and scrolls to the deepest containing visible symbol while preserving keyboard focus. Row activation uses `selectionRange` and records a navigation step in the focused tile. Fallback offsets are read from UTF-8 source and use the same UTF-16-to-editor-character conversion as server jumps.

## Fallback readers

- **[read]** Markdown uses the preview's pulldown-cmark options for ATX and Setext headings. Its sections extend to the next heading of the same or higher level, or to the end of the file. Fenced code supplies no headings.
- **[read]** The Nix reader recognizes plain returned attrsets after function arguments, top-level `let`, `rec`, and simple `with` or `assert` prefixes. It merges dotted and nested assignments in source order. Each scope shows two path components, and deeper assignments contribute to a count. A merged path jumps to the first definition and follows the cursor across its separate source ranges. `imports`, `options` and `config` are named module blocks, and top-level bindings appear under `let`.
- **[read]** For flakes, the reader shows `inputs.*` and the named attrs of a literal returned `outputs` set. This includes Gimbal's `nixosConfigurations` and its host names. A dynamic segment folds into the nearest visible static ancestor. The fixture includes the origin of the Gimbal OS source it copies.
- **[read]** The reader treats comments, quoted and indented strings, and interpolations as lexical regions. On an unbalanced attrset it can resume at dedented assignments. Recovery depends on indentation and which delimiters remain visible. It skips `inherit` and escaped or interpolated attribute names, examines ordinary nested literal sets up to 48 levels for counts, and leaves imports, `mkIf`, `mkMerge`, computed attrsets, and function calls to a language server.

## nixd

- **[read]** On startup, the default flake search order is `/etc/gimbal`, `/etc/nixos`, and then the window project if its flake defines a statically recognizable `nixosConfigurations` output. The startup log includes the selected folder, hostname rule, override status, and effective formatter command.
- **[read]** The editor builds quoted strings for nixd. Its NixOS expression selects the host by the kernel hostname and falls back to the first configuration name in lexical order. nixd evaluates the Home Manager guard on that same selected configuration, yielding either its user suboptions or an empty set. The guard lets imported modules participate in detection. Each user setting overlays the corresponding default key recursively.
- **[read]** With no flake, package and option providers use nixd's own defaults. If `nixfmt` is on PATH, it supplies the formatting command unless overridden. Nix settings are scoped to the nixd executable. Both `/nix/store` and `/etc/static` use the generated-file protection, including paths that pass through them via links. Language-server completions remain queryable and accepting one cannot change a protected buffer. The built-in word provider is detached from read-only views because it writes directly to the buffer.
- **[observed]** This Ubuntu desktop has no nixd. The current Gimbal OS checkout has no explicit nixd package entry in its Nix files. Installing it for the system and validating the resulting VM are separate from the editor changes allowed by this brief.

## Broadway and automated checks

- **[observed]** The private Broadway tests exercise the bound row labels, name filtering and its empty result, cursor follow without focus transfer, row activation, back navigation, and split focus. Fake-server coverage also exercises hierarchical and flat replies, cancellation and a late response during an edit burst, the fallback for a ready server with no symbol capability, and switching from fallback to server results.
- **[observed]** Live scratch outlines under Broadway returned the entries below. The real-server test used the same editor window and request paths as the fake-server tests, with installed rust-analyzer and Marksman processes. The Marksman and Markdown fallback names and order matched on the same file. [Broadway run log](/tmp/gimbal-text-m3d.kCM3g6SU/run.921NOQWt/output.log:628)

| Source | Entries in tree order |
|---|---|
| `configuration.nix` fallback (14) | `let`, `port`, `imports`, `services`, `services.openssh`, `networking`, `networking.hostName`, `programs`, `programs.firefox`, `environment`, `environment.systemPackages`, `config`, `boot`, `boot.loader` |
| Gimbal `flake.nix` fallback (18) | `description`, `inputs`, `inputs.nixpkgs`, `inputs.nixpkgs-unstable`, `inputs.home-manager`, `inputs.mango`, `inputs.gimbal-session`, `inputs.gimbal-files`, `inputs.nixos-hardware`, `outputs`, `lib`, `lib.installerInterface`, `lib.mkInstalledSystem`, `nixosConfigurations`, `nixosConfigurations.gimbal-vm`, `nixosConfigurations.gimbal-installer`, `packages`, `checks` |
| Markdown and Marksman (3 each) | `Notes`, `Alpha 😀`, `Beta` |
| rust-analyzer (2) | `alpha`, `beta`. Cursor line 2 selected `alpha` and line 6 selected `beta`. |

- **[observed]** The generated 10,000-line Nix input took 24.6 ms in the isolated debug test, below the 50 ms budget. The read-only test sent a completion request and verified that an attempted acceptance preserved the buffer. [Timing and check log](/tmp/gimbal-text-m3d.kCM3g6SU/run.MSdRmUfN/output.log:7)

- **[observed]** `scripts/check.sh` passed twice consecutively with Rust 1.95.0 under private Broadway. Each run passed formatting, Clippy with warnings denied, 523 workspace tests, the release build, and `cargo deny check`. The opt-in Broadway test with the real servers passed separately. [First pass](/tmp/gimbal-text-m3d.kCM3g6SU/run.MSdRmUfN/output.log:2048) · [Second pass](/tmp/gimbal-text-m3d.kCM3g6SU/run.MSdRmUfN/output.log:4080)

- **[observed]** Initial verification ran `git status` and `git log` in parallel with the brief read, before seeing its prohibition. They showed clean `main` at `afc7f4b`. No subsequent Git command ran.

## API citations

- **[read]** The LSP document-symbol capability, both response shapes, the 26 kinds, and the two ranges are defined in the protocol. The project uses flat container hints for display only. `lsp-types-0.97.0:src/document_symbols.rs:12,40,76,110`. [LSP 3.17 document symbols](https://github.com/microsoft/language-server-protocol/blob/gh-pages/_specifications/lsp/3.17/language/documentSymbol.md)
- **[read]** `gtk4-0.11.5:src/auto/tree_list_model.rs:24,81`, `src/auto/tree_list_row.rs:26,69,81`, and `src/auto/tree_expander.rs:165` cover the tree model, child and flattened positions, and row binding. `src/auto/list_view.rs:135,205`, `src/auto/single_selection.rs:133`, and `gtk-4.22.4:gtk/gtklistview.c:1371` cover activation, selection and scroll without requesting focus. `src/auto/search_entry.rs:247` provides the filter's change signal. `gio-0.22.11:src/list_store.rs:58` provides the model splice.
- **[read]** `pulldown-cmark-0.13.6:src/parse.rs:267,1473` provides the parser options and UTF-8 source spans. `gtk4-0.11.5:src/auto/text_view.rs:615,1877` provides the editable property and its notification.
- **[read]** nixd requests the `nixd` section via `workspace/configuration`, expects an object, and accepts `nixpkgs.expr`, named `options` expressions, and `formatting.command`. The Nix manual covers escaping string delimiters and interpolation and accepting spaces in plain path references. [nixd configuration source](https://github.com/nix-community/nixd/blob/main/nixd/lib/Controller/Configuration.cpp#L35-L42) · [nixd configuration examples](https://github.com/nix-community/nixd/blob/main/nixd/docs/configuration.md) · [Nix strings](https://nix.dev/manual/nix/2.23/language/values#type-string) · [Nix flake references](https://nix.dev/manual/nix/2.24/command-ref/new-cli/nix3-flake.html#path-like-syntax)

## Needs a hand test

- **[inferred]** In the Gimbal OS VM with nixd installed, check startup logs for the system flake and hostname, show the Nix outline, complete `services.openssh.`, and hover a NixOS option. Check Home Manager completion on a host that imports the module. Try Ctrl+Shift+I with `nixfmt` available.
- **[inferred]** Open a generated Nix file through each protected path. Confirm outline navigation, diagnostics, hover and browsing completion, then try typing, accepting a completion and formatting.
- **[inferred]** Check mouse activation and Enter, tree indentation, icon and detail contrast after a theme change, narrow sidebar sizing, and auto-scroll on a longer outline.

## r1 — outline rows and wrapped module sets

- **[read]** `gt_core::outline::Symbol` now carries both `name` (the text of the row) and `path` (the full dotted path from the visible root). Nix fallback rows put only their own path part in `name`, so `services` → `openssh` and `inputs` → `nixpkgs-unstable`. Dotted and nested assignment forms produce the same names and paths. `let` bindings use `let.<name>`.
- **[read]** `from_lsp` keeps every server name exactly as sent. It derives `path` by joining ancestor names with `.` for both hierarchical and flat replies, so rust-analyzer's `x` under `Point` is displayed as `x` and filtered and logged as `Point.x`. A Markdown fallback heading keeps its text as both name and path; a server result such as Marksman's joins its ancestors, so a heading under `Notes` is logged as `Notes.Beta`.
- **[read]** The filter is case-insensitive against `path`; an ancestor of a matching symbol is kept. `services.openssh`, `openssh`, `ssh` and `Point.x` therefore find the same rows. Row tooltips use the path, as does the cursor-follow log line.
- **[read]** A literal set is now read through `mkIf`, `mkMerge`, `mkDefault`, `mkForce` and `mkOverride`, with or without a `lib.` prefix. `mkIf` scans past any parenthesised or dotted condition to its last set. `mkMerge` collects each literal set in the list and merges them through the same path nodes. An unbalanced set inside `mkIf` still returns the entries it can. Variables, `import` and other calls keep the old childless entry.
- **[read]** The `encryption.nix` fixture is copied from gimbal-nix `74ef203` with an origin comment. Its `config` block now has an `assertions` child. A `mkMerge` of two sets assigning under `services` yields both children.
- **[read]** A quoted name keeps its quotes unless it is a plain identifier, so `environment."foo.conf"` does not look like a dotted path. The full path uses the same spelling, such as `environment.etc."foo.conf"`.
- **[read]** A Markdown heading with no text (a bare `#`) makes no row.
- **[read]** GIO's `Open` signal now separates directories from files. The first directory becomes the window's project through the command line's `open_with_project`, and the files open as tabs; later directories are ignored as they are on the command line. `main.rs` has a pure split test, and a GTK test opens a mixed folder-and-files list.
- **[observed]** The new unit tests cover child names and paths for both dotted and nested Nix forms, quoted names, path filtering, server hierarchical and flat paths, server names containing dots, the `encryption.nix` fixture, each wrapper form, a merged `mkMerge`, an unbalanced `mkIf`, and an empty Markdown heading. The GTK tests cover fallback names, paths, filter results and cursor-follow logs for `services.openssh`, plus the mixed folder-and-files open.
- **[observed]** The opt-in r1 Broadway test logs each tree with indentation, the `ssh` and `services.openssh` filter results, and `encryption.nix`'s `config` children. Rows logged `openssh` under `services`, `nixpkgs-unstable` under `inputs`, `gimbal-vm` under `nixosConfigurations`, and `installerInterface` under `lib`, while paths stayed full. [r1 run log](/tmp/gimbal-text-r1-run/broadway.log)
- **[observed]** `scripts/check.sh` passed twice in a row: formatting, Clippy with warnings denied, 320 gt-core tests, 192 gt-ui tests (4 opt-in ignored), the other 17 workspace tests, the release build, and `cargo deny check`. [First pass](/tmp/gimbal-text-r1-run/check1.log) · [Second pass](/tmp/gimbal-text-r1-run/check2.log)
- **[observed]** No Git command ran in this round.

## r2 — a wrapper stops at its own assignment

- **[read]** `literal_sets` now searches only to the assignment's own `value_end`, not to the enclosing set's end. A wrapper whose argument is not a literal set (`lib.mkIf c true`, `lib.mkDefault 16`, `mkForce "s"`, `lib.mkIf (a == b) y`) has no children, and its `;` ends it; the next assignment stays whole. The same limit applies to `mkMerge`, nested reads and every depth.
- **[read]** `mkMerge` reads a parenthesised wrapped element, such as `(lib.mkIf c { … })` and `(lib.mkDefault { … })`, as the set the wrapper supplies. The list still stops at the assignment's `;`.
- **[read]** The new fixtures copy `laptop.nix` and `configuration.nix` from gimbal-nix `74ef203` with two origin lines. `laptop.nix` has 34 symbols, including `services.printing` (3 assignments), `services.automatic-timezoned` (1), `security.pam` (8), `services.avahi` (3), and the restored `system` group with `system.activationScripts`. `configuration.nix` has `gimbal.swap` (3 assignments), and `users` begins at original line 18 (fixture line 20 after the origin lines).
- **[read]** Three numbers in the brief disagree with the reader's rules, so the code was left alone: `system.activationScripts` counts 2 assignments (`deps` and `text`), `services.logind` counts 2 (`HandleLidSwitch` and `HandleLidSwitchDocked`), and `systemd.sleep` counts 2 (`AllowSuspendThenHibernate` and `HibernateDelaySec`). The brief said 1 for each. The other checked numbers match.
- **[read]** Outline rows now fill the list width. The name begins at its natural width, so the first allocation already gives it the space it needs. It keeps that width while it fits; the detail takes the remainder, ellipsizes, and disappears when the remainder is smaller than its own minimum. Only when the name alone is wider than the row does the name ellipsize. `row_fit` holds the boundary arithmetic and has unit tests. The detail's full text remains in its tooltip.
- **[observed]** A Broadway run at the default sidebar width opened the three fixtures. `laptop.nix` logged 34 entries, `configuration.nix` 18 and the flake 18, each with indentation. At a 310 px page width the input rows logged name allocated/natural in px: `nixpkgs` 81/81, `nixpkgs-unstable` 177/177, `home-manager` 161/161, `mango` 74/74, `gimbal-session` 156/156, `gimbal-files` 121/121 and `nixos-hardware` 161/161. Every name showed in full; the detail gave way. [r2 Broadway log](/tmp/gimbal-text-r2/broadway.log)
- **[observed]** `scripts/check.sh` passed twice in a row: formatting, Clippy with warnings denied, the workspace tests, the release build and `cargo deny check`. [First pass](/tmp/gimbal-text-r2/check1.log) · [Second pass](/tmp/gimbal-text-r2/check2.log)
- **[observed]** No Git command ran in this round.


## After r2 — Nix files keep the editor's outline (Claude, Dec 1)

- **[observed]** In the Gimbal OS VM, real nixd 2.9.4 got Gimbal Text's settings for `/etc/nixos` and `gimbal-vm` through `workspace/configuration`. Completion after `services.openssh.` gave 30 options. Hover on `enable` showed the option's type and description. `home.` completed Home Manager options, and nixfmt formatted through `textDocument/formatting`. gimbal-nix `6265c3b` installs nixd and nixfmt.
- **[observed]** nixd's `documentSymbol` for `configuration.nix` is the full syntax tree:
  - an "(anonymous lambda)" root;
  - every string, list item, boolean and number as a row;
  - the words of `lib.mkIf (config.gimbal.swap.mode == "hibernate") 16` as separate children;
  - an SSH public key;
  - no merging of dotted and nested forms.
- **[read]** Kyle chose to keep the editor's outline for Nix. `Fallback::preferred_over_server` (true for Nix) stops the Outline page asking a server for `documentSymbol` on `.nix` files. nixd still serves completion, hover, diagnostics and formatting. Markdown still prefers the server's outline (marksman's matches the fallback).
- **[observed]** `a_nix_file_keeps_the_editor_outline_with_a_symbol_server_running` runs the fake server, which has `documentSymbol`, as the Nix server. It checks that the page stays "From the Nix outline" through an edit, and that no `documentSymbol` request is sent. It fails with the rule removed, and passes with it.
