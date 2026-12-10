# Closing a tile with its ✕ crashed the app (Dec 10)

Kyle: closing any open document with its ✕ crashed Gimbal Text and left the
document open. Fixed by Claude.

## What happened

- **[observed]** Five crashes (SIGABRT) in `coredumpctl` on Dec 10 between
  09:51 and 10:01, all in 0.1.1. Kyle's window was one split group of six
  tiles in three columns.
- **[observed]** The app's own log (`~/.local/state/gimbal-text/logs/gimbal.log.1`)
  has the panic: `RefCell already borrowed at crates/gt-ui/src/window.rs:4258:14`,
  in `close_tab_now`, called from `close_tab` ← `close_focused_tile` ←
  `State::dispatch("tab.close")` ← `close_view` ← the tile's ✕ handler
  (`SplitView::make_tile`). A panic can't unwind out of a GTK signal
  handler, so Rust aborted the process.
- **Cause:** `close_focused_tile` looked up the tab's index inside an
  `if let` condition, `if let Some(index) = self.tabs.borrow()…position(…)`.
  The `Ref` from `borrow()` lives for the whole `if let` block, so
  `close_tab_now`'s `self.tabs.borrow_mut()` found the list still borrowed.
  Ctrl+W and the tile menu's Close use the same path (`tab.close`), so they
  crashed too whenever more than one view was open and the view had no
  unsaved changes (the last view closes the window before reaching the
  borrow; an unsaved one asks first).
- The existing split tests call `close_tab` directly, which skips
  `close_focused_tile`, so nothing caught it. It came in with M2f
  (59cf991).

## What changed

- `EditorWindow::tab_index(raw)` returns a view's position with the borrow
  already released.
- `close_focused_tile`, `focus_view` and `editor_focused` use it. Only the
  first crashed today; the other two had the same pattern around calls
  (`set_active`, header refresh, focus changes) that could reach a write to
  `tabs` later.
- New UI test `a_tiles_close_button_closes_its_view`: three views split, the
  middle one closed through `close_view` (the ✕'s path); two views and the
  split remain.

## Checks

- **[observed]** The new test passes with the fix. With the old
  `close_focused_tile` line put back it fails with
  `RefCell already borrowed` in `close_tab_now`, the same panic as Kyle's
  crash.
- **[observed]** `scripts/check.sh`: fmt, clippy `-D warnings`, every test
  (258 UI tests, 6 ignored as before; 390 core; the rest) and the release
  build pass on a private headless Mango. `cargo deny check` then fails on
  **advisories only**, which this change didn't touch (Cargo.lock
  unchanged): RUSTSEC-2026-0649, -0650 and -0659 against serde_json 1.0.151,
  plus yanked serde / serde_core / serde_derive 1.0.229 and
  pin-project-lite. They're new since the last clean check (Dec 9). A
  release needs a clean check, so serde_json (and the yanked crates) need a
  bump first.

## Dependency bump (Kyle: "Yes, bump it")

Separate commit. The advisories' patched versions (local advisory-db):
serde_json `>= 1.0.157` for 0649 and 0650, `>= 1.0.156` for 0659.

- `Cargo.toml`: serde_json `=1.0.151` → `=1.0.157` (and its comment).
- `Cargo.lock` with `cargo update -p … --precise`: serde_json 1.0.157,
  serde / serde_core / serde_derive 1.0.229 (yanked) → 1.0.230,
  pin-project-lite 0.2.18 (yanked) → 0.2.19. Nothing else moved. All need
  Rust 1.71 at most (crates.io index), under this workspace's 1.93.
- `packaging/debian/copyright`: the same versions in its crate list.
- **[observed]** `scripts/check.sh` exits 0: fmt, clippy, every test (258
  UI, 6 ignored; 390 core; the rest), release build, and
  `advisories ok, bans ok, licenses ok, sources ok`.

## Still to try by hand (after a release)

- In a split, close tiles with ✕, Ctrl+W and the tile menu's Close; with a
  modified file, the Save changes? dialog still comes up first.

## Released as 0.1.2 (Dec 10, Kyle: "Release Gimbal Text")

- `Release 0.1.2` = 1491d1d (version bump; `scripts/check.sh` passes on it),
  tag `v0.1.2`, pushed with main (65131ff's headless.sh fix went out too).
- gimbal-nix 412865d moves the input to v0.1.2 and adds the What's new
  entry; pushed `main` = `stable` = 412865d together with 465151d (ArtCraft
  agents setting, Kyle: "Yes, push both"). Kyle's system built from it
  without switching, with gimbal-text-0.1.2 in it.
- Package cache refreshed from 412865d: gimbal-cache c438797, 9 paths,
  `nix store verify` with gimbal-cache-2 exits 0.
- Kyle: `gimbal update`, then try the hand checks above.
