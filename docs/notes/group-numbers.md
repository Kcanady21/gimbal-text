# Two groups with the same number (Dec 25, 2026)

Found while building Gimbal Terminal, which has its tabs and groups from here.

**Two groups could both be "Group 1", and a restart took them apart.** Single tabs may share a number, because only a group shows one. A tab that got a second pane kept its number: with Show in New Tile, with Add Column, or with a Markdown preview beside it. The window was saved like that and refused at the next start, so every pane in it came back as a tab of its own. **[observed]**

**A tab that becomes a group gets a free number now.** `became_split` (`gt-core/src/workspace/mod.rs`) gives it one in all three cases, and for "Add to Group", which already did. **[observed]**

**A window that was saved with a number twice comes back whole.** The first group keeps the number. The other gets the lowest one that no group in the window has, so "Group 2" stays "Group 2". **[observed]** Gimbal Files repairs this as well, instead of refusing (`fm-core/src/workspace/mod.rs:863`). **[read]**

## Checked
- Three new tests: `every_split_has_a_number_of_its_own`, `a_session_window_with_the_same_number_twice_keeps_its_columns`, and `a_window_comes_back_the_same_whatever_was_done_to_it` (200 windows, many steps of any kind in each, saved and restored). All three fail without the fix, and at least one fails when any one part of it is taken out.
- In a real window on a private display, with three tabs and the three ways. Before: "Group 1" three times, and six single tabs after a restart. Now: Group 1, 2 and 3, and the same after a restart. The file that the old version wrote comes back as three groups, too. It was a test's window: the app itself wasn't started, because Kyle's was open.
- `scripts/check.sh` passed twice, on private displays.

## Kyle can try
- Open two files. In each, ☰ → Show in New Tile: they are Group 1 and Group 2. Press Ctrl+Q and start again: both come back with their panes.

## Found on the way
Two more faults in what a restart brings back. They were fixed the same day: `panes-after-a-restart.md`.
