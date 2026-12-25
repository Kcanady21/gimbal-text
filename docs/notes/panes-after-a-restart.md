# Two more faults in what a restart brings back (Dec 25, 2026)

Found while fixing `group-numbers.md`. Both were in 0.1.4. Kyle: "Fix both".

**A Markdown preview beside its file was gone after the second restart.** A restored preview is made before its file has loaded, and it asked the document for the path, which wasn't there yet. So it was called "Preview: Untitled.md", Ctrl+Shift+M no longer knew that it was open, and the next start skipped it as a missing file. `PreviewTile::new` is given the path now. **[observed]** Pictures next to the file are looked up in the right folder again, too. **[read]**

**Closing a pane could mix up the others at the next start.** When a close leaves the columns uneven, the app moves one more pane over. The group's list of tabs kept the old order then, and `Window::restored` took the panes from the wrong list. `0 6 | 2 3 | 4 5` came back as `0 5 | 6 2 | 3 4`. `tab_close` and the group that "Add to Group" takes a pane from put the list in order now, and `restored` reads the right one. So a file that 0.1.4 wrote comes back as it was, too. **[observed]**

`check_invariants` now also says when the list isn't in the order of the columns.

## Checked
- New tests: `a_preview_beside_its_file_survives_every_restart` (a real page, two restarts by way of the session file), `a_pane_that_moves_over_keeps_its_place_after_a_restart` and `a_session_window_puts_each_pane_where_the_columns_say`. The random test compares every pane now, and is called `a_window_comes_back_the_same_whatever_was_done_to_it`.
- The preview test and the one with the old file failed before the fix. With any one line of the pane fix taken out, a test fails.
- `scripts/check.sh` passed twice, on private displays. The app itself wasn't started, because Kyle's was open.

## Kyle can try
- Open a Markdown file with its preview (Ctrl+Shift+M). Ctrl+Q and start again, twice: the preview is still there, with the file's name.
- Make a group with three columns, two panes in the first and three in the last. Close one in the first: a pane moves over. Ctrl+Q and start again: every pane is where it was.

## For later
- **A preview that 0.1.4 already saved as "Untitled.md" doesn't come back.** Which file it belonged to isn't written anywhere. Ctrl+Shift+M opens it again.
- **Renaming a file while its preview is open** leaves the preview with the old name, and the next start skips it. `renamed_path` tells only the page that stands in for an editor. **[observed]** Not fixed here.
- **Gimbal Terminal has the same `tab_close`,** and mixes the panes up as well. `reorder_tabs` in the same two places should do there **[inferred]**; its file has no positions to look up.
