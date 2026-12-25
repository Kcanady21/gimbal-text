# Gimbal Text 0.1.5 (Dec 25, 2026)

Kyle: "Release 0.1.5". Tag `v0.1.5` at `a78d7c8`, gimbal-nix main = stable = `4a0758b`, package cache `0b22d32`.

## What's in it
- `30ebc4a`: + opens a tab while a split shows; the keyboard reaches a Markdown preview (`new-tab-and-preview-focus.md`).
- `96b81ef`: Settings, closed menus, "Add to Group" (`menus-and-settings.md`).
- `06a0561`: every group has a number of its own, and a restart keeps them (`group-numbers.md`).
- `239f605`: previews and panes come back as they were (`panes-after-a-restart.md`).
- `6903ae9`: a Markdown preview follows its file (`preview-follows-its-file.md`).

## Checked before `stable` moved **[observed]**
- `scripts/check.sh` on the release commit: 694 tests passed, none failed, 6 are only run by hand; fmt, clippy, the release build and `cargo deny` passed.
- The Nix package built from the release commit before the tag was pushed.
- Kyle's whole system built with it, and all 26 gimbal-nix checks passed.
- The cache has 15 packages. Each one's signature is right, and each can be downloaded.

## Not checked
The released app itself wasn't started, because Kyle's was open. The list for trying it is "Tabs and splits" in `gimbal-text-prompts/TESTING-BACKLOG.md`.
