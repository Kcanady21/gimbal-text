# A Markdown preview follows its file (Dec 25, 2026)

Found while fixing `panes-after-a-restart.md`. It was in 0.1.4. Kyle: "Fix it".

A preview beside its file got the file's path once, when it was made. After a rename it was still called "Preview: notes.md", Ctrl+Shift+M opened a second one, closing the file left the preview behind, and the next start skipped it as a missing file. **[observed]** for the name and the restart, **[read]** for the rest.

The same happened in two more ways, which the new tests showed before the fix **[observed]**:
- **Save As** under another name.
- **A rename with the file open in two panes.** Only the first pane was told. If the second one showed the rendered page, that page kept the old path.

## What changed
- `PreviewTile` keeps its path, name, tooltip and folder together in `SourceFile`, and `follow_to` replaces them. The page stays where the reader is. It's drawn again only when the folder changed, because links and pictures start from there.
- `sync_document_rendered` runs after a load, a save and a rename. It now also tells the previews of that document (`sync_previews`). `renamed_path` calls it in place of `sync_rendered`, so every pane of the file is told.
- **Save As to a file that isn't Markdown closes the preview.** The rendered page in a file's own pane already went back to the text then.
- `is_markdown` and `language_id` moved from `Tab` to `Document`, unchanged.

## Checked
- New tests, all three failed before the fix: `a_preview_beside_its_file_follows_a_rename` (the file, then its folder with a picture in it, a restart by way of the session file, closing the file), `a_preview_beside_its_file_follows_save_as` and `every_view_of_a_renamed_file_keeps_its_page`.
- With any one of the five parts of the fix taken out, at least one of them fails.
- `scripts/check.sh` passed twice, on private displays (286 UI tests: 280 passed, 6 are only run by hand, as before).
- The app itself wasn't started, because Kyle's was open. In the tests, Save As runs without its dialog and the rename without the file tree's.

## Kyle can try
- Open a Markdown file with its preview (Ctrl+Shift+M). Rename the file in the file tree (F2): the preview's title changes with it. Ctrl+Q and start again: both are there.
- With a preview open, Save As under another name: the preview's title changes, too. Save As with a name that ends in `.txt`: the preview closes.

## For later
- **A file that another program renames** counts as deleted, as before, and so does its preview's file at the next start.
- **A rename to another kind of file** (`notes.md` to `notes.txt`) changes the colours and the Markdown buttons only with the next save, or when the file is opened again. `renamed_path` doesn't look at the kind. **[read]** Until then the preview stays.
